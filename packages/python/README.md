# Stophium for Python

Stophium supports Python 3.11 or later on Linux x64, Linux arm64 and Apple
Silicon. Each wheel includes the CLI for its platform. The browser download
is available for Linux x64. Install the package in your virtual environment.

```sh
pip install stophium
```

## Load a page

Call `install()` once during setup. It downloads the browser, verifies the
archive checksum and returns the executable path. Later calls reuse the cache.
The Python package handles installation without a separate CLI command.

```python
from playwright.sync_api import sync_playwright
from stophium import install, launch

chrome = install()
with sync_playwright() as playwright:
    browser = launch(playwright, chrome=chrome, headless=True)
    try:
        page = browser.new_page()
        page.set_content("<h1>Welcome</h1>")
        print(page.locator("h1").inner_text())
    finally:
        browser.close()
```

## Use asyncio

```python
import asyncio

from playwright.async_api import async_playwright
from stophium import install_async, launch_async


async def main():
    chrome = await install_async()
    async with async_playwright() as playwright:
        browser = await launch_async(playwright, chrome=chrome, headless=True)
        try:
            page = await browser.new_page()
            await page.set_content("<h1>Welcome</h1>")
            print(await page.locator("h1").inner_text())
        finally:
            await browser.close()


asyncio.run(main())
```

Both examples print `Welcome`. To use an existing browser, skip installation
and pass its executable path as `chrome`. If you omit `chrome`, Stophium checks
`STOPHIUM_CHROME` and then the cached browser.
