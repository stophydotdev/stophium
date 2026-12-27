# Contributing

Install Clang, clang-format, clang-tidy, CMake 3.25+, Ninja, Make, stable Rust from
[rustup](https://rustup.rs) with Clippy and rustfmt, Python 3, patch, curl, xz
and Chromium runtime libraries.
See [CI](../.github/workflows/ci.yml) for the Ubuntu sandbox profile.

```sh
scripts/setup
scripts/check
build/check/stophium https://example.com
```

Setup verifies the pinned browser, libsodium, JSON header and filter downloads, then
enables the formatting hook. The prebuilt browser uses a private DevTools pipe
to pause requests in the page while the launcher checks them. The
local path waits up to 30 seconds for browser responses. The filter
library lives under `filter/target/release` and is required at runtime.

## Native browser

```sh
scripts/build-browser
build/native/stophium https://example.com
```

The native build needs Git, Docker with Buildx, substantial free disk space
and a long compile. It uses two Ninja jobs by default. Set `JOBS` to change it.
On Ubuntu, the CI AppArmor profile targets the stock browser. For the native
build, scope a profile to `.tools/source/build/src/out/Default/chrome` as well.
The script checks out [portablelinux](https://github.com/ungoogled-software/ungoogled-chromium-portablelinux)
and its ungoogled-chromium patches under `.tools/source`, applies the Stophium
patches, builds Chromium and runs the same loopback test. Rerun the command
to resume Ninja. Upstream Docker packages and toolchain downloads can change.

The native browser blocks ads and trackers by default. Pass `--stophium-no-block`
to load everything. Chromium needs `libstophium_filter.so` beside its executable
and filters initial HTTP(S) subresource requests on a thread of its own.
Top-level documents, later redirect hops and WebSockets are outside this hook.

The native browser hides automation by itself, for any CDP client that runs
`chrome --headless`. `tests/stealth.py` checks what a page sees.
Give it a GPU at `/dev/dri/renderD128` when you can. Without one, software
rendering draws pixels the GPU it names would not. Chromium calls that
software path, SwiftShader, unsafe for untrusted pages.

## Encrypted profiles

`stophium-launch` ships beside `chrome` and starts in its place. It only runs `chrome` when
there is no `--user-data-dir`, when a client made that folder for one run (`src/folder.cc` has
their names), or when it holds an unencrypted profile. Otherwise `src/launch.cc` opens the
profile in `/dev/shm` and runs two processes: one passes signals on and exits like the browser,
the other encrypts and cleans up even when a client kills the first. `src/keys.cc` keeps the
keys. `tests/sealed.py` checks this in a real browser.

`src/profile.cc` has the file format: a name, a version byte, a random id that names the key,
then a libsodium secretstream (XChaCha20-Poly1305) in 64 KiB messages. Raise the version when
the format changes.

## Packages and Docker

The build runs on x86-64. `ARCH=arm64` cross-compiles the browser and its filter
for ARM64, without the tests, which need an ARM64 machine.

```sh
scripts/package                     # x86-64, after scripts/build-browser
ARCH=arm64 scripts/build-browser
ARCH=arm64 scripts/package
```

`scripts/package` writes `dist/stophium-<version>-linux-<arch>.tar.xz` with its
checksum and licenses. The Docker image uses the package for its platform.
Add `--platform linux/arm64` to both commands for ARM64:

```sh
docker build --build-arg VERSION=159.0.8154.112-1 -t stophium -f docker/Dockerfile .
docker run --security-opt seccomp=unconfined -p 127.0.0.1:9222:9222 stophium
```

Publishing a GitHub release with both packages runs
[the image workflow](../.github/workflows/image.yml), which tests and publishes the Docker image.

## Network rules

Both paths use Brave's [adblock-rust](https://github.com/brave/adblock-rust)
through one C function. Cargo compiles snapshots of [EasyList and EasyPrivacy](https://easylist.to/)
into the library. There are no runtime list downloads. This covers network
blocking and exceptions. Cosmetic filters, scriptlets, conditional sections
and redirect substitutions are excluded. The compiled lists are under
[CC BY-SA 3.0](https://creativecommons.org/licenses/by-sa/3.0/). See [NOTICE.md](../NOTICE.md).

Use trusted URLs only. This launcher can reach private networks and has no
tenant isolation. Dynamic content arriving after load may be missing.
