"""Checks open_profile against a real browser. Needs Playwright: profile.py <chrome>."""

import asyncio
import http.server
import json
import pathlib
import sys
import tempfile
import threading

from playwright.async_api import async_playwright

sys.path.insert(0, str(pathlib.Path(__file__).parent.parent / "python"))
from stophium import open_profile

seen = []
SCREEN = "[screen.width, screen.height, outerWidth, outerHeight, innerWidth]"
PLACE = """async () => {
  const look = "[Intl.DateTimeFormat().resolvedOptions().timeZone, navigator.language]";
  const worker = new Worker(URL.createObjectURL(new Blob([`postMessage(${look})`])));
  const inWorker = await new Promise((resolve) => { worker.onmessage = (event) => resolve(event.data); });
  return [Intl.DateTimeFormat().resolvedOptions().timeZone, navigator.language, ...inWorker];
}"""


class Proxy(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_CONNECT(self):
        self.send_response(200)
        self.end_headers()

    def do_GET(self):
        url = self.path if self.path.startswith("http") else f"http://{self.headers['Host'].removesuffix(':80')}{self.path}"
        seen.append((url, self.headers.get("Accept-Language", "")))
        found = url == "http://where.test/json"
        body = json.dumps({"country": "DE", "timezone": "Europe/Berlin"}).encode() if found else b"<p>hi</p>"
        self.send_response(200)
        self.send_header("Content-Type", "application/json" if found else "text/html")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


def lookups():
    return sum(path == "http://where.test/json" for path, _ in seen)


async def main(site):
    proxy = {"server": f"http://127.0.0.1:{site.server_port}"}
    async with async_playwright() as playwright:
        with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as folder:
            saved, sizes = pathlib.Path(folder, "stophium.json"), set()
            for run in range(2):
                context = await open_profile(
                    playwright, folder, proxy, lookup="http://where.test/json", executable_path=sys.argv[1]
                )
                page = context.pages[0]
                await page.goto("http://site.test/")
                assert await page.evaluate(PLACE) == ["Europe/Berlin", "de-DE"] * 2
                assert await page.evaluate("localStorage.run ?? null") == (str(run - 1) if run else None)
                width, height = map(int, json.loads(saved.read_text())["screen"].split("x"))
                assert await page.evaluate(SCREEN) == [width, height, width, height - 48, width]
                sizes.add((width, height))
                await page.evaluate("(run) => { localStorage.run = run; }", run)
                await context.close()
            assert len(sizes) == 1, "A profile keeps its screen"
            assert lookups() == 1, "The place is asked for once"
            context = await open_profile(
                playwright,
                folder,
                {**proxy, "username": "other", "password": "secret"},
                lookup="http://where.test/json",
                executable_path=sys.argv[1],
            )
            await context.close()
            assert lookups() == 2, "Another username can be another place"
            assert "secret" not in saved.read_text()
        assert all(language.startswith("de") for path, language in seen if path == "http://site.test/")
        seen.clear()
        with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as folder:
            context = await open_profile(playwright, folder, executable_path=sys.argv[1])
            await context.close()
        assert not [path for path, _ in seen if "where" in path], "No proxy, no lookup"


with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Proxy) as site:
    threading.Thread(target=site.serve_forever, daemon=True).start()
    asyncio.run(main(site))
    site.shutdown()
