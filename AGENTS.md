# stophium

Open-source stealth Chromium for scraping and AI agents: fingerprints patched in C++, identities captured from real devices, one `stophium` CLI with thin Python and Node wrappers.

## Gates

- `cargo xtask ci` runs the Rust gates CI runs: fmt, clippy, nextest and typos. Done means it exits 0.
- `packages/node`, `packages/python` and `chromium/checks` have their own commands; CI runs them when their folder changes. `cargo deny` and `cargo-machete` run daily.
- `cargo xtask repo` runs the fast ones: file size and plain comments.
- Enable the hook once per clone: `git config core.hooksPath .githooks`.

Every lint is `deny`; nothing warns. When a lint is wrong for one item, write `#[expect(clippy::name, reason = "...")]` on that item. The reason states the constraint.

## Layout

Each top-level folder is lowercase, one word, and exists only once it holds code.

- `chromium/` the browser: `patches/`, our C++ in `src/`, `devices/`, `checks/` and `build.sh`. Its README covers building and writing a patch.
- `stophium/` the crate. Its library core is `src/browser/`, `src/net/`, `src/state/` and `src/cdp/`. `src/cli/` is the `stophium` binary: fetch, launch, serve, detect, and named sessions that agents drive one command at a time. It sits behind the default `cli` feature, so `default-features = false` builds the library without clap.
- `packages/` one wrapper per language. `node/` and `python/` run `stophium args`, then Playwright's own `chromium.launch()`.
- `xtask/` the repository gates.
- `.github/` CI, templates and the contributing, security and trademark policies.

Files imported from Stophy's fork that are over the size limit are listed in `SIZE_EXCEPTIONS` in `xtask/src/repo.rs`. Split one only once a build verifies it, then delete its line.

Tool configs live in `Cargo.toml` and `.cargo/`.

## Code

- Names carry the meaning. `///` docs on public items are the only comments; a constraint we cannot change goes in the docs of the item it binds.
- Each file stays under 3,000 tokens. Split a growing file into siblings named for each job.
- Write output through `std::io::Write` on a locked handle; return `ExitCode` from `main`.
- Tests cover behaviour that matters, next to the code in `#[cfg(test)] mod tests`.

## Pull requests

- Title: `type(scope): what changed`, lowercase. Types: `feat`, `fix`, `perf`, `refactor`, `test`, `docs`, `chore`, `ci`. Scope is the folder, or `repo` for root files.
- Body sections: What, Why, How, Proof (command and output, or a screenshot). End with `Built by <model> (<model id>) in <harness>`.
- One problem per PR, under 1,500 changed lines. `Cargo.lock`, `LICENSE` and `.patch` files don't count.
- Squash-merge with the PR title.
