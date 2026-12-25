# Results

## Speed

71 news articles from 8 sites, one browser, one context, 4 cores, no GPU, median
of 2 runs in December 2026. An article counts when it has 90% of the text Chromium
shows after a full load. Each browser was driven over CDP, without a library.

| | Correct articles per minute | CPU per article | Peak memory |
|---|---|---|---|
| **Stophium**, 10 tabs | 219 (215 to 222) | 1.08 s | 1,052 MB |
| Chromium, 4 tabs (its best) | 74 (73 to 75) | 3.18 s | 1,594 MB |
| Chromium, 10 tabs | 59 (58 to 59) | 4.08 s | 2,362 MB |

Most of the gap is ads and trackers that Stophium does not load.

## Bot checks

One round on the x86-64 build, headless, from an AWS address:

| Check | Result |
|---|---|
| reCAPTCHA v3 | 0.9 |
| Cloudflare Turnstile | Passed, with and without a click |
| Device and Browser Info | "You are human!" |
| Sannysoft, Rebrowser | Nothing found |
| CreepJS | 0% headless, 38% "like headless" |
| Incolumitas | Fails `WEBDRIVER`, 35 other checks OK |

The TLS and HTTP/2 fingerprints match Google Chrome 159. Sites also judge your IP
address and behavior, so your results can differ.

## Known gaps

- Without a GPU, Stophium names an Intel graphics card but draws in software, and a
  site can notice. Give it `/dev/dri/renderD128` when you can.
- Chromium calls that software drawing unsafe for untrusted pages.
- Widevine is not included, because Google does not allow it. To play protected
  video, put Chrome's `WidevineCdm` folder beside `chrome`.
- Speed and bot checks have not been measured on ARM.
