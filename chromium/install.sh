#!/bin/sh
set -eu
usage='usage: curl -fsSL https://raw.githubusercontent.com/stophydotdev/stophium/main/chromium/install.sh | sh
Installs stophium-chrome, the stophium browser, with apt, dnf, yum or zypper, or from the tarball.
STOPHIUM_CHROMIUM_VERSION picks a version, and STOPHIUM_DOWNLOAD_URL a mirror holding chromium-<version>/<asset>.'
case "${1:-}" in -h | --help) echo "$usage"; exit 0 ;; esac

fail() {
  echo "stophium: $*" >&2
  exit 1
}

repo=https://github.com/stophydotdev/stophium
os=$(uname -s)
[ "$os" = Linux ] || fail "the stophium browser is built for Linux only, not $os. Point STOPHIUM_CHROME at a Chromium instead."
case $(uname -m) in
  x86_64 | amd64) platform=linux-x64 deb=amd64 rpm=x86_64 ;;
  aarch64 | arm64) platform=linux-arm64 deb=arm64 rpm=aarch64 ;;
  *) fail "no stophium browser is built for $(uname -m). Builds exist for x86_64 and aarch64." ;;
esac
command -v curl > /dev/null || fail "curl is needed to download the browser"
if command -v sha256sum > /dev/null; then
  sha256() { sha256sum "$1" | cut -d ' ' -f 1; }
elif command -v shasum > /dev/null; then
  sha256() { shasum -a 256 "$1" | cut -d ' ' -f 1; }
else
  fail "sha256sum or shasum is needed to verify the download"
fi

sudo=
if [ "$(id -u)" != 0 ]; then
  command -v sudo > /dev/null || fail "run as root, or install sudo"
  sudo=sudo
fi

version=${STOPHIUM_CHROMIUM_VERSION:-$(curl -fsSL https://raw.githubusercontent.com/stophydotdev/stophium/main/chromium/VERSION)}
base=${STOPHIUM_DOWNLOAD_URL:-$repo/releases/download}/chromium-$version

if command -v apt-get > /dev/null; then
  asset=stophium-browser_${version}_$deb.deb
elif command -v dnf > /dev/null || command -v yum > /dev/null || command -v zypper > /dev/null; then
  asset=stophium-browser-$version-1.$rpm.rpm
elif ldd --version 2>&1 | grep -qi musl; then
  fail "the stophium browser needs glibc, and this system uses musl"
else
  asset=stophium-chromium-$version-$platform.tar.gz
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
chmod 755 "$work"
curl -fsSL -o "$work/SHA256SUMS" "$base/SHA256SUMS" || fail "no release at $base"
expected=$(awk -v file="$asset" '$2 == file || $2 == "*" file { print $1 }' "$work/SHA256SUMS")
[ -n "$expected" ] || fail "$base/SHA256SUMS lists no $asset"
echo "stophium: downloading $base/$asset" >&2
curl -fSL --progress-bar -o "$work/$asset" "$base/$asset"
actual=$(sha256 "$work/$asset")
[ "$actual" = "$expected" ] || fail "$asset has sha256 $actual, but SHA256SUMS lists $expected"
chmod 644 "$work/$asset"

case $asset in
  *.deb)
    $sudo apt-get update -qq
    $sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y "$work/$asset"
    ;;
  *.rpm)
    if command -v dnf > /dev/null; then
      $sudo dnf install -y "$work/$asset"
    elif command -v yum > /dev/null; then
      $sudo yum install -y "$work/$asset"
    else
      $sudo zypper --non-interactive install --allow-unsigned-rpm "$work/$asset"
    fi
    ;;
  *)
    echo "stophium: no apt, dnf, yum or zypper, so install Chromium's shared libraries yourself" >&2
    $sudo mkdir -p "/opt/stophium/$version"
    $sudo tar -xzf "$work/$asset" -C "/opt/stophium/$version"
    $sudo ln -sf "/opt/stophium/$version/chrome" /usr/local/bin/stophium-chrome
    ;;
esac
echo "stophium: installed $(command -v stophium-chrome) $version" >&2
