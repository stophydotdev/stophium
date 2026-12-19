<p align="center">
  <img src=".github/icon.svg" width="80" height="80" alt="Stophium logo">
</p>

<h1 align="center">Stophium</h1>

Use Chromium from Rust, Node.js, TypeScript, Python or a terminal. The Rust
library controls Chromium directly. The Node and Python libraries return
Playwright browser objects, so you can use locators, interact with pages,
take screenshots and reuse an open browser.

## Install

The packages target Linux x64, Linux arm64 and Apple Silicon. `install()`
downloads the Chromium build for **Linux x64**. On other systems, provide an
existing Chromium executable with `STOPHIUM_CHROME` and skip `install()`.

Install the browser once per machine or container image. Each SDK checks
the archive against the release checksum and reuses the same versioned
cache. Set `STOPHIUM_HOME` to choose a writable cache directory.

### Node.js and TypeScript

Use Node.js 20 or newer. npm adds the CLI for your platform.

```sh
npm install stophium playwright-core
```

```js
import { install, launch } from "stophium";

await install();
const browser = await launch();
try {
  const page = await browser.newPage();
  await page.setContent("<h1>Hello</h1>");
  console.log(await page.getByRole("heading").innerText());
} finally {
  await browser.close();
}
```

See the [Node guide](packages/node/README.md) for static document extraction.

### Python

Use Python 3.11 or newer in a virtual environment. The wheel for your
platform includes the CLI.

```sh
pip install stophium
```

```python
from playwright.sync_api import sync_playwright
from stophium import install, launch

install()
with sync_playwright() as playwright:
    browser = launch(playwright)
    try:
        page = browser.new_page()
        page.set_content("<h1>Hello</h1>")
        print(page.locator("h1").inner_text())
    finally:
        browser.close()
```

See the [Python guide](packages/python/README.md) for async examples.

### Rust

Use Rust 1.100 or newer on Linux or macOS.

```sh
cargo add stophium
```

The [native API](stophium/README.md) is synchronous. Dropping
each handle closes its page or browser.

```rust
fn main() -> Result<(), stophium::Error> {
    stophium::install()?;
    let browser = stophium::launch()?;
    let mut page = browser.new_page()?;
    page.goto("data:text/html,<h1>Hello</h1>")?;
    println!("{}", page.text()?);
    Ok(())
}
```

### Terminal

The CLI comes with the Node and Python packages, or install it alone with
`cargo install stophium --locked`.

```sh
stophium install
stophium open 'data:text/html,<title>Guide</title><p>Hello</p>'
stophium get title
stophium close
```

Run `stophium serve` to connect another Chrome DevTools Protocol client.

## Contributing

See the [contribution guide](.github/CONTRIBUTING.md) and [browser build
instructions](chromium/README.md). Run `cargo xtask ci` before opening a PR.
Report security issues through the [security policy](.github/SECURITY.md).

## License

Stophium source is distributed under the [MIT License](LICENSE).
Chromium and its dependencies retain their respective licenses. See
`chrome://credits` in Chromium and the [trademark policy](.github/TRADEMARK.md).
Use Stophium on pages you have permission to access.
