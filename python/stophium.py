"""Playwright helpers: read pages without drawing them, and open profiles that fit their proxy."""

import asyncio
import contextlib
import json
import pathlib
import random
import re

from playwright.async_api import Error

_FIND = r"""([body, type, selector]) => {
  const bytes = Uint8Array.from(atob(body), (c) => c.charCodeAt(0));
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


# Common sizes of a Linux desktop at 100% scale.
_SCREENS = ("1920x1080", "2560x1440", "1366x768", "1600x900", "1440x900", "1680x1050", "1920x1200")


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
        parser = await context.new_page()
        session = await context.new_cdp_session(page)
        tree = await session.send("Page.getFrameTree")
        return cls(page, parser, session, tree["frameTree"]["frame"]["id"])

    async def close(self):
        await self.page.close()
        await self._parser.close()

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
        return await self._parser.evaluate(_FIND, [body["body"], kind, selector])


async def open_profile(playwright, folder, proxy=None, lookup="https://ipinfo.io/json", **options):
    """Open a saved profile whose time zone and language fit where its proxy is.

    The first time, or when the proxy's server or username changes, this asks the lookup
    address through the proxy where it is. Without a proxy it asks nobody. Without a window,
    each profile also gets its own screen size. Both are kept in the folder.
    Other options go to launch_persistent_context, and win over what this chose.
    """
    options = {
        "executable_path": pathlib.Path(__file__).with_name("chrome"),
        "chromium_sandbox": True,
        "no_viewport": True,
        **options,
    }
    saved = pathlib.Path(folder, "stophium.json")
    known = json.loads(saved.read_text()) if saved.exists() else {}
    profile = {"screen": random.choice(_SCREENS), **known}
    if proxy:
        used = [proxy["server"], proxy.get("username")]
        if profile.get("proxy") != used:
            profile |= {"proxy": used, **await _place(playwright, proxy, lookup, options)}
        options = {"proxy": proxy, "timezone_id": profile["timezone"], "locale": profile["locale"], **options}
    if profile != known:
        saved.parent.mkdir(parents=True, exist_ok=True)
        saved.write_text(json.dumps(profile))
    if options.get("headless") is not False:
        width, height = map(int, profile["screen"].split("x"))
        options["args"] = [
            f"--screen-info={{0,0 {width}x{height} workAreaBottom=48}}",
            f"--window-size={width},{height - 48}",
            *(options.get("args") or []),
        ]
    return await playwright.chromium.launch_persistent_context(folder, **options)


async def _place(playwright, proxy, lookup, options):
    request = await playwright.request.new_context(proxy=proxy)
    try:
        answer = await request.get(lookup)
        if not answer.ok:
            raise ConnectionError(f"{lookup} answered {answer.status}")
        found = await answer.json()
    finally:
        await request.dispose()
    browser = await playwright.chromium.launch(
        executable_path=options["executable_path"], chromium_sandbox=options["chromium_sandbox"]
    )
    try:
        page = await browser.new_page()
        language = await page.evaluate("(country) => new Intl.Locale('und-' + country).maximize().language", found["country"])
    finally:
        await browser.close()
    return {"timezone": found["timezone"], "locale": f"{language}-{found['country']}"}
