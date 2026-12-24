# Stophium

C++20 stealth browser on `ungoogled-chromium` with a Rust `adblock-rust`
C-ABI bridge (`filter/`).

## Invariants

- **Chromium-layer stealth only.** Fix detection tells in C++, Blink, V8, or GN
  args. Do not inject JS overrides.
- **Sandbox enabled.** Never disable Chromium's sandbox.
- **Trusted URLs only locally.** The local launcher has no SSRF guard or tenant
  isolation.
- **Keep anti-bot resources intact.** Do not disable images, CSS, WebGL, or
  remove `filter/allowlist.txt` exceptions.
- **Minimal Rust.** Keep Rust confined to `filter/`.

## Patch workflow

- Put single-purpose patches in `patches/network/` or `patches/stealth/` and
  list them in `patches/series`.
- Pin every touched upstream Chromium/V8 file by SHA-256 in `scripts/setup`.
- Do not leave untracked edits in `.tools/source/build/src`.
- Cover every behavior or stealth change with a local fixture test in
  `tests/browser.py` or `tests/stealth.py` (main frame, iframe, Worker, HTTP
  headers, and CDP where applicable).

## Verification

- `scripts/setup` — once per clone.
- `scripts/format` — before committing.
- `scripts/check` — required local gate (format, patch apply, Rust clippy/test,
  C++ build, `clang-tidy`, `ctest`).
- `scripts/build-browser` — full Docker Chromium build and native `ctest`.

## Style & PRs

- C++ comments: public API docs and external constraints only.
- One change per PR, lowercase `type(scope): summary` title, include real
  verification output, state anything unverified, and end agent PRs with
  `Built by <model> in <harness>`.
