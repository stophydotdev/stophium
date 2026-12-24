"""Launches the browser as any CDP client would and checks what a page sees.

Usage: stealth.py CHROME [SWITCH...]
"""

import json
import re
import socket
import subprocess
import sys
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

PROBE = """
const canvas = () => self.document ? document.createElement("canvas") : new OffscreenCanvas(1, 1);
const probe = () => {
  const gl = canvas().getContext("webgl");
  const info = gl && gl.getExtension("WEBGL_debug_renderer_info");
  return {
    ua: navigator.userAgent,
    brands: navigator.userAgentData.brands.map((brand) => brand.brand),
    vendor: info && gl.getParameter(info.UNMASKED_VENDOR_WEBGL),
    renderer: info && gl.getParameter(info.UNMASKED_RENDERER_WEBGL),
  };
};
"""
PAGE = b"""<!doctype html><script src="/probe.js"></script><iframe src="/frame"></iframe>
<script>const worker = new Promise((resolve) => {
  new Worker("/worker.js").onmessage = (event) => resolve(event.data);
});</script>"""
REPORT = """(async () => {
  let trapped = false;
  const prepare = Error.prepareStackTrace;
  Error.prepareStackTrace = () => { trapped = true; return ""; };
  console.debug(new Error("probe"));
  Error.prepareStackTrace = prepare;
  return {
    trapped,
    page: probe(),
    worker: await worker,
    webdriver: [navigator.webdriver, frames[0].navigator.webdriver],
    screen: [screen.width, screen.height, screen.availHeight],
    outer: [outerWidth, outerHeight],
    inner: [innerWidth, innerHeight],
    mouse: matchMedia("(hover: hover) and (pointer: fine)").matches,
    notifications: [Notification.permission, await Promise.race([
      Notification.requestPermission(),
      new Promise((resolve) => setTimeout(resolve, 1000, "waiting")),
    ])],
    fence: "Fence" in window,
    privacyControl: "globalPrivacyControl" in navigator,
    hrefTranslate: "hrefTranslate" in HTMLAnchorElement.prototype,
    plugins: navigator.plugins.length,
    chrome: typeof chrome,
  };
})()"""
FILES = {
    "/": ("text/html", PAGE),
    "/frame": ("text/html", b"<!doctype html>"),
    "/probe.js": ("text/javascript", PROBE.encode()),
    "/worker.js": ("text/javascript", b'importScripts("/probe.js"); postMessage(probe());'),
}
headers = {}


class Site(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        if self.path == "/":
            headers.update(self.headers)
        mime, body = FILES.get(self.path, ("text/plain", b""))
        self.send_response(200)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


class Browser:
    def __init__(self, command, profile):
        self.pipe, child = socket.socketpair()
        self.pipe.settimeout(20)
        self.buffer = b""
        self.id = 0
        fd = child.fileno()
        self.process = subprocess.Popen(
            ["bash", "-c", f'exec "$@" 3<&{fd} 4>&{fd}', "bash", *command, "--headless",
             "--remote-debugging-pipe", f"--user-data-dir={profile}", "about:blank"],
            pass_fds=[fd],
        )
        child.close()

    def receive(self):
        while b"\0" not in self.buffer:
            chunk = self.pipe.recv(65536)
            if not chunk:
                raise RuntimeError("Browser closed the pipe")
            self.buffer += chunk
        message, self.buffer = self.buffer.split(b"\0", 1)
        return json.loads(message)

    def call(self, method, params=None, session=None, event=None):
        self.id += 1
        message = {"id": self.id, "method": method, "params": params or {}}
        if session:
            message["sessionId"] = session
        self.pipe.sendall(json.dumps(message).encode() + b"\0")
        result = None
        while result is None or event:
            received = self.receive()
            if received.get("id") == self.id:
                result = received["result"]
            if received.get("method") == event:
                event = None
        return result


def look(command, url):
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as profile:
        browser = Browser(command, profile)
        try:
            target = browser.call("Target.createTarget", {"url": "about:blank"})["targetId"]
            session = browser.call("Target.attachToTarget", {"targetId": target, "flatten": True})["sessionId"]
            browser.call("Page.enable", session=session)
            browser.call("Runtime.enable", session=session)
            browser.call("Page.navigate", {"url": url}, session, event="Page.loadEventFired")
            answer = browser.call(
                "Runtime.evaluate",
                {"expression": REPORT, "awaitPromise": True, "returnByValue": True},
                session,
            )
            browser.call("Browser.close")
            browser.process.wait(10)
        finally:
            browser.process.kill()
            browser.process.wait()
    if "value" not in answer["result"]:
        raise RuntimeError(answer)
    return answer["result"]["value"]


def signs(seen):
    page, worker = seen["page"], seen["worker"]
    yield "webdriver", seen["webdriver"] != [False, False]
    yield "DevTools trap", seen["trapped"]
    yield "headless user agent", "Headless" in page["ua"] + worker["ua"] + headers["User-Agent"]
    yield "brand", not all(
        "Google Chrome" in brands for brands in (page["brands"], worker["brands"], headers["sec-ch-ua"])
    )
    yield "WebGL", any(
        not at["renderer"] or "SwiftShader" in at["renderer"] or at["vendor"] == "Google Inc. (Google)"
        for at in (page, worker)
    )
    yield "worker differs from page", page != worker
    yield "screen", seen["screen"] != [1920, 1080, 1032]
    yield "window", not (0 < seen["inner"][0] <= seen["outer"][0] and 0 < seen["inner"][1] < seen["outer"][1])
    yield "no mouse", not seen["mouse"]
    yield "notifications denied", "denied" in seen["notifications"]
    yield "Fence exposed", seen["fence"]
    yield "no globalPrivacyControl", not seen["privacyControl"]
    yield "no hrefTranslate", not seen["hrefTranslate"]
    yield "plugins or window.chrome", not seen["plugins"] or seen["chrome"] != "object"


command = sys.argv[1:]
with ThreadingHTTPServer(("127.0.0.1", 0), Site) as site:
    threading.Thread(target=site.serve_forever, daemon=True).start()
    seen = look(command, f"http://127.0.0.1:{site.server_port}/")
    site.shutdown()
found = [name for name, sign in signs(seen) if sign]
version = subprocess.check_output([command[0], "--version"], text=True)
if not re.match(r"Stophium \d+\.\d+\.\d+\.\d+", version):
    found.append(f"--version answers {version.strip()}")
print(json.dumps(seen, indent=2))
if found:
    sys.exit("A page can tell: " + ", ".join(found))
