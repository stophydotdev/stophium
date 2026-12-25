# Stophium

A stealthy, lighter Chromium for browser agents and scraping, on Linux x86-64 and ARM64.
It is ungoogled-chromium plus our patches.

## What we never trade away

1. **Security.** The sandbox, site isolation and memory safety stay on.
2. **Stealth.** Speed never costs it. Match what real Chrome shows, not what looks tidy.
3. **Simplicity.** Fewer patches and fewer lines. Delete a layer when you can.

## Where things live

- `patches/`: our changes to Chromium. This is the product.
- `filter/`: ad and tracker blocking. The only Rust.
- `python/stophium.py`: the reader helper that ships with the browser.
- `src/`: a small C++20 launcher for local checks. Trusted URLs only.
- `scripts/`, `docker/`, `install.sh`: build, package and install.
- `docs/`: for users, except `docs/contributing.md`.

## How to get hurt

1. **Changing an earlier patch's lines in a later patch.** `patches/apply.sh` must work
   twice in a row, and each patch must reverse on its own.
2. **Trusting `scripts/check` for a patch.** It runs the stock browser. A patch needs a
   native build and `tests/stealth.py` on it.
3. **Interrupting a first build during setup.** The source folder is left half made. Start again.
4. **Building Chromium on someone's own computer without asking.** It takes hours.
5. **Claiming a value we cannot back up.** If WebGL reports a size, drawing at that size must work.
6. **Shipping GPL lists or Widevine.** Their licenses do not allow it. See `NOTICE.md`.

## Before you push

- `scripts/setup` once per clone, `scripts/format` before each commit, `scripts/check` once at the end.
- Changed what a page sees? Compare with real Chrome of the same version.
- Changed `stophium.py`? Run `tests/reader.py`.
- Changed speed? Give the workload, correct pages per minute, CPU and peak memory.
- Changed the docs? Run every example you touched.

## Pull requests

- Nobody pushes to `main`. One change each, titled `type(scope): summary` in lowercase.
- Say what you ran, what you saw and what you could not check.
- End with `Built by <model> in <harness>`.
- Comments only for public API docs and constraints outside our control.
- Keep Stophy's billing, routing and accounts out of this repository.
