#!/usr/bin/env bash
set -euo pipefail
usage='usage: build.sh fetch <work> | apply <work> [patch ...] | build <work> dev|release | check <work> [patch ...] | pack <work> dev|release [--dry-run]'
[ $# -ge 2 ] || { echo "$usage" >&2; exit 2; }
here=$(cd "$(dirname "$0")" && pwd)
step=$1
work=$(mkdir -p "$2" && cd "$2" && pwd)
shift 2
version=$(cat "$here/VERSION")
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
  git -C "$work/src" checkout -q -f HEAD || return 1
  [ -e "$work/src/v8/.git" ] || { echo "$work/src/v8 is not its own git checkout" >&2; return 1; }
  git -C "$work/src/v8" checkout -q -f HEAD || return 1
  rm -rf "$work/src/stophium"
  if [ -d "$here/src" ] && [ -n "$(ls -A "$here/src")" ]; then cp -r "$here/src" "$work/src/stophium"; fi
  local patch
  while read -r patch; do
    [ -z "$patch" ] || apply_patch "$patch" || return 1
  done < "$here/patches/series"
  for patch in "$@"; do apply_patch "$patch" || return 1; done
}

build() {
  local kind=$1 args
  args=$(cat "$here/args.gn")
  [ "$kind" = release ] || args=$(printf '%s\n' "$args" | sed 's/^is_official_build = true$/is_official_build = false/')
  mkdir -p "$work/src/out/$kind"
  printf '%s\n' "$args" > "$work/src/out/$kind/args.gn"
  (cd "$work/src" && gn gen "out/$kind" && autoninja -C "out/$kind" -k 0 chrome stophium_unittests) || return 1
  build_block "$work/src/out/$kind"
}

build_block() {
  local toolchain="$work/src/third_party/rust-toolchain/bin" library
  PATH="$toolchain:$PATH" RUSTC="$toolchain/rustc" cargo build --quiet --release --locked \
    --manifest-path "$here/../Cargo.toml" --package stophium-block --target-dir "$work/cargo" || return 1
  library=$(ls "$work/cargo/release/"libstophium_block.{so,dylib} 2>/dev/null | head -n 1)
  cp "$library" "$1/"
}

case $step in
  fetch)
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
    (cd "$work" && gclient sync --no-history --nohooks --jobs 32)
    sudo "$work/src/build/install-build-deps.sh" --no-prompt --no-arm --no-chromeos-fonts
    (cd "$work" && gclient runhooks --jobs 32)
    ;;
  apply) apply_series "$@" ;;
  build)
    build "${1:?dev or release}"
    "$work/src/out/$1/chrome" --version
    ;;
  check)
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
    case $(uname -m) in
      x86_64) platform=linux-x64 ;;
      aarch64) platform=linux-arm64 ;;
      *) echo "no release platform for $(uname -m)" >&2; exit 2 ;;
    esac
    files=(chrome chrome_crashpad_handler icudtl.dat v8_context_snapshot.bin ./*.pak libEGL.so libGLESv2.so
      libvk_swiftshader.so libvulkan.so.1 vk_swiftshader_icd.json locales libstophium_block.so)
    for file in "${files[@]}"; do [ -e "$file" ] || { echo "$PWD/$file is missing: run build first" >&2; exit 1; }; done
    archive="$work/stophium-chromium-$version-$platform.tar.gz"
    if [ "${2:-}" = --dry-run ]; then
      echo "would pack $archive:"
      find "${files[@]}" | sed 's|^\./||' | sort
    else
      tar -czf "$archive" --transform 's|^\./||' "${files[@]}"
      tar -tzf "$archive" | sort
      echo "packed $archive"
    fi
    ;;
  *) echo "$usage" >&2; exit 2 ;;
esac
