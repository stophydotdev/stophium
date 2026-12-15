#!/usr/bin/env bash
set -euo pipefail
usage='usage: build.sh release <cache> | fetch <work> | apply <work> [patch ...] | configure <work> dev|release | build <work> dev|release | check <work> [patch ...] | pack <work> dev|release [--dry-run]'
[ $# -ge 2 ] || { echo "$usage" >&2; exit 2; }
here=$(cd "$(dirname "$0")" && pwd)
step=$1
work=$(mkdir -p "$2" && cd "$2" && pwd)
shift 2
version=$(cat "$here/VERSION")
case "$(uname -sm)" in
  'Linux x86_64') host=linux-x64 ;;
  'Linux aarch64') host=linux-arm64 ;;
  *) host=other ;;
esac
platform=${STOPHIUM_PLATFORM:-$host}
strip="strip"
if [ "$host" != "$platform" ]; then
  if [ "$host:$platform" != linux-x64:linux-arm64 ]; then
    echo "unsupported build: $host to $platform" >&2
    exit 2
  fi
  strip=aarch64-linux-gnu-strip
fi

export PATH="$work/depot_tools:$PATH" DEPOT_TOOLS_UPDATE=0

apply_patch() {
  if git -C "$work/src" apply --summary "$here/patches/$1" | grep -q '^ create mode'; then
    echo "$1 adds a file: new files belong in src/, where apply can remove them" >&2
    return 1
  fi
  git -C "$work/src" apply --whitespace=nowarn "$here/patches/$1" || { echo "patch failed: $1" >&2; return 1; }
  echo "applied $1"
}

apply_series() {
  rm -f "$work/.applied" || return 1
  git -C "$work/src" checkout -q -f HEAD || return 1
  [ -e "$work/src/v8/.git" ] || { echo "$work/src/v8 is not its own git checkout" >&2; return 1; }
  git -C "$work/src/v8" checkout -q -f HEAD || return 1
  sync_sources || return 1
  local patch
  while read -r patch; do
    [ -z "$patch" ] || apply_patch "$patch" || return 1
  done < "$here/patches/series"
  for patch in "$@"; do apply_patch "$patch" || return 1; done
}

sync_sources() {
  rsync -r --checksum --delete "$here/src/" "$work/src/stophium/"
}

install_dependencies() {
  sudo "$work/src/build/install-build-deps.sh" --no-prompt --no-arm --no-chromeos-fonts
  if [ "$host" != "$platform" ]; then
    (cd "$here/.." && rustup target add aarch64-unknown-linux-gnu)
  fi
}

configure() {
  local kind=$1 args
  args=$(cat "$here/args.gn")
  if [ "$platform" = linux-arm64 ]; then
    args+=$'\ntarget_cpu = "arm64"'
  fi
  if [ "${STOPHIUM_HOSTED_ARM64:-}" = 1 ] && [ "$platform" = linux-arm64 ]; then
    args+=$'\nuse_thin_lto = false\nuse_siso = false'
  fi
  if [ "$kind" != release ]; then
    args=${args/is_official_build = true/is_official_build = false}
  elif [ "$platform" = linux-x64 ]; then
    (cd "$work/src" && python3 tools/update_pgo_profiles.py --target=linux update \
      --gs-url-base=chromium-optimization-profiles/pgo_profiles &&
      mkdir -p v8/tools/builtins-pgo/profiles &&
      python3 v8/tools/builtins-pgo/download_profiles.py download --quiet --depot-tools "$work/depot_tools") || return 1
    args=${args/chrome_pgo_phase = 0/chrome_pgo_phase = 2}
  fi
  mkdir -p "$work/src/out/$kind"
  if ! cmp -s <(printf '%s\n' "$args") "$work/src/out/$kind/args.gn"; then
    printf '%s\n' "$args" > "$work/src/out/$kind/args.gn"
  fi
  build_block "$work/src/out/$kind" || return 1
  (cd "$work/src" && gn gen "out/$kind")
}

build() {
  configure "$1" || return 1
  (cd "$work/src" && autoninja -C "out/$1" chrome stophium_unittests)
}

build_block() {
  local toolchain="$work/src/third_party/rust-toolchain/bin" library=libstophium_block.so
  if [ "$(uname -s)" = Darwin ]; then library=libstophium_block.dylib; fi
  local output="$work/cargo/release"
  local flags=(--quiet --release --locked --manifest-path "$here/../Cargo.toml" --package stophium-block --target-dir "$work/cargo")
  if [ "$host" != "$platform" ]; then
    local llvm="$work/src/third_party/llvm-build/Release+Asserts/bin"
    local sysroot="$work/src/build/linux/debian_bullseye_arm64-sysroot"
    output="$work/cargo/aarch64-unknown-linux-gnu/release"
    (cd "$here/.." && PATH="$llvm:$PATH" cargo rustc "${flags[@]}" --lib --target aarch64-unknown-linux-gnu -- \
      -C linker="$llvm/clang" -C link-arg=--target=aarch64-linux-gnu \
      -C link-arg=--sysroot="$sysroot" -C link-arg=-fuse-ld=lld) || return 1
  else
    PATH="$toolchain:$PATH" RUSTC="$toolchain/rustc" cargo build "${flags[@]}" || return 1
  fi
  cmp -s "$output/$library" "$1/$library" || cp "$output/$library" "$1/"
}

case $step in
  release)
    if [ "$platform" = linux-arm64 ]; then work="$work/$platform"; fi
    work="$work/$version"
    mkdir -p "$work"
    exec 9> "$work/.lock"
    flock 9
    if [ ! -f "$work/.fetched" ] || [ ! -e "$work/src/v8/.git" ]; then
      "$here/build.sh" fetch "$work"
      touch "$work/.fetched"
    elif [ -n "${CODEBUILD_BUILD_ID:-}" ]; then
      install_dependencies
    fi
    command -v "$strip" >/dev/null || { echo "missing $strip for $platform" >&2; exit 1; }
    patches=$(cd "$here" && sha256sum patches/series patches/*.patch | sha256sum)
    if [ "$(cat "$work/.applied" 2>/dev/null || true)" != "$patches" ]; then
      apply_series
      echo "$patches" > "$work/.applied"
    else
      sync_sources
    fi
    "$here/build.sh" build "$work" release
    if [ "$host" = "$platform" ]; then
      "$work/src/out/release/stophium_unittests" --gtest_brief=1
    else
      echo "Cross-build only. Run stophium_unittests and verify the browser on $platform before release."
    fi
    "$here/build.sh" pack "$work" release
    ;;
  fetch)
    rm -f "$work/.applied" "$work/.fetched"
    [ -d "$work/depot_tools" ] || git clone -q --depth 1 https://chromium.googlesource.com/chromium/tools/depot_tools.git "$work/depot_tools"
    "$work/depot_tools/ensure_bootstrap"
    cat > "$work/.gclient" <<EOF
solutions = [{
  "name": "src",
  "url": "https://chromium.googlesource.com/chromium/src.git@refs/tags/$version",
  "managed": False,
  "custom_deps": {},
  "custom_vars": {"checkout_pgo_profiles": False},
}]
EOF
    if [ "$host" != "$platform" ]; then
      echo 'target_cpu = ["arm64"]' >> "$work/.gclient"
    fi
    jobs=32
    if [ "${STOPHIUM_HOSTED_ARM64:-}" = 1 ]; then
      echo 'solutions[0]["custom_vars"]["checkout_configuration"] = "small"' >> "$work/.gclient"
      jobs=6
    fi
    (cd "$work" && gclient sync --no-history --nohooks --jobs "$jobs")
    install_dependencies
    (cd "$work" && gclient runhooks --jobs "$jobs")
    ;;
  apply) apply_series "$@" ;;
  configure) configure "${1:?dev or release}" ;;
  build)
    build "${1:?dev or release}"
    if [ "$host" = "$platform" ]; then "$work/src/out/$1/chrome" --version; fi
    ;;
  check)
    if [ "$host" != "$platform" ]; then
      echo "check needs a native build. Use build and run the tests on $platform." >&2
      exit 2
    fi
    # Only this shell holds the lock: every step below runs with fd 9 closed, so a process a step leaves behind can't keep it.
    exec 9> "$work/.lock"
    flock 9
    log=$(mktemp)
    if apply_series "$@" > "$log" 2>&1 9>&- && build dev >> "$log" 2>&1 9>&- && "$work/src/out/dev/stophium_unittests" --gtest_brief=1 >> "$log" 2>&1 9>&-; then
      tail -n 3 "$log"
      echo "CHECK PASS: out/dev/chrome has the series$([ $# -eq 0 ] || echo " plus $*")"
      if [ -n "${CHECK_THEN:-}" ]; then (cd "$work/src" && bash -lc "$CHECK_THEN") 9>&-; fi
    else
      grep -E '^(applied|patch failed|.* adds a file)' "$log" || true
      grep -E -A 8 '^FAILED|error:|\[  FAILED  \]' "$log" | head -n 200 || true
      tail -n 5 "$log"
      echo "CHECK FAIL (full log on the box: $log)"
      exit 1
    fi
    ;;
  pack)
    # stophium install unpacks this archive as is: the browser at its root, libstophium_block beside it for --block.
    cd "$work/src/out/${1:?dev or release}"
    case "$platform" in
      linux-x64) machine='Advanced Micro Devices X86-64' ;;
      linux-arm64) machine=AArch64 ;;
      *) echo "no release platform for $(uname -sm)" >&2; exit 2 ;;
    esac
    export LC_ALL=C
    binaries=(chrome chrome_crashpad_handler libEGL.so libGLESv2.so libvk_swiftshader.so libvulkan.so.1 libstophium_block.so)
    files=("${binaries[@]}" icudtl.dat v8_context_snapshot.bin ./*.pak vk_swiftshader_icd.json locales)
    for file in "${files[@]}"; do [ -e "$file" ] || { echo "$PWD/$file is missing: run build first" >&2; exit 1; }; done
    for binary in "${binaries[@]}"; do
      if ! readelf -h "$binary" | grep -Eq "Machine:[[:space:]]+$machine$"; then
        echo "$binary is not a $platform binary" >&2
        exit 1
      fi
    done
    archive="$work/stophium-chromium-$version-$platform.tar.gz"
    if [ "${2:-}" = --dry-run ]; then
      echo "would pack $archive:"
      find "${files[@]}" | sed 's|^\./||' | sort
    else
      stage=$(mktemp -d "$archive.XXXXXXXX")
      temporary="$stage/browser.tar.gz"
      trap 'rm -f "$temporary" "$stage/chrome"; rmdir "$stage"' EXIT
      "$strip" --strip-unneeded -o "$stage/chrome" chrome
      tar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner \
        -czf "$temporary" --transform 's|^\./||' -C "$stage" chrome -C "$PWD" "${files[@]:1}" -C "$here/.." LICENSE
      tar -tzf "$temporary" | sort
      mv "$temporary" "$archive"
      echo "packed $archive"
    fi
    ;;
  *) echo "$usage" >&2; exit 2 ;;
esac
