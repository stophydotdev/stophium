#!/bin/sh
set -eu

# Google serves the module itself, so Stophium never hosts or ships a copy.
install_widevine() {
  if ! command -v python3 >/dev/null && ! command -v unzip >/dev/null; then
    echo 'Widevine needs python3 or unzip to unpack. Install one and try again.' >&2
    return 1
  fi
  id=oimompecagnajdejgnnjijobebaeigek
  chromium=${tag#v}
  chromium=${chromium%-*}
  os_arch=$arch
  [ "$arch" = arm64 ] || os_arch=x86_64
  reply=$(curl -fsSL -H 'Content-Type: application/json' https://update.googleapis.com/service/update2/json -d '{"request":{
    "protocol":"4.0","acceptformat":"crx3,download,run","@os":"linux","arch":"'"$arch"'",
    "@updater":"chromium","updaterversion":"'"$chromium"'","prodversion":"'"$chromium"'",
    "os":{"platform":"Linux","arch":"'"$os_arch"'"},"apps":[{"appid":"'$id'","version":"0.0.0.0","updatecheck":{}}]}}') || return 1
  version=$(echo "$reply" | sed -n 's/.*"nextversion":"\([0-9.]*\)".*/\1/p')
  digest=$(echo "$reply" | sed -n 's/.*"out":{"sha256":"\([0-9a-f]\{64\}\)"}.*/\1/p')
  url=$(echo "$reply" | tr '"' '\n' | grep "^https://dl\.google\.com/.*/${id}_.*\.crx3\$" | head -n 1)
  if [ -z "$version" ] || [ -z "$digest" ] || [ -z "$url" ]; then
    echo 'Google did not offer Widevine for this system.' >&2
    return 1
  fi
  dir=$home/$name/WidevineCdm
  if ! grep -qsF "\"version\": \"$version\"" "$dir/manifest.json"; then
    echo "Downloading Widevine $version from Google"
    curl -fL --progress-bar -o "$tmp/widevine.zip" "$url" || return 1
    echo "$digest  $tmp/widevine.zip" | sha256sum -c - >/dev/null 2>&1 || { echo 'The Widevine download is damaged. Try again.' >&2; return 1; }
    if command -v python3 >/dev/null; then
      python3 -I -m zipfile -e "$tmp/widevine.zip" "$tmp/widevine" || return 1
    else
      # Status 1 is a warning about the signature Google puts before the archive.
      unzip -q "$tmp/widevine.zip" -d "$tmp/widevine" 2>/dev/null || [ $? = 1 ] || return 1
    fi
    [ -f "$tmp/widevine/_platform_specific/linux_$arch/libwidevinecdm.so" ] || { echo 'Widevine could not be unpacked.' >&2; return 1; }
    rm -rf "$dir" && mv "$tmp/widevine" "$dir" || return 1
  fi
  echo "Installed Widevine $version. Restart Stophium to use it."
  echo "It belongs to Google, whose license requires an agreement to use it: $dir/LICENSE"
}

main() {
  widevine=
  for option; do
    case "$option" in
      --widevine) widevine=1 ;;
      *) echo "Unknown option $option. The only option is --widevine." >&2; exit 2 ;;
    esac
  done
  repo=https://github.com/stophydotdev/stophium
  case "$(uname -sm)" in
    'Linux x86_64') arch=x64 ;;
    'Linux aarch64') arch=arm64 ;;
    *) echo "Stophium runs on Linux x86-64 and ARM64, not $(uname -sm)." >&2; exit 1 ;;
  esac
  tag=$(curl -fsSLI -o /dev/null -w '%{url_effective}' "$repo/releases/latest")
  tag=${tag##*/}
  name=stophium-${tag#v}-linux-$arch
  home=${XDG_DATA_HOME:-$HOME/.local/share}/stophium
  bin=$HOME/.local/bin

  mkdir -p "$home" "$bin"
  [ ! -d "$home/current/WidevineCdm" ] || widevine=1
  tmp=$(mktemp -d "$home/.download.XXXXXX")
  trap 'rm -rf "$tmp"' EXIT
  if [ ! -x "$home/$name/chrome" ]; then
    echo "Downloading $name"
    curl -fL --progress-bar -o "$tmp/$name.tar.xz" "$repo/releases/download/$tag/$name.tar.xz"
    curl -fsSL -o "$tmp/$name.tar.xz.sha256" "$repo/releases/download/$tag/$name.tar.xz.sha256"
    (cd "$tmp" && sha256sum -c "$name.tar.xz.sha256" >/dev/null) || { echo 'The download is damaged. Try again.' >&2; exit 1; }
    tar -xJf "$tmp/$name.tar.xz" -C "$tmp"
    mv "$tmp/$name" "$home/"
  fi
  ln -sfn "$name" "$home/current"
  ln -sfn "$home/current/chrome" "$bin/stophium"

  echo "Installed Stophium ${tag#v}: $bin/stophium"
  missing=$(ldd "$home/current/chrome" | awk '/not found/ { print $1 }' | tr '\n' ' ')
  [ -z "$missing" ] || echo "Missing system libraries: $missing"
  [ -z "$widevine" ] || install_widevine || { echo 'Stophium is installed, but Widevine is not. Run this again with --widevine.' >&2; exit 1; }
  case ":$PATH:" in
    *":$bin:"*) ;;
    *) echo "Add $bin to your PATH to run it as stophium." ;;
  esac
}

main "$@"
