#!/usr/bin/env bash
set -euo pipefail

[[ "$RUNNER_ENVIRONMENT" == github-hosted && "$RUNNER_OS" == Linux && "$RUNNER_ARCH" == X64 ]]
export STOPHIUM_PLATFORM=linux-arm64 STOPHIUM_HOSTED_ARM64=1 DEPOT_TOOLS_UPDATE=0
disk="$RUNNER_TEMP/volume"
work="$disk/work"
export PATH="$work/depot_tools:$PATH"

case "$1" in
  disk)
    df -h / /mnt
    nproc
    free -h
    sudo apt-get update -qq
    sudo apt-get install -y -qq btrfs-progs binutils-aarch64-linux-gnu
    mkdir "$disk"
    available=$(df --output=avail -BG "$RUNNER_TEMP" | tail -1 | tr -dc 0-9)
    fallocate -l "$((available - 7))G" "$RUNNER_TEMP/disk.img"
    mkfs.btrfs -q "$RUNNER_TEMP/disk.img"
    sudo mount -o loop,compress-force=zstd:1,noatime "$RUNNER_TEMP/disk.img" "$disk"
    sudo chown "$USER" "$disk"
    df -h "$disk"
    ;;
  start)
    chromium/build.sh fetch "$work"
    chromium/build.sh apply "$work"
    chromium/build.sh configure "$work" release
    ;;
  resume)
    mkdir "$work"
    tar --zstd -xf "$disk/checkpoint.tar.zst" -C "$work"
    rm "$disk/checkpoint.tar.zst"
    sudo "$work/src/build/install-build-deps.sh" --no-prompt --no-arm --no-chromeos-fonts
    ;;
  compile)
    df -h "$disk"
    cd "$work/src"
    remaining=$((300 * 60 - $(date +%s) + STARTED))
    ((remaining > 0))
    status=0
    timeout --signal=INT --kill-after=90s "$remaining" autoninja -C out/release -j4 chrome stophium_unittests || status=$?
    cd "$GITHUB_WORKSPACE"
    if [[ $status == 124 ]]; then
      if [[ "$2" == 4 ]]; then echo "Reached the last build stage" >&2; exit 1; fi
      tar --format=posix --exclude=.git -C "$work" -cf - src depot_tools .gclient |
        zstd -T2 -1 -o "$disk/checkpoint.tar.zst"
      echo 'complete=false' >> "$GITHUB_OUTPUT"
    elif [[ $status == 0 ]]; then
      chromium/build.sh pack "$work" release
      version=$(cat chromium/VERSION)
      tar -cf "$disk/candidate.tar" -C "$work" "stophium-chromium-$version-linux-arm64.tar.gz" \
        -C src/out/release stophium_unittests
      sha256sum "$disk/candidate.tar"
      echo "sha256=$(sha256sum "$disk/candidate.tar" | cut -d' ' -f1)" >> "$GITHUB_OUTPUT"
      echo 'complete=true' >> "$GITHUB_OUTPUT"
    else
      exit "$status"
    fi
    df -h "$disk"
    ;;
  *) exit 2 ;;
esac
