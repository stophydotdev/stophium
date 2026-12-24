# Stophium

A C++20 launcher for Chrome Headless Shell. It prints the DOM after page load,
including changes made by JavaScript during loading.

## Run locally

On Linux x86-64, install Clang, clang-tidy, clang-format, CMake 3.25+, Ninja,
Python 3, curl, unzip and the Chrome runtime libraries. CI uses LLVM 18.
If Ninja or clang-format is missing, setup can install both locally with uv.

On Ubuntu 24.04 with Chrome runtime libraries installed, prepare the build tools with

```sh
sudo apt-get install clang-18 clang-format-18 clang-tidy-18 libclang-rt-18-dev cmake ninja-build python3 curl unzip
export CXX=clang++-18 CLANG_FORMAT=clang-format-18 CLANG_TIDY=clang-tidy-18
```

If AppArmor restricts user namespaces, use a profile scoped to the shell binary
as shown in [.github/workflows/ci.yml](.github/workflows/ci.yml).

```sh
scripts/setup
scripts/check
build/check/stophium https://example.com
build/check/stophium --full https://example.com
```

Setup verifies the pinned Chrome archive with SHA-256 and enables the local
pre-commit hook. Export `STOPHIUM_CHROME` to an absolute path to use an existing
Chrome Headless Shell instead, and keep it exported for checks and runs. Keep the sandbox enabled.

Default mode skips image downloads. Use `--full` to allow images. Both modes
deny DNS resolution for four advertising and analytics domains and their
subdomains. This small starter list has no cosmetic filtering or EasyList support.

## Scope

Use trusted URLs only. This local launcher can reach private networks and has
no tenant isolation or service-level request budgets. It starts a new process
per run. Pages that fetch content after load may need a later snapshot.

Run `scripts/format` to format C++ files. The full check runs format verification,
a warnings-as-errors build with ASan and UBSan, clang-tidy and a CTest browser
test against a loopback fixture. The test needs no public site.
