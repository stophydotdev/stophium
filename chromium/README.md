# chromium

Chromium at the tag in `VERSION`, with our C++ in `src/` and our changes in `patches/`.

## Layout

- `VERSION`: the Chromium tag every patch applies to.
- `args.gn`: release build flags. They include Google Chrome's H.264 and AAC codecs, because plain Chromium lacks them and pages can tell.
- `src/`: our own C++. `build.sh` copies it to `src/stophium/` in the Chromium tree. New behaviour lives here, so the patches stay small and survive each Chromium major.
  `src/block/` is also a Rust crate in the CLI's workspace: `build.sh build` compiles it into `libstophium_block`, beside `chrome`, so the browser reads the engine files the CLI writes with the same adblock version.
- `patches/`: one fingerprint surface per patch, applied in the order `series` lists. `0001` makes Chromium report what Google Chrome reports, `01xx` the captured device (hardware, screen, GPU strings, storage quota), `02xx` headless, `03xx` readback noise, `04xx` fonts, `05xx` OS identity and voices, `06xx` WebRTC and proxy timing, `07xx` CDP input, `08xx` WebGL and WebGPU profile.

- `devices/`: the device record schema and `capture.html`, the page that captures a record on a real device. Records that ship go in `stophium/devices/<id>.json`: every build embeds them, and `stophium install` or the first `--os` unpacks them into `~/.cache/stophium/devices`, where `stophium --os windows` picks one captured on Windows. `--device <file>` names one. The browser reads it through `--stophium-persona`, an internal switch name.
- `checks/`: scripts that load probe pages in a build and compare what they report with a device record. `scoreboard.py` scores a browser against public bot-detection pages and flags a page that used to pass; its docstring has the commands.

A patch never creates a file: new files go in `src/`. `cargo xtask repo` enforces that, and that `series` lists every patch exactly once.

## Build

Use a Debian or Ubuntu x64 build host with at least 100 GB of free disk per target, Git, rsync, sudo and Cargo. The default target is Linux x64.

```sh
chromium/build.sh fetch ~/w             # depot_tools, the Chromium source at VERSION, build deps
chromium/build.sh check ~/w             # apply the series, build out/dev/chrome and stophium_unittests, run the tests
chromium/build.sh build ~/w release     # the optimised release build
```

`check` prints `CHECK PASS`, or the patch that failed to apply, or the compile errors.

### Linux ARM64

The published Stophium browser for 0.1.0 is Linux x64. The ARM64 CLI is available separately. To prepare an ARM64 browser on the same x64 host, install rustup and run

```sh
STOPHIUM_PLATFORM=linux-arm64 chromium/build.sh release ~/stophium-cache
```

This downloads a separate checkout under `~/stophium-cache/linux-arm64/<VERSION>`. Chromium supplies the ARM64 sysroot, Clang and LLD. The build uses the repository's Rust toolchain with the `aarch64-unknown-linux-gnu` target for the shared library. Packaging needs `aarch64-linux-gnu-strip` from `binutils-aarch64-linux-gnu`. The ARM64 build leaves the x64 optimization profile disabled.

Keep `STOPHIUM_PLATFORM` set for individual `fetch`, `build` and `pack` commands on that checkout. The cross-build produces the archive and `src/out/release/stophium_unittests`. Before publishing, copy both to a Linux ARM64 machine, unpack the archive beside the test binary, and run

```sh
./stophium_unittests --gtest_brief=1
./chrome --version
```

Check the version against `chromium/VERSION` and run the Playwright workload below on that machine. The combined `check` command requires a native build.

### Build and verify on GitHub

On the public repository, run **Actions → linux arm64 → Run workflow** on `main` with the SHA256 input empty. The workflow uses standard GitHub-hosted Ubuntu runners. It has no paid runner fallback.

Each x64 job uses a compressed filesystem on the disposable runner. The hosted build uses Chromium's small checkout configuration, four Ninja jobs and no ThinLTO to reduce the memory required for linking. The stage budget is five hours including setup. If compilation reaches that limit, the workflow saves the source, tools and Ninja outputs as a one-day artifact. The next job resumes at the same path. A compiler error stops the build immediately. Four stages are available.

When compilation finishes, the ARM64 job checks the candidate checksum, runs the native tests and tests the packaged browser. Only a passing run produces `verified-linux-arm64` for release review. The workflow leaves published downloads unchanged.

### Verify an external build on GitHub

To run the native tests without an ARM machine, use a draft release to transfer the browser and tests from the builder. From the repository root, run

```sh
version=$(cat chromium/VERSION)
work="$HOME/stophium-cache/linux-arm64/$version"
tar -cf "$work/candidate.tar" -C "$work" "stophium-chromium-$version-linux-arm64.tar.gz" \
  -C src/out/release stophium_unittests
sha256sum "$work/candidate.tar"
gh release create "candidate-chromium-$version-linux-arm64" --draft --target "$(git rev-parse HEAD)" \
  --title "Linux ARM64 candidate $version" --notes "For native verification only" "$work/candidate.tar"
```

Run **Actions → linux arm64 → Run workflow** on `main` with the SHA256 printed on the builder. This workflow uses a standard GitHub ARM64 runner and never starts CodeBuild. It checks the digest before extracting, runs the C++ tests, confirms the browser version and runs 50 Playwright contexts. A successful run produces `verified-linux-arm64` for review.

Leave the transfer draft unpublished. Workflow artifacts in a public repository are visible to signed-in users. Add only the verified browser archive to the pinned Chromium release and merge its checksum into the existing `SHA256SUMS`. Preserve the entries for all other platforms.

## Test a browser

On Linux with Node 24, run the same local workload with either driver:

```sh
npm ci --prefix packages/node
node packages/node/test/browser.ts /path/to/chrome playwright 50 4
node packages/node/test/browser.ts /path/to/chrome patchright 50 4
```

Each run opens 50 fresh contexts, four at a time. It checks input, cookie and local storage isolation, reloads and cleanup. JSON lines report launch time, memory after each batch (PSS of processes reported by CDP), and context latency and throughput. Compare only completed runs on an idle host. A short run does not establish long-term memory stability.

## AWS build

The workflow is off by default. From the repository root, preview the CloudFormation changes using an available AWS GitHub App connection for `stophydotdev/stophium` in the same region:

```sh
aws cloudformation deploy --region us-east-1 --stack-name stophium-builder \
  --template-file chromium/codebuild.yml --capabilities CAPABILITY_IAM \
  --parameter-overrides ConnectionArn="$CONNECTION_ARN" --no-execute-changeset
```

Review the change set before executing it. The template creates an on-demand Linux x64 CodeBuild runner, its IAM role and a seven-day log group. It does not create persistent storage. Only set `CHROMIUM_AWS_ENABLED=true` in GitHub repository variables after approving compute and logging costs. The workflow allows one build at a time, for up to six hours. This is not a spending cap.

For incremental builds, mount persistent storage on the builder and set the CodeBuild environment variable `CHROMIUM_CACHE` to its mount point. An absent mount fails the job. Without the variable, builds use temporary storage. Keep the volume private to trusted release jobs. Storage can incur charges even when no build runs.

`chromium/build.sh release <cache>` locks one workspace per target and Chromium version. The x64 cache stays at `<cache>/<VERSION>`. It keeps the checkout, Ninja outputs and Cargo artifacts, reapplies changed patch series and updates only changed source files. Every build runs packaging. Native builds also run the C++ tests on the builder. Remove an idle version directory to reclaim space or force a clean build. Do not edit the cached checkout by hand.

Run **Actions → chromium → Run workflow** on `main`. CodeBuild compiles and tests the pinned browser. A GitHub-hosted runner unpacks the archive, checks the version, runs the browser workload and creates a draft with `SHA256SUMS`. Review and publish the draft before tagging the CLI. This workflow builds Linux x64 only.

Set the repository variable `CHROMIUM_SCHEDULE=true` to check on the 1st and 15th at 06:17 UTC. Both manual and scheduled runs skip AWS when the pinned version already has a draft or published release. The schedule does not change `VERSION` or limit manual runs.

## Release

`stophium install` downloads the browser for the CLI's `VERSION` from the GitHub release `chromium-<VERSION>`, so publish that release before you tag a CLI release (`release.yml` stops until it exists). It holds:

- `stophium-chromium-<VERSION>-<platform>.tar.gz` for each platform built (`linux-x64`, `linux-arm64`, `macos-arm64`, `windows-x64`), with the browser at the archive's root: `chrome`, `chrome.exe` on Windows, `Chromium.app/Contents/MacOS/Chromium` on macOS, and `libstophium_block` beside it for `--block`.
- `stophium-browser_<VERSION>_<amd64|arm64>.deb` and `stophium-browser-<VERSION>-1.<x86_64|aarch64>.rpm` for each Linux archive. They unpack it into `/opt/stophium/<VERSION>/`, link `/usr/bin/stophium-chrome` to its `chrome`, and depend on the shared libraries it links. `install` uses that browser instead of downloading.
- `SHA256SUMS`, as `sha256sum` prints it. `install` and `install.sh` refuse a file that doesn't match.

Publishing the release runs **browser packages** (`packages.yml`). It takes `package.sh` and `nfpm.yaml` from the workflow's own ref and the Linux archives from the release, checks each archive against its own `SHA256SUMS` line and stops if one has none, builds both packages from each archive, installs the x64 ones in clean `debian:bookworm`, `ubuntu:24.04` and `fedora:latest` containers and runs `stophium-chrome --version`, then attaches them and adds them to `SHA256SUMS`. If you attach an archive later, such as arm64, run it again from **Actions → browser packages** with the tag. When the browser links a new library, add it to both dependency lists in `nfpm.yaml`.

`install.sh` is the `curl … | sh` installer the README links from `main`. It installs the `.deb` or `.rpm` with apt, dnf, yum or zypper, falls back to unpacking the archive on other glibc systems, and refuses musl and other operating systems and architectures. Only the x64 packages on those three containers are tested; arm64 packages exist only once an arm64 archive is attached.

`build.sh pack` makes the archive from a Linux build, in the work folder for the selected target. It checks every executable and shared library against the target architecture. Use `--dry-run` to validate and list the files without writing an archive.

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
