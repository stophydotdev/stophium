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
