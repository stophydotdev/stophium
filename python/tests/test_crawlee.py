import asyncio
import os
import threading
from collections.abc import Generator
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import cast
from urllib.parse import urlsplit

import pytest
from crawlee.crawlers import PlaywrightCrawler, PlaywrightCrawlingContext
from crawlee.storage_clients import MemoryStorageClient
from playwright.async_api import Page, async_playwright
from typing_extensions import override

from stophium import launch_async
from stophium.crawlee import crawlee_options

os.environ.setdefault(
    "STOPHIUM_BIN", str(Path(__file__).resolve().parents[2] / "target" / "debug" / "stophium")
)

PAGES = {
    "/": '<a href="/a">a</a> <a href="/b">b</a>',
    "/a": '<a href="/b">b</a>',
    "/b": '<a href="/">home</a>',
}
SURFACE = """() => JSON.stringify({
    userAgent: navigator.userAgent,
    platform: navigator.platform,
    languages: [...navigator.languages],
    webdriver: navigator.webdriver,
})"""


async def read_surface(page: Page) -> str:
    surface = cast("object", await page.evaluate(SURFACE))
    assert isinstance(surface, str)
    return surface


class Handler(BaseHTTPRequestHandler):
    user_agents: list[str] = []  # noqa: RUF012 shared with the test through the class

    def do_GET(self) -> None:
        self.user_agents.append(self.headers.get("user-agent", ""))
        html = PAGES.get(self.path)
        self.send_response(404 if html is None else 200)
        self.send_header("content-type", "text/html")
        self.end_headers()
        self.wfile.write((html or "not found").encode())

    @override
    def log_message(self, format: str, *args: object) -> None:
        pass


@contextmanager
def serve() -> Generator[str]:
    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    thread = threading.Thread(target=server.serve_forever)
    thread.start()
    try:
        yield f"http://127.0.0.1:{server.server_port}"
    finally:
        server.shutdown()
        thread.join()
        server.server_close()


def test_crawlee_options_builds_a_pool_for_the_identity_without_crawlee_fingerprints() -> None:
    pool = crawlee_options(chrome="/opt/stophium/chrome", seed=7, args=["--lang=ja"])[
        "browser_pool"
    ]
    launch = pool.plugins[0].browser_launch_options
    assert launch["executable_path"] == "/opt/stophium/chrome"
    assert launch["args"] == ["--stophium-seed=7", "--lang=ja"]
    assert pool.plugins[0].browser_new_context_options == {"extra_http_headers": {}}


@pytest.mark.skipif("STOPHIUM_CHROME" not in os.environ, reason="needs a browser binary")
def test_a_crawlee_crawl_sees_the_same_browser_as_a_direct_launch() -> None:
    args = ["--no-sandbox"]

    async def read_direct(origin: str) -> str:
        async with async_playwright() as playwright:
            browser = await launch_async(playwright, args=args)
            try:
                page = await browser.new_page()
                await page.goto(origin)
                return await read_surface(page)
            finally:
                await browser.close()

    async def crawl(origin: str) -> dict[str, str]:
        crawled: dict[str, str] = {}
        crawler = PlaywrightCrawler(
            **crawlee_options(args=args),
            storage_client=MemoryStorageClient(),
            max_request_retries=0,
        )

        @crawler.router.default_handler
        async def handle(context: PlaywrightCrawlingContext) -> None:
            crawled[urlsplit(context.request.url).path or "/"] = await read_surface(context.page)
            await context.enqueue_links()

        await crawler.run([origin])
        return crawled

    Handler.user_agents.clear()
    with serve() as origin:
        direct = asyncio.run(read_direct(origin))
        crawled = asyncio.run(crawl(origin))

    assert sorted(crawled) == ["/", "/a", "/b"]
    assert all(surface == direct for surface in crawled.values())
    direct_user_agent, *crawled_user_agents = Handler.user_agents
    assert direct_user_agent in direct
    assert set(crawled_user_agents) == {direct_user_agent}
