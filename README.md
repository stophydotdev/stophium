<p align="center">
  <img src=".github/icon.svg" width="80" height="80" alt="Stophium logo">
</p>

<h1 align="center">Stophium</h1>

Use Chromium from Rust, Node.js, TypeScript, Python or a terminal. The Rust
library controls Chromium directly. The Node and Python libraries return
Playwright browser objects, so you can use locators, interact with pages,
take screenshots and reuse an open browser.

## Version 0.1.0

The [release downloads](https://github.com/stophydotdev/stophium/releases)
include a Chromium build for **Linux x64**. The CLI and Playwright packages
also target Linux arm64 and Apple Silicon. On those systems, provide an
existing Chromium executable with `STOPHIUM_CHROME` and skip `install()`.

Install the browser once per machine or container image. Each SDK checks
the archive against the release checksum and reuses the same versioned
cache. Set `STOPHIUM_HOME` to choose a writable cache directory.

### Node.js and TypeScript

Use Node.js 20 or newer. On Linux x64, install both packages from GitHub.
For Linux arm64 or Apple Silicon, replace `linux-x64` with `linux-arm64` or
`macos-arm64`.

```sh
base=https://github.com/stophydotdev/stophium/releases/download/v0.1.0
npm install "$base/stophium-0.1.0.tgz" "$base/stophium-cli-linux-x64-0.1.0.tgz" playwright-core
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

Use Python 3.11 or newer in a virtual environment. Install the wheel for
your platform from the release. On Linux x64, run

```sh
base=https://github.com/stophydotdev/stophium/releases/download/v0.1.0
python -m pip install "$base/stophium-0.1.0-py3-none-manylinux_2_17_x86_64.musllinux_1_2_x86_64.whl"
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

Use Rust 1.100 or newer on Linux or macOS. Add `stophium = "0.1.0"` to
your dependencies. The [native API](stophium/README.md) is synchronous. Dropping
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

The CLI comes with the Node and Python packages. You can also download the
standalone executable or use `cargo install stophium --version 0.1.0 --locked`.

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
