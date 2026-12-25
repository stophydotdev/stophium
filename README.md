# Stophium

A C++20 headless browser for Linux x86-64 and ARM64 based on ungoogled-chromium.
Images load by default. The browser filters ad, analytics and tracking requests
before dispatch and prints the DOM after page load. Bot and fraud checks are let
through, because blocking them gives a browser away.

## Local development

Install Clang, clang-format, clang-tidy, CMake 3.25+, Ninja, stable Rust from
[rustup](https://rustup.rs) with Clippy and rustfmt, Python 3, patch, curl, xz
and Chromium runtime libraries.
See [CI](.github/workflows/ci.yml) for the Ubuntu sandbox profile.

```sh
scripts/setup
scripts/check
build/check/stophium https://example.com
```

Setup verifies the pinned browser, JSON header and filter downloads, then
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
software path, SwiftShader, unsafe for untrusted pages. For Widevine, put Chrome's
`WidevineCdm` folder beside `chrome`. Google's license does not let you ship it.

Clicks and key presses last 40 to 60 ms, like a person's, so typing 20 letters
takes about a second longer. Playwright's `fill` skips the keys.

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

Connect a CDP client to `http://127.0.0.1:9222`. Anyone who can reach that port
controls the browser, so keep it on localhost. The seccomp option lets Chromium
start its own sandbox, which Docker's default profile blocks.

## Reading pages fast

`python/stophium.py` reads text without drawing the page when the HTML already
has it, and loads the page normally when it does not. It needs Python 3.11+ and
Playwright. Put it on `PYTHONPATH`; packages have it beside `chrome`.

```python
from stophium import Reader

reader = await Reader.open(context)  # a Playwright browser context
paragraphs = await reader.read("https://example.com/article", "article p")
```

A page that keeps only part of its text in the HTML gives only that part.
One reader uses two tabs. Open several in the same context to read in parallel.
A server sees a page request with no images or scripts after it, so use normal
navigation where that matters. `tests/reader.py` checks it and needs Playwright.

## Network rules

Both paths use Brave's [adblock-rust](https://github.com/brave/adblock-rust)
through one C function. Cargo compiles snapshots of [EasyList and EasyPrivacy](https://easylist.to/)
into the library. There are no runtime list downloads. This covers network
blocking and exceptions. Cosmetic filters, scriptlets, conditional sections
and redirect substitutions are excluded. The compiled lists are under
[CC BY-SA 3.0](https://creativecommons.org/licenses/by-sa/3.0/). See [NOTICE.md](NOTICE.md).

Use trusted URLs only. This launcher can reach private networks and has no
tenant isolation. Dynamic content arriving after load may be missing.

## License

[MIT](LICENSE). Chromium, adblock-rust and the filter lists keep their own licenses.
