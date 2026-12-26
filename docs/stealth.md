# Stealth

Stophium changes Chromium itself, so there is no script for a page to find.

| What a page can check | Stophium |
|---|---|
| `navigator.webdriver` | false |
| `Headless` in the user agent | gone |
| Browser name | Google Chrome, like its TLS and HTTP/2 fingerprints |
| DevTools reading what the page logs | hidden |
| Screen, taskbar and scrollbars | like a 1920 x 1080 desktop |
| Mouse, clicks and keys | curved paths, held 40 to 60 ms |
| Google's voices | all 19 listed |
| WebRTC | local address masked, and none shown behind a proxy. With stophwright, none is ever shown |

## Use it with stophwright

Stophium hides the browser, and stophwright hides the library driving it. On the same
page, plain Playwright reported a 1280 x 720 screen and left its name in `evaluate`
stacks. stophwright did neither.

## Results

One round in December 2026, on Intel, headless, from an AWS address, without a library:

| Check | Result |
|---|---|
| reCAPTCHA v3 | 0.9 |
| Cloudflare Turnstile | Passed, with and without a click |
| Device and Browser Info | "You are human!" |
| Sannysoft, Rebrowser | Nothing found |
| CreepJS | 0% headless, 38% "like headless" |
| Incolumitas | Fails `WEBDRIVER`, 35 other checks OK |

The Incolumitas failure is a false alarm: Chrome fails the same check with
`navigator.webdriver` set to false, because the check only looks for the property.

The same release on ARM, from a GitHub runner, matched Intel on Device and Browser Info,
Sannysoft, Rebrowser, CreepJS and Incolumitas. reCAPTCHA and Turnstile were not run there.

Sites also judge your IP address and behavior, so your results can differ.

## Known gaps

- **No GPU:** Stophium reports only graphics the machine has. Without a GPU there is no
  WebGL or WebGPU, as in Chrome on Linux since version 139, and a site can notice. Let its
  user write to `/dev/dri/renderD128` to use a real one. WebGPU then works on the cards
  Chrome allows. We have not tested a GPU yet. The results above are from a release that
  still named an Intel card. Without WebGL, Sannysoft marks its two WebGL rows red.
- **Software WebGL:** `--use-angle=swiftshader-webgl` turns it on and names an Intel card. A
  site can notice that it is slow, or that an ARM machine has an Intel card.
- **No camera or microphone:** a server has none, and Stophium does not invent them. You can
  [pass real ones in](guide/docker.md).
- **Widevine** is missing, and a page can check for it.
