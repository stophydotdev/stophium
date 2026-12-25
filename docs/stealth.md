# Stealth

Stophium changes Chromium itself, so there is no script for a page to find.

| What a page can check | Stophium |
|---|---|
| `navigator.webdriver` | false |
| `Headless` in the user agent | gone |
| Browser name | Google Chrome, like its TLS and HTTP/2 fingerprints |
| DevTools reading what the page logs | hidden |
| Screen, taskbar and scrollbars | like a 1920 x 1080 desktop |
| Google's voices | all 19 listed |
| WebRTC | local address masked, and none shown behind a proxy. With stophwright, none is ever shown |

## Use it with stophwright

Stophium hides the browser, and stophwright hides the library driving it. On the same
page, plain Playwright reported a 1280 x 720 screen and left its name in `evaluate`
stacks. stophwright did neither.

stophwright also moves the mouse along curved paths and holds keys and buttons for 40 to
60 ms. The browser adds none of this itself, so Puppeteer, plain Playwright and
`connect_over_cdp` click and type like a script. Where no site checks,
`launch(input="fast")` turns it off.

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

Sites also judge your IP address and behavior, so your results can differ.

## Known gaps

- **No GPU:** it names an Intel graphics card but draws in software, and a site can
  notice. Let its user write to `/dev/dri/renderD128` when you can. We
  have not tested a GPU in Docker. Chromium also calls software
  drawing unsafe for untrusted pages.
- **ARM:** it says it is ARM, as Chrome does there, but still names the Intel card.
  Bot checks have not been run on ARM.
- **Widevine** is missing, and a page can check for it.
