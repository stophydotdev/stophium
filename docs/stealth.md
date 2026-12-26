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

- **No GPU:** it names an Intel graphics card but draws in software, and a site can
  notice. The limits it reports fit the card, but speed does not: one heavy WebGL frame
  took 170 to 370 ms on 4 cores. Let its user write to `/dev/dri/renderD128` when you can. We
  have not tested a GPU in Docker. Chromium also calls software
  drawing unsafe for untrusted pages.
- **ARM:** it says it is ARM, as Chrome does there, but still names the Intel card,
  which is an unlikely pair. The checks above did not flag it, but another site could.
- **Widevine** is missing, and a page can check for it.
