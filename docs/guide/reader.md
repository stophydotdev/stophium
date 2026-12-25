# Reading pages faster

Many pages already have their text in the HTML. `stophium.py` comes with the browser.
It returns that text without drawing the page, and loads the page normally when the
text is not there.

Install stophwright as in the [quick start](quick-start.md), then save this as `read.py`:

```python
import asyncio
import os
from stophwright.async_api import async_playwright
from stophium import Reader

async def main():
    async with async_playwright() as p:
        browser = await p.chromium.launch(executable_path=os.path.expanduser("~/.local/bin/stophium"))
        reader = await Reader.open(await browser.new_context())
        print(await reader.read("https://quotes.toscrape.com", ".text"))
        await browser.close()

asyncio.run(main())
```

```sh
PYTHONPATH=~/.local/share/stophium/current python read.py
```

| | |
|---|---|
| `Reader.open(context)` | Opens a reader in its own tab. Readers in a context share one more |
| `reader.read(url, selector, timeout=30)` | The text of every match, as a list |
| `reader.page` | The page, when it had to load normally |
| `reader.close()` | Closes its tab, and the shared one after the last reader |

`read` raises `TimeoutError` when nothing matches in time, and `ConnectionError` when
the page cannot load.

- If only part of the text is in the HTML, you get only that part.
- The site sees a page request with no images or scripts after it. Load pages normally
  where that matters.
- Each reader handles one page at a time. Open several to read in parallel.
