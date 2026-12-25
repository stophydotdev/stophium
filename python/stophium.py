"""Faster ways to open and read pages through stophwright."""

import asyncio
import contextlib
import re
import uuid

from stophwright.async_api import Error

_FIND = r"""([body, type, selector]) => {
  const bytes = Uint8Array.fromBase64(body);
  const start = new TextDecoder("latin1").decode(bytes.subarray(0, 1024));
  const charset = /charset=["']?([\w-]+)/i.exec(type) ?? /<meta[^>]+charset=["']?([\w-]+)/i.exec(start);
  try {
    const html = new TextDecoder(charset?.[1] ?? "utf-8", { fatal: !charset }).decode(bytes);
    const page = new DOMParser().parseFromString(html, "text/html");
    page.querySelectorAll("noscript").forEach((e) => e.remove());
    return [...page.querySelectorAll(selector)].map((e) => e.textContent.trim()).filter(Boolean);
  } catch {
    return null;
  }
}"""


async def new_page(context):
    """Open a page in a window of its own, sharing the context's cookies.

    Chromium draws tabs behind another about once a second, and every click waits for that.
    """
    if not hasattr(context, "_stophium_lock"):
        context._stophium_lock = asyncio.Lock()
        context._stophium_id = None
    async with context._stophium_lock:
        if not context._stophium_id:
            opened = context.pages
            page = opened[0] if opened else await context.new_page()
            session = await context.new_cdp_session(page)
            info = await session.send("Target.getTargetInfo")
            await session.detach()
            context._stophium_id = info["targetInfo"]["browserContextId"]
            if not opened:
                return page
    url = f"about:blank#{uuid.uuid4()}"
    params = {"url": url, "browserContextId": context._stophium_id, "newWindow": True}
    browser = await context.browser.new_browser_cdp_session()
    try:
        async with context.expect_page(lambda page: page.url == url) as opened:
            await browser.send("Target.createTarget", params)
        return await opened.value
    finally:
        await browser.detach()


class _Parser:
    """One blank tab that every reader in a context shares."""

    def __init__(self, context):
        self._context = context
        self._lock = asyncio.Lock()
        self._page = None
        self._readers = 0

    @classmethod
    def of(cls, context):
        if not hasattr(context, "_stophium_parser"):
            context._stophium_parser = cls(context)
        return context._stophium_parser

    async def join(self):
        await self._open()
        self._readers += 1

    async def leave(self):
        self._readers -= 1
        if not self._readers and self._page:
            page, self._page = self._page, None
            await page.close()

    async def find(self, *args):
        page = await self._open()
        return await page.evaluate(_FIND, args)

    async def _open(self):
        async with self._lock:
            if not self._page:
                self._page = await self._context.new_page()
                self._page.once("crash", self._crashed)
            return self._page

    async def _crashed(self, page):
        if self._page is page:
            self._page = None
        await page.close()


class Reader:
    """Reads one page at a time in one tab. Open several in a context to read in parallel."""

    def __init__(self, page, parser, session, frame):
        self.page = page
        self._parser = parser
        self._session = session
        self._frame = frame
        self._paused = asyncio.Queue()
        self._lock = asyncio.Lock()
        session.on("Fetch.requestPaused", self._paused.put_nowait)

    @classmethod
    async def open(cls, context):
        page = await context.new_page()
        session = await context.new_cdp_session(page)
        tree = await session.send("Page.getFrameTree")
        parser = _Parser.of(context)
        await parser.join()
        return cls(page, parser, session, tree["frameTree"]["frame"]["id"])

    async def close(self):
        parser, self._parser = self._parser, None
        await self.page.close()
        if parser:
            await parser.leave()

    async def read(self, url, selector, timeout=30):
        """Return the text of every element that matches selector.

        When the HTML has a match, the page is never drawn and its scripts never run.
        Otherwise it loads normally, stays open in self.page, and this waits for a match.
        A page that keeps only part of its text in the HTML gives only that part.
        """
        async with asyncio.timeout(timeout), self._lock:
            try:
                return await self._read(url, selector)
            except BaseException:
                with contextlib.suppress(Error):
                    await self._session.send("Page.stopLoading")
                    await self._session.send("Fetch.disable")
                raise

    async def _read(self, url, selector):
        while not self._paused.empty():
            self._paused.get_nowait()
        patterns = [{"resourceType": "Document", "requestStage": "Response"}]
        await self._session.send("Fetch.enable", {"patterns": patterns})
        navigation = asyncio.ensure_future(self._session.send("Page.navigate", {"url": url}))
        response = await self._response(navigation)
        found = response and await self._find(response, selector)
        if found:
            await self._session.send(
                "Fetch.failRequest",
                {"requestId": response["requestId"], "errorReason": "Aborted"},
            )
        elif response:
            await self._continue(response)
        await self._session.send("Fetch.disable")
        result = await navigation
        if found:
            return found
        if "errorText" in result:
            raise ConnectionError(f"{url}: {result['errorText']}")
        matches = self.page.locator(selector).filter(has_text=re.compile(r"\S"))
        await matches.first.wait_for(state="attached", timeout=0)
        texts = await matches.all_text_contents()
        return [text.strip() for text in texts if text.strip()]

    async def _response(self, navigation):
        while True:
            paused = asyncio.ensure_future(self._paused.get())
            try:
                await asyncio.wait({paused, navigation}, return_when=asyncio.FIRST_COMPLETED)
            finally:
                if not paused.done():
                    paused.cancel()
            if paused.cancelling():
                return None
            event = paused.result()
            status = event.get("responseStatusCode", 0)
            if event["frameId"] == self._frame and not 300 <= status < 400:
                return event
            await self._continue(event)

    async def _continue(self, event):
        await self._session.send("Fetch.continueRequest", {"requestId": event["requestId"]})

    async def _find(self, response, selector):
        headers = {h["name"].lower(): h["value"] for h in response.get("responseHeaders", [])}
        kind = headers.get("content-type", "")
        if response.get("responseStatusCode") != 200 or "html" not in kind:
            return None
        body = await self._session.send(
            "Fetch.getResponseBody", {"requestId": response["requestId"]}
        )
        return await self._parser.find(body["body"], kind, selector)
