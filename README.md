# Stophium

A stealthy, lighter Chromium for browser agents and scraping. Works with
[stophwright](https://github.com/stophydotdev/stophwright), Puppeteer and any
CDP client.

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
docker run -d --security-opt seccomp=unconfined --shm-size 512m \
  -p 127.0.0.1:9222:9222 ghcr.io/stophydotdev/stophium
```

Keep port 9222 on localhost. Anyone who can reach it controls the browser.

**Netflix, Spotify and other protected media** need Widevine, closed-source DRM software
from Google that Stophium does not include. A first install in a terminal asks if you want
it. To download it from Google later or from a script, add `--widevine`:

```sh
curl -fsSL https://raw.githubusercontent.com/stophydotdev/stophium/main/install.sh | sh -s -- --widevine
```

By installing it, you agree to Google's terms of use. See the [notice](NOTICE.md#widevine).
Signing in to other sites, such as banks, does not need it.

## Use

Needs Python 3.11.4 or later, in a virtual environment:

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

With Docker, use `p.chromium.connect_over_cdp("http://127.0.0.1:9222")` and
`browser.new_page(no_viewport=True)` instead. It hides less: see [Docker](docs/guide/docker.md).

## Results

| | Stophium | Chromium |
|---|---|---|
| Articles per minute | **219** | 74 |
| CPU per article | **1.08 s** | 3.18 s |
| Peak memory | **1,052 MB** | 1,594 MB |

reCAPTCHA v3 scored it 0.9, and it passed Cloudflare Turnstile. No browser passes
everywhere: CreepJS still calls it 38% "like headless".
How we tested: [speed](docs/benchmarks.md), [stealth and known gaps](docs/stealth.md).

## More

[Docs](docs/README.md) · [Read pages faster](docs/guide/reader.md) · [Troubleshooting](docs/guide/troubleshooting.md) · [Build it yourself](docs/contributing.md)

[MIT](LICENSE), with [third-party notices](NOTICE.md). Not made or endorsed by Google.
