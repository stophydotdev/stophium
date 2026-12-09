"""What the checks share: a local server for their pages, and Chrome driven over a DevTools pipe."""

import http.server
import json
import os
import shutil
import subprocess
import tempfile
import threading
import time


def serve(pages, posted=None, address=("127.0.0.1", 0)):
    """Serves ``pages``, path to HTML or to (content type, text), from a thread; 404 elsewhere.

    A POST hands its JSON body to ``posted``. Returns the server.
    """

    class Handler(http.server.BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            page = pages.get(self.path.split("?")[0])
            kind, body = page if isinstance(page, tuple) else ("text/html; charset=utf-8", page)
            body = body or b""
            body = body.encode() if isinstance(body, str) else body
            self.send_response(200 if page is not None else 404)
            self.send_header("Content-Type", kind)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_POST(self):
            posted(json.loads(self.rfile.read(int(self.headers["Content-Length"]))))
            self.send_response(204)
            self.end_headers()

    server = http.server.ThreadingHTTPServer(address, Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


class Page:
    """Chrome on ``url``, attached over --remote-debugging-pipe once ``ready`` evaluates true.

    Waits up to ``timeout`` seconds for the page and for each reply, checking every ``poll``.
    """

    def __init__(self, command, url, ready, env=None, timeout=60, poll=0.05):
        self.profile = tempfile.mkdtemp(prefix="check-")
        to_chrome, self.out = os.pipe()
        self.inp, from_chrome = os.pipe()

        def fds():
            os.dup2(to_chrome, 100)
            os.dup2(from_chrome, 101)
            os.dup2(100, 3)
            os.dup2(101, 4)
            os.set_inheritable(3, True)
            os.set_inheritable(4, True)

        started = time.monotonic()
        self.log = open(os.path.join(self.profile, "stderr"), "w+b")
        self.proc = subprocess.Popen(
            [*command, "--remote-debugging-pipe", f"--user-data-dir={self.profile}", url],
            env=env, preexec_fn=fds, close_fds=False, stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL, stderr=self.log)
        os.close(to_chrome)
        os.close(from_chrome)
        self.timeout, self.next_id, self.replies = timeout, 0, {}
        self.ready = threading.Condition()
        threading.Thread(target=self.read, daemon=True).start()
        deadline = time.monotonic() + timeout
        self.session = None
        while not self.session:
            if self.proc.poll() is not None:
                self.log.seek(0)
                raise RuntimeError("chrome exited: " + self.log.read().decode()[-600:])
            pages = [t for t in self.call("Target.getTargets")["targetInfos"]
                     if t["type"] == "page" and t["url"].startswith(url)]
            if pages:
                self.session = self.call("Target.attachToTarget", {
                    "targetId": pages[0]["targetId"], "flatten": True})["sessionId"]
            elif time.monotonic() > deadline:
                raise RuntimeError("no page target")
            else:
                time.sleep(poll)
        while not self.eval(f"document.readyState === 'complete' && !!({ready})"):
            if time.monotonic() > deadline:
                raise RuntimeError("page did not load")
            time.sleep(poll)
        self.ready_ms = round((time.monotonic() - started) * 1000)

    def read(self):
        buffer = b""
        while chunk := os.read(self.inp, 1 << 16):
            *messages, buffer = (buffer + chunk).split(b"\0")
            for message in map(json.loads, messages):
                if "id" in message:
                    with self.ready:
                        self.replies[message["id"]] = message
                        self.ready.notify_all()

    def call(self, method, params=None, session=None):
        self.next_id += 1
        ident = self.next_id
        message = {"id": ident, "method": method, "params": params or {}}
        if session:
            message["sessionId"] = session
        os.write(self.out, json.dumps(message).encode() + b"\0")
        with self.ready:
            if not self.ready.wait_for(lambda: ident in self.replies, self.timeout):
                raise RuntimeError(f"{method} timed out")
            reply = self.replies.pop(ident)
        if "error" in reply:
            raise RuntimeError(f"{method}: {reply['error']}")
        return reply["result"]

    def send(self, method, params=None):
        return self.call(method, params, self.session)

    def eval(self, expression, gesture=False):
        result = self.send("Runtime.evaluate", {
            "expression": expression, "returnByValue": True, "awaitPromise": True,
            "userGesture": gesture})
        if "exceptionDetails" in result:
            raise RuntimeError(json.dumps(result["exceptionDetails"])[:600])
        return result["result"].get("value")

    def close(self):
        self.proc.terminate()
        try:
            self.proc.wait(5)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()
        os.close(self.out)
        self.log.close()
        shutil.rmtree(self.profile, ignore_errors=True)
