# Opening many pages at once

Use one browser, and give each page its own context so they do not share cookies:

```python
import asyncio
import os
from stophwright.async_api import async_playwright

async def title(browser, url):
    context = await browser.new_context()
    page = await context.new_page()
    await page.goto(url)
    text = await page.title()
    await context.close()
    return text

async def main():
    async with async_playwright() as p:
        browser = await p.chromium.launch(executable_path=os.path.expanduser("~/.local/bin/stophium"))
        urls = [f"https://quotes.toscrape.com/page/{n}/" for n in range(1, 5)]
        print(await asyncio.gather(*(title(browser, url) for url in urls)))
        await browser.close()

asyncio.run(main())
```

- **Limit how many run at once.** Our [benchmark](../benchmarks.md) used 10 tabs on 4 cores.
- **Close every context you open.**
- **Pages that need no login can share a context.** Opening tabs in one is faster than
  a new context each time.

## Scrape mode

`--stophium-scrape` trades safety and some page features for speed. It is off by default.
Use it with one context, and open a tab for each page:

```python
browser = await p.chromium.launch(executable_path=path, args=["--stophium-scrape"])
context = await browser.new_context()
```

It suits reading many public pages. Do not log in with it, or let an agent click around.

In a test build it opened 16% more pages a minute than the same tabs without it, with 14%
less CPU and 18% less memory (median of 5 runs, 8 tabs, 4 cores, local pages).

- **Sites are not kept apart.** Pages from different sites can share a process, so one that
  breaks out of the page can read the others. Chromium's sandbox stays on.
- **Only the newest tab is shown.** The others see `visibilityState` "hidden", no focus and
  no animation frames. A site can check for that.
- **Hidden tabs do not scroll with the wheel or load lazy content.** In them `click`,
  `mouse.wheel` and `scroll_into_view_if_needed` wait until they time out. Reading, `fill`,
  `select_option`, `screenshot` and `pdf` work.
- **`await page.bring_to_front()`** shows a tab when you need the rest.
