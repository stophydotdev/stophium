# Quick start

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/stophydotdev/stophium/main/install.sh | sh
```

It works on Linux, Intel/AMD or ARM, and needs no root. It checks the download and
adds `stophium` to `~/.local/bin`. Run it again to [update](updates.md).

A fresh server also needs Chromium's libraries. After installing stophwright below, see
[Troubleshooting](troubleshooting.md).

## Python

Needs Python 3.11.4 or later.

```sh
python3 -m venv .venv && . .venv/bin/activate
pip install stophwright
```

```python
import os
from stophwright.sync_api import sync_playwright

with sync_playwright() as p:
    browser = p.chromium.launch(executable_path=os.path.expanduser("~/.local/bin/stophium"))
    page = browser.new_page()
    page.goto("https://quotes.toscrape.com")
    print(page.title())
    browser.close()
```

stophwright has Playwright's API, so [Playwright's docs](https://playwright.dev/python/docs/intro)
cover clicking, typing and screenshots. You do not need `stophwright install`.

## Node.js

```sh
npm install stophwright
```

```js
import { homedir } from "node:os";
import { chromium } from "stophwright";

const browser = await chromium.launch({ executablePath: `${homedir()}/.local/bin/stophium` });
const page = await browser.newPage();
await page.goto("https://quotes.toscrape.com");
console.log(await page.title());
await browser.close();
```

## Puppeteer

```sh
npm install puppeteer-core
```

```js
import { homedir } from "node:os";
import puppeteer from "puppeteer-core";

const browser = await puppeteer.launch({
  executablePath: `${homedir()}/.local/bin/stophium`,
  defaultViewport: null,
});
const page = await browser.newPage();
await page.goto("https://quotes.toscrape.com");
console.log(await page.title());
await browser.close();
```

## With a window

Pass `headless=False` in Python, or `headless: false` in Node.js. On a server, run it
under Xvfb.

The other pages use the `p`, `browser` and `page` from the Python example.
