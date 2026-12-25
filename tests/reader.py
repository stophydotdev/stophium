"""Checks python/stophium.py against a real browser. Needs stophwright: reader.py <chrome>."""

import asyncio
import collections
import contextlib
import http.server
import pathlib
import sys
import threading
import time

from stophwright.async_api import Error, async_playwright

sys.path.insert(0, str(pathlib.Path(__file__).parent.parent / "python"))
from stophium import Reader, new_page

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
    "/buttons": (
        200,
        HTML,
        b"<button id=a>a</button><button id=b style='margin:400px'>b</button>"
        b"<script>clicks = 0; onclick = (e) => { clicks += e.isTrusted; }</script>",
    ),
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


async def frame_time(page):
    return await page.evaluate("""() => new Promise((resolve) => {
      const start = performance.now();
      let frames = 0;
      const next = () => ++frames === 10 ? resolve((performance.now() - start) / 10) : requestAnimationFrame(next);
      next();
    })""")


async def check_windows(browser, root):
    context = await browser.new_context()
    pages = await asyncio.gather(*(new_page(context) for _ in range(4)))
    assert len(set(pages)) == len(context.pages) == 4, "a page was mixed up"

    async def click(page):
        await page.goto(f"{root}/buttons")
        for _ in range(3):
            await page.click("#a")
            await page.click("#b")
        assert await page.evaluate("clicks") == 6

    await asyncio.gather(*map(click, pages))
    times = await asyncio.gather(*map(frame_time, pages))
    assert max(times) < 200, f"a page draws slowly: {times}"
    await pages[0].evaluate("document.cookie = 'a=b'")
    assert await pages[3].evaluate("document.cookie") == "a=b", "cookies are not shared"
    for page in pages:
        await page.close()
    await context.close()
    context = await browser.new_context()
    pages = [await context.new_page(), await new_page(context)]
    times = await asyncio.gather(*map(frame_time, pages))
    assert max(times) < 200, f"a page draws slowly: {times}"
    await context.close()


async def main():
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    root = f"http://127.0.0.1:{server.server_port}"
    async with async_playwright() as playwright:
        browser = await playwright.chromium.launch(executable_path=sys.argv[1])
        await check_windows(browser, root)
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
        readers = await asyncio.gather(*(Reader.open(context) for _ in range(3)))
        assert len(context.pages) == 5, "readers do not share a parser"
        texts = await asyncio.gather(*(r.read(f"{root}/plain", "p") for r in readers))
        assert texts == [["café", "two"]] * 3
        await readers[0].close()
        await readers[0].close()
        assert await readers[1].read(f"{root}/plain", "p") == ["café", "two"]
        parser = next(p for p in context.pages if p not in [r.page for r in [reader, *readers]])
        closed = asyncio.Event()
        parser.once("close", lambda _: closed.set())
        with contextlib.suppress(Error):
            await parser.goto("chrome://crash")
        await asyncio.wait_for(closed.wait(), 5)
        assert await reader.read(f"{root}/plain", "p") == ["café", "two"]
        for each in (reader, *readers[1:]):
            await each.close()
        assert not context.pages, "a tab stayed open"
        reader = await Reader.open(context)
        assert await reader.read(f"{root}/plain", "p") == ["café", "two"]
        await reader.close()
        await browser.close()


asyncio.run(main())
print("reader passed")
