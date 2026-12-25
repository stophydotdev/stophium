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
