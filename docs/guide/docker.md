# Docker

```sh
docker run -d --security-opt seccomp=unconfined --shm-size 512m \
  -p 127.0.0.1:9222:9222 ghcr.io/stophydotdev/stophium
```

```python
browser = p.chromium.connect_over_cdp("http://127.0.0.1:9222")
page = browser.new_context(no_viewport=True).new_page()
```

- **Keep port 9222 on localhost.** Anyone who can reach it controls the browser.
- **`seccomp=unconfined`** lets Chromium start its own sandbox. Docker's default profile blocks it.
- **`--shm-size`** gives large pages enough shared memory.

Joining a running browser uses Playwright's own code, so stophwright hides nothing
there. Without `no_viewport=True`, pages see a 1280 x 720 screen. A page can also spot
Playwright's traces when you call `evaluate`. For the best stealth, install both in one
container and use `launch()`.

Pass browser options after `serve`:

```sh
docker run -d --security-opt seccomp=unconfined --shm-size 512m \
  -p 127.0.0.1:9222:9222 ghcr.io/stophydotdev/stophium serve --stophium-no-block
```

To keep [logins](logins.md) when you replace the container, keep the profile in a folder that
user 1000 can write to, and its key in a file of its own:

```sh
docker run -d --security-opt seccomp=unconfined --shm-size 1g -p 127.0.0.1:9222:9222 \
  -v "$PWD/profiles:/profiles" -v "$PWD/shop.key:/run/shop.key:ro" ghcr.io/stophydotdev/stophium \
  serve --user-data-dir=/profiles/shop --stophium-key-file=/run/shop.key
```

Without `--stophium-key-file`, the key would be lost with the container, so Stophium refuses to
start a new profile in a volume. Mount `/home/stophium/.config/stophium` as well, or pass the key.

The image runs on Intel/AMD and ARM. To stay on one version, use its tag, such as
`ghcr.io/stophydotdev/stophium:159.0.8154.112-1`.
