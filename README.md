<p align="center">
  <img src="assets/icon.svg" width="88" height="88" alt="stophium">
</p>

<h1 align="center">stophium</h1>

<p align="center">
  <strong>The open-source stealth Chromium for scraping and AI agents.</strong><br>
  Fingerprints patched in C++, identities captured from real devices.<br>
  No license key. No session limits.
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-blue" alt="Apache-2.0"></a>
  <img src="https://img.shields.io/badge/status-pre--alpha-orange" alt="pre-alpha">
</p>

---

## Why

Anti-bot systems don't just check what your browser says. They check whether it all adds up.

Stealth plugins inject JavaScript into stock Chrome, and that injection is itself detectable. Closed stealth builds patch the browser properly, but you can't read the patches, and they charge for every concurrent session.

stophium patches Chromium's source, publishes every patch, and runs as many sessions as your hardware can hold.

## What you get

- **Patches in the engine, not on the page.** Canvas, WebGL, WebGPU, audio, fonts, screen, hardware, client hints, WebRTC, proxy timing and CDP input are each changed in C++, one surface per patch. Nothing is injected, so there's no script for a page to find.
- **Identities that agree with themselves.** Every persona is captured from a real device, so the GPU, fonts, screen, platform and timezone tell one story. A Linux server can pass as a Windows, macOS or Linux desktop.
- **Your tools, unchanged.** Playwright, Puppeteer, browser-use, Crawl4AI, Stagehand: anything that speaks the Chrome DevTools Protocol connects to stophium.
- **One binary, any language.** The `stophium` CLI fetches, launches and serves the browser. The Python and Node packages are thin wrappers around it.
- **Built to run hot.** A profile-optimised release build like Google Chrome's, many identities per browser process, and no virtual display.

## How it compares

| | Stock Playwright | JS stealth plugins | Closed stealth builds | **stophium** |
|---|---|---|---|---|
| Where fingerprints change | nowhere | injected JavaScript | Chromium C++ | **Chromium C++** |
| Patches you can read | n/a | yes | no | **yes** |
| Identities | headless defaults | randomised | randomised | **captured from real devices** |
| License key / session cap | no | no | yes | **no** |

Pass rates against public detection pages will be published from a nightly scoreboard, not claimed in this README.

## Quick look

Planned for v0.1. The API may change before release.

```bash
pip install stophium        # or: npm i stophium
stophium serve              # prints a CDP endpoint
```

```python
from playwright.sync_api import sync_playwright
import stophium

with sync_playwright() as p:
    browser = p.chromium.connect_over_cdp(stophium.serve(persona="windows-desktop"))
    page = browser.new_page()
    page.goto("https://example.com")
```

## Roadmap

- [x] Workspace and strict gates
- [ ] Chromium patch set and reproducible builds
- [ ] `stophium fetch`, `launch` and `serve`
- [ ] Nightly detection scoreboard
- [ ] Python and Node packages
- [ ] macOS and Windows builds

## Contributing

```bash
git config core.hooksPath .githooks
cargo xtask ci
```

`cargo xtask ci` runs every gate CI runs. [AGENTS.md](AGENTS.md) has the rules, for people and coding agents alike.

## Use it responsibly

stophium is built for scraping public data, testing, research and automating your own accounts. Respect each site's terms and the law where you run it.

## License

[Apache-2.0](LICENSE). Built by [Stophy](https://stophy.dev).
