import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

requests = set()
blocked = {"/adserver.js", "/analytics/analytics.js", "/tracker.gif?id=1", "/ads/banners/banner.png"}
page = b"""<!doctype html><main></main>
<img src="/photo"><img src="/tracker.gif?id=1"><img src="/ads/banners/banner.png">
<script src="/adserver.js"></script><script src="/analytics/analytics.js"></script>
<iframe name="result"></iframe><a href="/next" target="result" ping="/audit">Continue</a>
<script src="/app.js"></script>
<script>document.querySelector("a").click()</script>"""


class Site(BaseHTTPRequestHandler):
    def do_POST(self):
        self.do_GET()

    def do_GET(self):
        requests.add(self.path)
        mime, body = {
            "/": ("text/html", page),
            "/app.js": ("text/javascript", b'document.querySelector("main").textContent = "rendered"'),
            "/photo": ("image/svg+xml", b'<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>'),
        }.get(self.path, ("text/plain", b""))
        self.send_response(200)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


with ThreadingHTTPServer(("127.0.0.1", 0), Site) as site:
    threading.Thread(target=site.serve_forever, daemon=True).start()
    url = f"http://127.0.0.1:{site.server_port}/"
    dom = subprocess.check_output([sys.argv[1], url], text=True, timeout=20)
    if "<main>rendered</main>" not in dom or not {"/app.js", "/photo", "/next"} <= requests or blocked & requests:
        raise RuntimeError((requests, dom))
    if "/audit" in requests:
        raise RuntimeError("Hyperlink audit ping reached the server")
    print("Rendered page. Server received", sorted(requests))
    site.shutdown()
