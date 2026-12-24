import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

requests = []


class Site(BaseHTTPRequestHandler):
    def do_GET(self):
        requests.append(self.path)
        mime, body = {
            "/": ("text/html", b'<main></main><img src="/photo"><script src="/app.js"></script>'),
            "/app.js": ("text/javascript", b'document.querySelector("main").textContent = "rendered"'),
            "/photo": ("image/png", b"fixture"),
        }.get(self.path, ("text/plain", b""))
        self.send_response(200)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


with ThreadingHTTPServer(("127.0.0.1", 0), Site) as site:
    threading.Thread(target=site.serve_forever, daemon=True).start()
    url = f"http://127.0.0.1:{site.server_port}/"
    for flags in ([], ["--full"]):
        requests.clear()
        dom = subprocess.check_output([sys.argv[1], *flags, url], text=True, timeout=12)
        if "<main>rendered</main>" not in dom or ("/photo" in requests) != bool(flags):
            raise RuntimeError((flags, requests, dom))
        print(flags or ["scrape"], "rendered", requests)
    site.shutdown()
