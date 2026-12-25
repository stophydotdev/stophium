# Read pages faster

Many pages already have their text in the HTML. `stophium.py`, installed with the
browser, returns it without drawing the page, and loads the page normally when it is
not there. It needs stophwright (`pip install stophwright`).

Save this as `read.py`:

```python
import asyncio
import os
from stophwright.async_api import async_playwright
from stophium import Reader

async def main():
    async with async_playwright() as p:
        browser = await p.chromium.launch(
            executable_path=os.path.expanduser("~/.local/bin/stophium")
        )
        reader = await Reader.open(await browser.new_context())
        print(await reader.read("https://example.com", "p"))
        await browser.close()

asyncio.run(main())
```

```sh
PYTHONPATH=~/.local/share/stophium/current python read.py
```

- If only part of the text is in the HTML, you get only that part.
- The site sees a page request with no images or scripts after it. Load pages
  normally where that matters.
- Each reader handles one page at a time. Open several to read in parallel.
