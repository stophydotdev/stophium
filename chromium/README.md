# chromium

Chromium at the tag in `VERSION`, with our C++ in `src/` and our changes in `patches/`.

## Layout

- `VERSION`: the Chromium tag every patch applies to.
- `args.gn`: release build flags. They include Google Chrome's H.264 and AAC codecs, because plain Chromium lacks them and pages can tell.
- `src/`: our own C++. `build.sh` copies it to `src/stophium/` in the Chromium tree. New behaviour lives here, so the patches stay small and survive each Chromium major.
  `src/block/` is also a Rust crate in the CLI's workspace: `build.sh build` compiles it with Chromium's own Rust toolchain into `libstophium_block`, beside `chrome`, so the browser reads the engine files the CLI writes with the same adblock version.
- `patches/`: one fingerprint surface per patch, applied in the order `series` lists. `0001` makes Chromium report what Google Chrome reports, `0002` reads policies from `/etc/opt/stophium/policies` so a system Chromium's policies stay out, `01xx` the captured device (hardware, screen, GPU strings, storage quota), `02xx` headless, `03xx` readback noise, `04xx` fonts, `05xx` OS identity and voices, `06xx` WebRTC and proxy timing, `07xx` CDP input, `08xx` WebGL and WebGPU profile.

- `devices/`: the device record schema and `capture.html`, the page that captures a record on a real device. `stophium --os windows` picks a record captured on Windows from `~/.cache/stophium/devices`; `--device <file>` names one. The browser reads it through `--stophium-persona`, an internal switch name.
- `checks/`: scripts that load probe pages in a build and compare what they report with a device record. `scoreboard.py` scores a browser against public bot-detection pages and flags a page that used to pass; its docstring has the commands.

A patch never creates a file: new files go in `src/`. `cargo xtask repo` enforces that, and that `series` lists every patch exactly once.

## Build

A build needs a Linux machine with about 100 GB of free disk and as many cores as you can get.

```sh
chromium/build.sh fetch ~/w             # depot_tools, the Chromium source at VERSION, build deps
chromium/build.sh check ~/w             # apply the series, build out/dev/chrome and stophium_unittests, run the tests
chromium/build.sh build ~/w release     # the optimised release build
```

`check` prints `CHECK PASS`, or the patch that failed to apply, or the compile errors.

Linux x64 release builds use Chromium’s published compiler profile for the pinned version.
The upstream updater reuses a cached profile. Switching an existing output directory to
profile-guided optimization requires a recompile. Development builds skip the profile.

## Test a browser

On Linux with Node 24 and Python 3.10+, compare existing binaries without compiling Chromium.
Point `STOPHIUM_BIN` at the CLI or put it on `PATH`.

```sh
npm ci --prefix packages/node
export STOPHIUM_BIN="$PWD/target/debug/stophium"
python3 chromium/checks/compare.py --stophium /path/to/stophium/chrome \
  --chrome /path/to/stock/chrome --camoufox /path/to/camoufox \
  --twinr /path/to/twinr --rounds 4 --cycles 10 --concurrency 2
```

Stophium uses the Node wrapper. Playwright and Patchright share stock Chrome. Camoufox uses a compatible Playwright Firefox driver because its download protocol differs. Omit `--camoufox` to skip it. The optional `--twinr` checks the reported version against local Twinr build metadata. A matching version says nothing about network behavior.

Each round rotates launch order. Each fresh browser loads one local page per concurrent context for a memory sample. Loaded MiB per context divides Linux process-tree PSS by the number of open contexts, including shared browser overhead. Timed cycles check input, cookie and local storage isolation, reload and cleanup. After the last context closes, the benchmark waits one second outside the timed cycles and reports the whole browser’s PSS in `afterCloseMiB`. The last JSON line reports medians across launches. Compare runs at equal concurrency on an idle host. A failed cycle exits nonzero and suppresses performance targets. The observed 99.9% target needs at least 1,000 cycles. It describes only the measured workload.

For a single run with memory samples after each batch, or to check a local device record before and after reload, run

```sh
node packages/node/test/browser.ts /path/to/chrome patchright 50 4
node packages/node/test/device.ts /path/to/stophium/chrome /path/to/record.json
```

The device check covers supplied navigator and screen fields. It prints only the version and mismatched field names. Keep personal records outside the repository. Twinr network profiles cannot serve as device records.

### Scrape 50 live sites

These commands contact public sites and write page titles, short excerpts, timing and
text digests to JSON Lines. Set `STOPHIUM_BIN` as above. Use two different executables.

```sh
node packages/node/test/live.ts /path/to/stophium/chrome /path/to/chrome --batch > first.jsonl
node packages/node/test/live.ts /path/to/stophium/chrome /path/to/chrome --batch --reverse > second.jsonl
python3 chromium/checks/live.py first.jsonl second.jsonl
```

By default each browser loads one URL at a time in a fresh context. `--batch` uses up to
three different hosts at once. The browsers alternate who goes first. `--text` filters
images, fonts and media through request routing in both drivers. With `--native-text`,
Stophium filters those types in Chromium with `block: ["none", "images", "fonts", "media"]`.
The reference uses request routing for the same three types. This tests each implementation's
cost, including routing overhead. It requires a Stophium build with native filtering.
Use the same mode for both passes. Use `--skip example.org` to omit a host.
A 429 stops further requests to that host in the pass. Respect any retry delay before another run.

Each page must return a successful HTTP response, at least 200 visible characters and
the expected phrase. The timer includes context setup, extraction and cleanup. It excludes
browser launch. The report compares latency on successful pairs and derives throughput
from successful pages divided by each browser's total active batch time, including failures.
`siteWins` compares each site's average time across passes, counting only sites where both
drivers passed every time. `medianSiteSavingMs` is the median of those per-site differences.
Positive means Stophium saved time. A passing phrase check doesn't guarantee identical content. Compare the digests as well.

### Replay 50 archived sites

Use a local checkout of `scrapinghub/article-extraction-benchmark` at
`4a3bc979f76c0df73cb95fe272e2fc1b96f9f010` with its compressed HTML files.

```sh
node packages/node/test/sites.ts /path/to/archive playwright /path/to/chrome
node packages/node/test/sites.ts /path/to/archive stophium /path/to/stophium/chrome
```

The same command accepts `patchright` or `camoufox` and the corresponding executable.
It selects the first 50 distinct hosts by sorted record ID with at least 50 reference words.
Each page runs in a fresh context with scripts disabled and outside requests blocked.
A page passes if at least 90% of the reference article’s consecutive five-word sequences
appear in visible text. Compare each host’s digest to check the full normalized text.
This measures static content compatibility. It cannot measure live site access or bot detection.

## AWS build

The workflow is off by default. From the repository root, preview the CloudFormation changes using an available AWS GitHub App connection for `stophydotdev/stophium` in the same region:

```sh
aws cloudformation deploy --region us-east-1 --stack-name stophium-builder \
  --template-file chromium/codebuild.yml --capabilities CAPABILITY_IAM \
  --parameter-overrides ConnectionArn="$CONNECTION_ARN" --no-execute-changeset
```

Review the change set before executing it. The template creates an on-demand Linux x64 CodeBuild runner, its IAM role and a seven-day log group. It does not create persistent storage. Only set `CHROMIUM_AWS_ENABLED=true` in GitHub repository variables after approving compute and logging costs. The workflow allows one build at a time, for up to six hours. This is not a spending cap.

For incremental builds, mount persistent storage on the builder and set the CodeBuild environment variable `CHROMIUM_CACHE` to its mount point. An absent mount fails the job. Without the variable, builds use temporary storage. Keep the volume private to trusted release jobs. Storage can incur charges even when no build runs.

`chromium/build.sh release <cache>` locks one workspace per Chromium version. It keeps the checkout, Ninja outputs and Cargo artifacts, reapplies changed patch series and updates only changed source files. Tests and packaging run every time. Remove an idle version directory to reclaim space or force a clean build. Do not edit the cached checkout by hand.

Run **Actions → chromium → Run workflow** on `main`. CodeBuild compiles and tests the pinned browser. A GitHub-hosted runner unpacks the archive, checks the version, runs the browser workload and creates a draft with `SHA256SUMS`. Review and publish the draft before tagging the CLI. This workflow builds Linux x64 only.

Set the repository variable `CHROMIUM_SCHEDULE=true` to check on the 1st and 15th at 06:17 UTC. Both manual and scheduled runs skip AWS when the pinned version already has a draft or published release. The schedule does not change `VERSION` or limit manual runs.

## Release

`stophium install` downloads the browser for the CLI's `VERSION` from the GitHub release `chromium-<VERSION>`, so publish that release before you tag a CLI release (`release.yml` stops until it exists). It holds:

- `stophium-chromium-<VERSION>-<platform>.tar.gz` for each platform built (`linux-x64`, `linux-arm64`, `macos-arm64`, `windows-x64`), with the browser at the archive's root: `chrome`, `chrome.exe` on Windows, `Chromium.app/Contents/MacOS/Chromium` on macOS, and `libstophium_block` beside it for `--block`.
- `SHA256SUMS`, as `sha256sum` prints it. `install` refuses an archive that doesn't match.

`build.sh pack` makes the archive from a Linux build, for the machine's platform (`linux-x64` or `linux-arm64`), in the work folder. It strips unneeded symbols from a temporary copy of `chrome` and leaves the build output intact. It stops if a file is missing. Use `--dry-run` to list the files.

```sh
chromium/build.sh build ~/w release
chromium/build.sh pack ~/w release
version=$(cat chromium/VERSION) && commit=$(git rev-parse HEAD)
(cd ~/w && sha256sum stophium-chromium-$version-*.tar.gz > SHA256SUMS)
gh release create chromium-$version --repo stophydotdev/stophium --target $commit \
  ~/w/stophium-chromium-$version-*.tar.gz ~/w/SHA256SUMS
```

## Write a patch

1. In `~/w/src`, commit the series as it applies today, then edit on top of it.
2. Save your change as one surface: `git -C ~/w/src diff --src-prefix=a/ --dst-prefix=b/ HEAD > chromium/patches/0NNN-<surface>.patch`.
3. Add it to `series` and run `chromium/build.sh check ~/w`.

A patch earns its place by changing a detection result. One that only looks closer to Chrome on paper is cut.
