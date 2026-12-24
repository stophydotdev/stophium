import json
import os
import re
import socket
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

WORKER_JS = rb"""
const c = new OffscreenCanvas(1, 1);
const gl = c.getContext("webgl");
const dbg = gl && gl.getExtension("WEBGL_debug_renderer_info");
self.postMessage({
  ua: navigator.userAgent,
  webglVendor: dbg ? gl.getParameter(dbg.UNMASKED_VENDOR_WEBGL) : null,
  webglRenderer: dbg ? gl.getParameter(dbg.UNMASKED_RENDERER_WEBGL) : null,
});
"""

PAGE_HTML = rb"""<!doctype html>
<pre id="out"></pre>
<iframe id="child" src="/frame"></iframe>
<script>
const c = document.createElement("canvas");
const gl = c.getContext("webgl") || c.getContext("experimental-webgl");
const dbg = gl && gl.getExtension("WEBGL_debug_renderer_info");
const report = {
  webdriver: navigator.webdriver,
  ua: navigator.userAgent,
  brands: navigator.userAgentData ? navigator.userAgentData.brands.map(b => b.brand) : [],
  chrome: typeof window.chrome === "object",
  inner: [window.innerWidth, window.innerHeight],
  outer: [window.outerWidth, window.outerHeight],
  screen: [screen.width, screen.height],
  notifPerm: Notification.permission,
  plugins: navigator.plugins.length,
  pdfViewer: navigator.pdfViewerEnabled,
  languages: Array.from(navigator.languages),
  hoverFine: matchMedia("(hover: hover) and (pointer: fine)").matches,
  webglVendor: dbg ? gl.getParameter(dbg.UNMASKED_VENDOR_WEBGL) : null,
  webglRenderer: dbg ? gl.getParameter(dbg.UNMASKED_RENDERER_WEBGL) : null,
  iframeWebdriver: null,
  worker: null,
};
function flush() {
  document.getElementById("out").textContent = JSON.stringify(report);
}
flush();
document.getElementById("child").addEventListener("load", () => {
  report.iframeWebdriver = document.getElementById("child").contentWindow.navigator.webdriver;
  flush();
});
const worker = new Worker("/worker.js");
worker.onmessage = (event) => {
  report.worker = event.data;
  flush();
};
</script>
"""


def check_cdp_runtime_leak(chrome_bin, url):
    parent, child = socket.socketpair(socket.AF_UNIX, socket.SOCK_STREAM)
    pid = os.fork()
    if pid == 0:
        parent.close()
        fd = child.fileno()
        if fd != 3:
            os.dup2(fd, 3)
        os.set_inheritable(3, True)
        os.dup2(3, 4)
        os.set_inheritable(4, True)
        devnull = os.open(os.devnull, os.O_WRONLY)
        os.dup2(devnull, 1)
        os.dup2(devnull, 2)
        os.execv(
            chrome_bin,
            [
                chrome_bin,
                "--headless",
                "--no-first-run",
                "--remote-debugging-pipe",
                "--",
                "about:blank",
            ],
        )
    child.close()
    buf = bytearray()
    seq = 0

    def send(method, params=None, session=None):
        nonlocal seq
        seq += 1
        msg = {"id": seq, "method": method, "params": params or {}}
        if session:
            msg["sessionId"] = session
        parent.sendall(json.dumps(msg).encode() + b"\0")
        return seq

    def recv():
        while b"\0" not in buf:
            chunk = parent.recv(16384)
            if not chunk:
                raise RuntimeError("CDP pipe closed unexpectedly")
            buf.extend(chunk)
        idx = buf.index(0)
        raw = bytes(buf[:idx])
        del buf[: idx + 1]
        return json.loads(raw)

    def call(method, params=None, session=None):
        cid = send(method, params, session)
        while True:
            ev = recv()
            if ev.get("id") == cid:
                if "error" in ev:
                    raise RuntimeError(ev["error"])
                return ev["result"]

    try:
        tid = call("Target.createTarget", {"url": url})["targetId"]
        sid = call("Target.attachToTarget", {"targetId": tid, "flatten": True})["sessionId"]
        call("Runtime.enable", {}, sid)
        res = call(
            "Runtime.evaluate",
            {
                "expression": (
                    "(() => { let hit = false;"
                    " Error.prepareStackTrace = () => { hit = true; return ''; };"
                    " console.debug(new Error('probe'));"
                    " return hit; })()"
                ),
                "returnByValue": True,
            },
            sid,
        )
        call("Browser.close")
        return res["result"]["value"]
    finally:
        parent.close()
        os.waitpid(pid, 0)


def main():
    stophium_bin = sys.argv[1]
    chrome_bin = sys.argv[2] if len(sys.argv) > 2 else None
    seen_headers = {}

    class Site(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            if self.path == "/":
                seen_headers["user-agent"] = self.headers.get("User-Agent", "")
                seen_headers["sec-ch-ua"] = self.headers.get("Sec-CH-UA", "")
                seen_headers["accept-language"] = self.headers.get("Accept-Language", "")
            mime, body = {
                "/": ("text/html", PAGE_HTML),
                "/frame": ("text/html", b"<!doctype html>ok"),
                "/worker.js": ("text/javascript", WORKER_JS),
            }.get(self.path, ("text/plain", b""))
            self.send_response(200)
            self.send_header("Content-Type", mime)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    with ThreadingHTTPServer(("127.0.0.1", 0), Site) as site:
        threading.Thread(target=site.serve_forever, daemon=True).start()
        url = f"http://127.0.0.1:{site.server_port}/"
        dom = subprocess.check_output([stophium_bin, url], text=True, timeout=30)
        match = re.search(r'<pre id="out">(.*?)</pre>', dom, re.S)
        if not match:
            raise RuntimeError(f"Missing probe output in DOM: {dom[:400]}")
        report = json.loads(match.group(1))
        site.shutdown()
    cdp_leak = check_cdp_runtime_leak(chrome_bin, "about:blank") if chrome_bin else None

    failures = []
    if report["webdriver"] is not False:
        failures.append(f"navigator.webdriver={report['webdriver']}")
    if report["iframeWebdriver"] not in (False, None):
        failures.append(f"iframe navigator.webdriver={report['iframeWebdriver']}")
    if "HeadlessChrome" in report["ua"]:
        failures.append(f"HeadlessChrome in navigator.userAgent: {report['ua']}")
    if "HeadlessChrome" in seen_headers.get("user-agent", ""):
        failures.append(f"HeadlessChrome in User-Agent header: {seen_headers['user-agent']}")
    if "Google Chrome" not in report["brands"]:
        failures.append(f"Google Chrome missing from userAgentData.brands: {report['brands']}")
    if "HeadlessChrome" in seen_headers.get("sec-ch-ua", ""):
        failures.append(f"HeadlessChrome in Sec-CH-UA header: {seen_headers['sec-ch-ua']}")
    if not report["hoverFine"]:
        failures.append("hover:hover / pointer:fine media query is false")
    if report["screen"] != [1920, 1080] or report["outer"] != [1920, 1080]:
        failures.append(f"unexpected geometry screen={report['screen']} outer={report['outer']}")
    if report["inner"][1] >= report["outer"][1]:
        failures.append(f"innerHeight >= outerHeight: {report['inner']} vs {report['outer']}")
    if report["notifPerm"] != "default":
        failures.append(f"Notification.permission={report['notifPerm']}")
    if not report["chrome"] or report["plugins"] == 0 or not report["pdfViewer"]:
        failures.append(
            f"chrome/plugins mismatch chrome={report['chrome']} plugins={report['plugins']} pdf={report['pdfViewer']}"
        )
    if not report["webglRenderer"] or "SwiftShader" in report["webglRenderer"]:
        failures.append(f"webglRenderer={report['webglRenderer']}")
    if not report["webglVendor"] or "Google Inc. (Google)" in report["webglVendor"]:
        failures.append(f"webglVendor={report['webglVendor']}")
    if report["worker"]:
        if "HeadlessChrome" in report["worker"]["ua"]:
            failures.append(f"worker UA has HeadlessChrome: {report['worker']['ua']}")
        if report["worker"]["webglRenderer"] and "SwiftShader" in report["worker"]["webglRenderer"]:
            failures.append(f"worker webglRenderer={report['worker']['webglRenderer']}")
    if cdp_leak is True:
        failures.append("CDP Runtime.enable Error.prepareStackTrace trap triggered")

    if failures:
        print("Stealth check FAILED:")
        for item in failures:
            print("  -", item)
        sys.exit(1)

    print("Stealth check PASSED:", json.dumps(report))


if __name__ == "__main__":
    main()
