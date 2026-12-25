# Stophium

A stealthy, lighter Chromium for browser agents and scraping. Works with
[stophwright](https://github.com/stophydotdev/stophwright), Puppeteer, browser-use
and any CDP client.

- **Fast:** reads about 3x more articles per minute than Chromium
- **Stealthy:** hides automation in the browser itself, with no plugins
- **Human:** curved mouse paths, natural clicks and typing
- **Clean:** blocks ads and trackers by default

## Install

Linux, Intel/AMD or ARM:

```sh
curl -fsSL https://raw.githubusercontent.com/stophydotdev/stophium/main/install.sh | sh
```

Or Docker:

```sh
docker run -d --security-opt seccomp=unconfined -p 127.0.0.1:9222:9222 ghcr.io/stophydotdev/stophium
```

Keep port 9222 on localhost. Anyone who can reach it controls the browser.

## Use

```sh
pip install stophwright
```

```python
import os
from stophwright.sync_api import sync_playwright

with sync_playwright() as p:
    browser = p.chromium.launch(executable_path=os.path.expanduser("~/.local/bin/stophium"))
    page = browser.new_page()
    page.goto("https://example.com")
    print(page.title())
```

With Docker, use `p.chromium.connect_over_cdp("http://127.0.0.1:9222")` instead.

## Results

| | Stophium | Chromium |
|---|---|---|
| Articles per minute | **219** | 74 |
| CPU per article | **1.08 s** | 3.18 s |
| Peak memory | **1,052 MB** | 1,594 MB |

reCAPTCHA v3 scored it 0.9, and it passed Cloudflare Turnstile. No browser passes
everywhere: CreepJS still calls it 38% "like headless".
[How we tested, and known gaps](docs/results.md)

## More

[Read pages faster](docs/reader.md) · [Troubleshooting](docs/troubleshooting.md) · [Build it yourself](docs/development.md)

[MIT](LICENSE), with [third-party notices](NOTICE.md). Not made or endorsed by Google.
