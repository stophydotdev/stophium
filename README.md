# Stophium

A C++20 headless browser for Linux x86-64 based on ungoogled-chromium.
Images load by default. The browser filters ad, analytics and tracking requests
before dispatch and prints the DOM after page load.

## Local development

Install Clang, clang-format, clang-tidy, CMake 3.25+, Ninja, stable Rust with
Clippy and rustfmt, Python 3, patch, curl, xz and Chromium runtime libraries.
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

The native launcher enables `--stophium-block`. Chromium loads
`libstophium_filter.so` beside its executable and filters initial HTTP(S)
subresource requests in its URL loader factory. Top-level documents, later
redirect hops and WebSockets are outside this hook.

The native browser hides its automation signs by itself. Any CDP client can launch
`chrome --headless` without extra switches or overrides, and `tests/stealth.py`
checks what a page then sees. Switches for the screen, GPU and user agent still win.
`--version` answers `Stophium`, so clients that disguise stock Chromium leave it alone.
The prebuilt browser for local development has none of these patches.

## Network rules

Both paths use Brave's [adblock-rust](https://github.com/brave/adblock-rust)
through one C function. Cargo compiles snapshots of [EasyList and EasyPrivacy](https://easylist.to/)
from [uAssetsCDN](https://github.com/uBlockOrigin/uAssetsCDN) and compatible rules
from [uAssets filters.txt](https://github.com/uBlockOrigin/uAssets/blob/master/filters/filters.txt)
into the library. There are no runtime list downloads. This covers network
blocking and exceptions. Cosmetic filters, scriptlets, conditional sections
and redirect substitutions are excluded. Review [EasyList licensing](https://easylist.to/pages/licence.html)
and the [uAssets license](https://github.com/uBlockOrigin/uAssets/blob/master/LICENSE)
before distributing compiled lists.

Use trusted URLs only. This launcher can reach private networks and has no
tenant isolation. Dynamic content arriving after load may be missing.

## License

Stophium's own code is available under the [MIT License](LICENSE). Chromium,
adblock-rust and the filter lists keep their own licenses. The built filter
library embeds the filter lists, so review their terms before distributing it.
