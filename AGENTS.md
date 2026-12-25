# Stophium

Build the browser in C++20. Keep Rust limited to the adblock-rust bridge.
Use ungoogled-chromium with its sandbox enabled. Never run untrusted
customer requests through the local launcher.

- Run `scripts/setup` once per clone. Run `scripts/format` before committing.
- Run `scripts/check` once at the end. Use local browser fixtures for behavior tests.
- Keep C++ comments for public API docs and constraints outside our control.
- Keep the launcher separate from Stophy API billing, routing and account state.
- Make one change per pull request. Use a lowercase `type(scope): summary` title.
- Include real workflow proof and disclose anything unverified. End agent PRs with
  `Built by <model> in <harness>`.

## Changing how the browser performs

- Try an idea from outside first, with a script, a switch or a DevTools command.
- Move it into `patches/` when five runs show at least 5% less memory or CPU and
  `tests/stealth.py` still passes. Then repeat the same test on the new build and
  delete the script.
- Patch only what every client should get. Decisions about sessions belong to the client.
- When an idea cannot be tried from outside, write the smallest patch that can test it,
  behind a switch that is off by default.
