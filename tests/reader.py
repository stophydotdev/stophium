"""Checks python/stophium.py against a real browser. Needs Playwright: reader.py <chrome>."""

import asyncio
import collections
import http.server
import pathlib
import sys
import threading
import time

from playwright.async_api import async_playwright

sys.path.insert(0, str(pathlib.Path(__file__).parent.parent / "python"))
from stophium import Reader, free_memory

HTML = "text/html; charset=utf-8"
PAGES = {
    "/plain": (200, HTML, b"<script src=/app.js></script><p>caf\xc3\xa9</p><p> two </p>"),
    "/latin": (200, "text/html", b"<meta charset=iso-8859-1><p>caf\xe9</p>"),
    "/drawn": (200, HTML, b"<iframe src=/plain></iframe><script src=/app.js></script>"),
    "/undeclared": (200, "text/html", b"<p>caf\xe9</p>"),
    "/unknown": (200, "text/html; charset=utf-8mb4", b"<p>two</p>"),
    "/noscript": (200, HTML, b"<body><noscript><p>turn it on</p></noscript><script src=/app.js></script>"),
    "/empty": (200, HTML, b"<p></p><script src=/fill.js></script>"),
    "/fill.js": (
        200,
        "text/javascript",
        b"setTimeout(() => (document.querySelector('p').textContent = 'filled'), 300)",
    ),
    "/denied": (403, HTML, b"<b>denied</b><script src=/app.js></script>"),
    "/none": (404, HTML, b"<b>nothing</b>"),
    "/app.js": (200, "text/javascript", b"document.body.innerHTML += '<p>added</p>'"),
}
seen = collections.Counter()


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        seen[self.path] += 1
        if self.path == "/slow":
            time.sleep(6)
        if self.path == "/moved":
            self.send_response(302)
            self.send_header("Location", "/plain")
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        status, kind, body = PAGES.get(self.path, PAGES["/none"])
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


async def main():
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    root = f"http://127.0.0.1:{server.server_port}"
    async with async_playwright() as playwright:
        browser = await playwright.chromium.launch(executable_path=sys.argv[1])
        context = await browser.new_context()
        reader = await Reader.open(context)
        assert await reader.read(f"{root}/plain", "p") == ["café", "two"]
        assert await reader.read(f"{root}/moved", "p") == ["café", "two"]
        assert await reader.read(f"{root}/latin", "p") == ["café"]
        assert seen["/app.js"] == 0, "a page was drawn"
        assert await reader.read(f"{root}/drawn", "p") == ["added"]
        assert seen["/drawn"] == 1, "a page was downloaded twice"
        assert reader.page.url == f"{root}/drawn"
        assert await reader.read(f"{root}/denied", "p") == ["added"]
        assert await reader.read(f"{root}/undeclared", "p") == ["café"]
        assert await reader.read(f"{root}/unknown", "p") == ["two"]
        assert await reader.read(f"{root}/noscript", "p") == ["added"]
        assert await reader.read(f"{root}/empty", "p") == ["filled"]
        assert await reader.read(f"{root}/plain", "text=two") == ["two"]
        assert await reader.read(f"{root}/plain", "p") == ["café", "two"]
        for url, error in (
            ("http://127.0.0.1:1/", ConnectionError),
            (f"{root}/none", TimeoutError),
            (f"{root}/slow", TimeoutError),
        ):
            started = time.monotonic()
            try:
                await reader.read(url, "p", timeout=2)
            except error:
                assert time.monotonic() - started < 4
                continue
            raise AssertionError(f"{url} did not raise {error.__name__}")
        assert await reader.read(f"{root}/plain", "p") == ["café", "two"]
        slow, waiting = await asyncio.gather(
            reader.read(f"{root}/slow", "p", timeout=3),
            reader.read(f"{root}/plain", "p", timeout=1),
            return_exceptions=True,
        )
        assert isinstance(slow, TimeoutError) and isinstance(waiting, TimeoutError)
        assert await reader.read(f"{root}/plain", "p") == ["café", "two"]
        await reader.close()
        page = await context.new_page()
        await page.goto(f"{root}/plain")
        await page.evaluate("unused = new WeakRef(new Array(1e6)); ticks = 0; setInterval(() => ticks++, 20)")
        assert await page.evaluate("unused.deref() !== undefined")
        await free_memory(browser)
        assert await page.evaluate("unused.deref() === undefined"), "unused memory was kept"
        before = await page.evaluate("ticks")
        await page.wait_for_function("before => ticks > before + 2", arg=before, timeout=2000)
        await browser.close()


asyncio.run(main())
print("reader passed")
