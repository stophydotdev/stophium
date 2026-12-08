<p align="center">
  <a href="https://stophy.dev">
    <img src="assets/icon.svg" width="80" height="80" alt="stophium logo">
  </a>
</p>

<h1 align="center">stophium</h1>

<p align="center">The open-source stealth browser for scrapers and AI agents.</p>

<p align="center">
  <a href="https://github.com/stophydotdev/stophium/discussions"><strong>Discussions</strong></a> ·
  <a href="https://github.com/stophydotdev/stophium/issues/new?template=detection_report.yml">Report a detection</a> ·
  <a href="CONTRIBUTING.md">Contributing</a> ·
  <a href="https://stophy.dev">Stophy</a>
</p>

stophium is Chromium with its fingerprints patched in C++. Point Playwright, Puppeteer or your agent at it, and a website sees an ordinary desktop browser instead of automation.

It works with anything that speaks the Chrome DevTools Protocol: Playwright, Puppeteer, browser-use, Crawl4AI, Stagehand, and your own code.

> [!NOTE]
> stophium is pre-alpha. The patches are moving over from Stophy's Chromium fork now, and v0.1 ships a Linux build with Python and Node packages.

## What you get

- **Nothing to detect.** Every change lives in Chromium's C++. There are no injected scripts and no telltale flags for a page to find.
- **Real identities.** Each persona is captured from a real device, so the GPU, fonts, screen and timezone agree with each other. Run on a Linux server and look like a Windows laptop.
- **Your code, unchanged.** Keep your Playwright or Puppeteer scripts. Swap the browser, not the API.
- **Any language.** One `stophium` binary fetches, launches and serves the browser. Python and Node get thin packages; everything else connects over CDP.
- **No keys, no caps.** No account, no license key, no session limit. Run as many browsers as your machine can hold.
- **Open.** Every patch is public under the MIT License, one fingerprint surface per patch. Read exactly what changes, and why.

## Try it

Coming with v0.1:

```bash
pip install stophium     # or: npm i stophium
stophium serve           # prints a CDP endpoint
```

```python
from playwright.sync_api import sync_playwright
import stophium

with sync_playwright() as p:
    browser = p.chromium.connect_over_cdp(stophium.serve(persona="windows-laptop"))
    page = browser.new_page()
    page.goto("https://example.com")
```

### Crawl with Crawlee

[Crawlee](https://crawlee.dev) brings the request queue, retries, concurrency and storage; stophium brings the browser. `crawleeOptions()` and `crawlee_options()` turn off Crawlee's own fingerprint injection, which would contradict the persona, and keep Crawlee from adding a user agent of its own.

```bash
npm i stophium crawlee playwright   # or: pip install "stophium[crawlee]"
```

```ts
import { PlaywrightCrawler } from "crawlee";
import { crawleeOptions } from "stophium/crawlee";

const { browserPool } = await crawleeOptions({ persona: "windows-laptop" });
const crawler = new PlaywrightCrawler({
  browserPool,
  requestHandler: async ({ page, enqueueLinks }) => {
    console.log(await page.title());
    await enqueueLinks();
  },
});
await crawler.run(["https://example.com"]);
await browserPool.destroy();
```

```python
from crawlee.crawlers import PlaywrightCrawler, PlaywrightCrawlingContext
from stophium.crawlee import crawlee_options

crawler = PlaywrightCrawler(**crawlee_options(persona="windows-laptop"))


@crawler.router.default_handler
async def handle(context: PlaywrightCrawlingContext) -> None:
    print(await context.page.title())
    await context.enqueue_links()


await crawler.run(["https://example.com"])
```

Crawlee still opens pages in a Playwright persistent context, and in Node it routes the browser through a local proxy server, as it does for every browser. In Python, pass the browser options (`headless`, `proxy`, `args`) to `crawlee_options()`, not to `PlaywrightCrawler`: Crawlee rejects them next to a `browser_pool`.

## "So what's the catch?"

There isn't one. stophium comes out of [Stophy](https://stophy.dev)'s scraping API, which has to get past real bot walls every day. Stophy earns its money from that hosted service, not by selling you the browser.

Other stealth browsers keep their patches closed and charge for every concurrent session. We think the browser should be open: you can read every patch, run it anywhere, and fork it if we ever head the wrong way.

## Contributing

There is one maintainer, so small, focused changes are the ones that get merged.

- The most useful thing you can send is a [detection report](https://github.com/stophydotdev/stophium/issues/new?template=detection_report.yml): a page that catches stophium, and whether stock Chrome passes there.
- Read [CONTRIBUTING.md](CONTRIBUTING.md) before you open a pull request. `cargo xtask ci` runs every check CI runs.
- Put ideas and questions in [Discussions](https://github.com/stophydotdev/stophium/discussions).

## License

The source code is licensed under the [MIT License](LICENSE). The license doesn't cover the stophium and Stophy names or logo: fork freely, under your own name. See [TRADEMARK.md](TRADEMARK.md).

Use stophium to collect public data, test, research and automate your own accounts, within each site's terms and the law where you run it.
