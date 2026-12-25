"""Checks --stophium-scrape. Needs Playwright: scrape.py <chrome>."""

import asyncio
import http.server
import sys
import threading

from playwright.async_api import Error, async_playwright

LOOK = """async () => {
  let frames = 0;
  const count = () => { frames++; requestAnimationFrame(count); };
  count();
  await new Promise((resolve) => setTimeout(resolve, 500));
  return [document.visibilityState, document.hasFocus(), frames > 5];
}"""


class Site(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        body = b"<p>text</p>"
        if self.path == "/":
            body += b"<iframe src=http://localhost:%d/frame></iframe>" % self.server.server_port
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


async def look(playwright, url, args):
    """What the first of two tabs sees, and whether its iframe has a process of its own."""
    browser = await playwright.chromium.launch(executable_path=sys.argv[1], args=args, chromium_sandbox=True)
    context = await browser.new_context()
    page = await context.new_page()
    await page.goto(url)
    await (await context.new_page()).goto(url)
    seen = await page.evaluate(LOOK)
    assert await page.text_content("p") == "text"
    assert await page.frames[1].text_content("p") == "text"
    try:
        await context.new_cdp_session(page.frames[1])
        isolated = True
    except Error:
        isolated = False
    await browser.close()
    return seen, isolated


async def main():
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site) as site:
        threading.Thread(target=site.serve_forever, daemon=True).start()
        url = f"http://127.0.0.1:{site.server_port}/"
        async with async_playwright() as playwright:
            usual = await look(playwright, url, [])
            scrape = await look(playwright, url, ["--stophium-scrape"])
        site.shutdown()
    assert usual == (["visible", True, True], True), f"without the switch: {usual}"
    assert scrape == (["hidden", False, False], False), f"with the switch: {scrape}"
    print("scrape mode passed")


asyncio.run(main())
