# Stophium

A C++20 launcher that prints the DOM after [ungoogled-chromium](https://github.com/ungoogled-software/ungoogled-chromium) loads a page.

## Run on Linux x86-64

Install Clang, clang-format, clang-tidy, CMake 3.25+, Ninja, Python 3, curl, xz
and Chromium runtime libraries. See [CI](.github/workflows/ci.yml) for Ubuntu
packages and the browser-specific AppArmor profile.

```sh
scripts/setup
scripts/check
build/check/stophium https://example.com
```

Setup verifies the pinned [portable Linux release](https://github.com/ungoogled-software/ungoogled-chromium-portablelinux/releases)
with SHA-256 and enables the format hook. Keep the sandbox enabled.

Images are off by default. Pass `--full` before the URL to load them.
Both modes use a small DNS blocklist for ads and analytics.

Use trusted URLs only. This launcher can reach private networks. Each run starts
a new browser and can miss content loaded asynchronously after page load.
