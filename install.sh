#!/bin/sh
set -eu

main() {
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
  if [ ! -x "$home/$name/chrome" ]; then
    tmp=$(mktemp -d "$home/.download.XXXXXX")
    trap 'rm -rf "$tmp"' EXIT
    echo "Downloading $name"
    curl -fL --progress-bar -o "$tmp/$name.tar.xz" "$repo/releases/download/$tag/$name.tar.xz"
    curl -fsSL -o "$tmp/$name.tar.xz.sha256" "$repo/releases/download/$tag/$name.tar.xz.sha256"
    (cd "$tmp" && sha256sum -c "$name.tar.xz.sha256" >/dev/null) || { echo 'The download is damaged. Try again.' >&2; exit 1; }
    tar -xJf "$tmp/$name.tar.xz" -C "$tmp"
    mv "$tmp/$name" "$home/"
  fi
  ln -sfn "$name" "$home/current"
  # Releases before encrypted profiles have no launcher.
  start=stophium-launch
  [ -x "$home/current/$start" ] || start=chrome
  ln -sfn "$home/current/$start" "$bin/stophium"

  echo "Installed Stophium ${tag#v}: $bin/stophium"
  missing=$(ldd "$home/current/chrome" "$home/current/$start" | awk '/not found/ { print $1 }' | sort -u | tr '\n' ' ')
  [ -z "$missing" ] || echo "Missing system libraries: $missing"
  case ":$PATH:" in
    *":$bin:"*) ;;
    *) echo "Add $bin to your PATH to run it as stophium." ;;
  esac
}

main
