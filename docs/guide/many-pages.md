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

## Using less memory

`free_memory` makes every open page give back memory it no longer uses. Pages keep
running, so call it once pages have loaded, or when an agent is waiting:

```python
from stophium import free_memory

await free_memory(browser)
```

Import `stophium` as in [reading pages faster](reader.md).

### Putting a page to sleep

A sleeping page uses almost no CPU. Playwright and stophwright keep every page awake,
so this needs a client that talks to DevTools directly. Send these to the page, on one
session that stays open:

| | |
|---|---|
| Sleep | `Emulation.setFocusEmulationEnabled` `{"enabled": false}`, then `Page.setWebLifecycleState` `{"state": "frozen"}` |
| Wake | `Page.setWebLifecycleState` `{"state": "active"}`, then `Emulation.setFocusEmulationEnabled` `{"enabled": true}` |

- **Send both wake commands.** After the first alone, the page runs but still thinks it is hidden.
- **Sleeping closes WebSockets.** Chat and live pages must reconnect, so keep those awake.
- Text in forms, scroll position and storage survive.
- The page sees the same events as when someone switches tabs.
