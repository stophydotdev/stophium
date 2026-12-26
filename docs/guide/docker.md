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

The image runs on Intel/AMD and ARM. To stay on one version, use its tag, such as
`ghcr.io/stophydotdev/stophium:159.0.8154.112-1`.

## Real devices

Stophium lists only the cameras and microphones the machine has. Pass real ones in, with
the group that may use them:

```sh
docker run -d --security-opt seccomp=unconfined --shm-size 512m \
  --device /dev/video0 --group-add "$(stat -c %g /dev/video0)" \
  --device /dev/snd --group-add "$(stat -c %g /dev/snd/timer)" \
  -p 127.0.0.1:9222:9222 ghcr.io/stophydotdev/stophium
```

Leave out the lines for devices you do not have. We tested a camera this way, not a microphone.
