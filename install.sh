#!/bin/sh
set -eu

ask_widevine() {
  cat <<'EOF'

Install Widevine to play protected content?

Widevine is closed-source DRM software from Google. Some sites need it to play
protected video and audio. If you continue, Stophium will download it from Google
and install it now. Sites that use Widevine can see which protected formats your
device supports, which could help them fingerprint and track you.

By installing Widevine, you agree to Google's terms of use. Stophium cannot
inspect or verify the contents of Widevine, and is not responsible for any loss
or damage from your use of it.

EOF
  # Standard input is this script under "curl | sh", so ask the terminal.
  (: </dev/tty) 2>/dev/null || return 0
  printf 'Continue? [y/N] ' >/dev/tty
  read -r answer </dev/tty || answer=
  case "$answer" in
    [Yy]*) ;;
    *) echo 'Widevine was not installed.'; return 1 ;;
  esac
}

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
  echo "Google's license: $dir/LICENSE"
}

# A rename replaces the link in one step, so stophium always starts some version.
link() {
  [ "$(readlink "$2")" != "$1" ] || return 0
  ln -s "$1" "$tmp/link"
  mv -fT "$tmp/link" "$2"
}

# Keeps the version before this one, and any that a process of this user still runs.
remove_old_versions() {
  running=$(for exe in /proc/[0-9]*/exe; do readlink "$exe" || :; done 2>/dev/null)
  root=$(cd "$home" && pwd -P)
  for old in "$root"/stophium-*-linux-"$arch"; do
    case "${old##*/}" in "$name" | "$previous") continue ;; esac
    case "$running" in *"$old/"*) continue ;; esac
    rm -rf "$old"
    echo "Removed ${old##*/}"
  done
}

main() {
  widevine=
  tag=
  while [ $# -gt 0 ]; do
    case "$1" in
      --widevine) widevine=ask ;;
      --version)
        [ -n "${2:-}" ] || { echo '--version needs a version, such as 159.0.8154.112-1.' >&2; exit 2; }
        tag=v${2#v}
        shift
        ;;
      *) echo "Unknown option $1. The options are --version and --widevine." >&2; exit 2 ;;
    esac
    shift
  done
  repo=https://github.com/stophydotdev/stophium
  case "$(uname -sm)" in
    'Linux x86_64') arch=x64 ;;
    'Linux aarch64') arch=arm64 ;;
    *) echo "Stophium runs on Linux x86-64 and ARM64, not $(uname -sm)." >&2; exit 1 ;;
  esac
  if [ -z "$tag" ]; then
    tag=$(curl -fsSLI -o /dev/null -w '%{url_effective}' "$repo/releases/latest") || { echo 'Could not find the newest release.' >&2; exit 1; }
    tag=${tag##*/}
  fi
  case "$tag" in
    *[!0-9.v-]* | '') echo "\"$tag\" is not a Stophium version." >&2; exit 1 ;;
  esac
  name=stophium-${tag#v}-linux-$arch
  home=${XDG_DATA_HOME:-$HOME/.local/share}/stophium
  bin=$HOME/.local/bin

  mkdir -p "$home" "$bin"
  previous=$(readlink "$home/current" || :)
  if [ -d "$home/current/WidevineCdm" ]; then
    widevine=update
  elif [ -z "$widevine" ] && [ ! -e "$home/current" ] && [ -t 1 ] && (: </dev/tty) 2>/dev/null; then
    widevine=ask
  fi
  tmp=$(mktemp -d "$home/.download.XXXXXX")
  trap 'rm -rf "$tmp"' EXIT
  trap 'exit 1' HUP INT TERM
  state='Already current: '
  [ "$previous" = "$name" ] || state='Installed '
  if [ ! -x "$home/$name/chrome" ]; then
    state='Installed '
    echo "Downloading $name"
    curl -fL --progress-bar -o "$tmp/$name.tar.xz" "$repo/releases/download/$tag/$name.tar.xz"
    curl -fsSL -o "$tmp/$name.tar.xz.sha256" "$repo/releases/download/$tag/$name.tar.xz.sha256"
    (cd "$tmp" && sha256sum -c "$name.tar.xz.sha256" >/dev/null) || { echo 'The download is damaged. Try again.' >&2; exit 1; }
    tar -xJf "$tmp/$name.tar.xz" -C "$tmp"
    [ "$widevine" != update ] || cp -r "$home/current/WidevineCdm" "$tmp/$name/"
    rm -rf "${home:?}/$name"
    mv -T "$tmp/$name" "$home/$name"
  fi
  link "$name" "$home/current"
  link "$home/current/chrome" "$bin/stophium"

  echo "${state}Stophium ${tag#v}: $bin/stophium"
  [ "$previous" = "$name" ] || remove_old_versions
  missing=$(ldd "$home/current/chrome" | awk '/not found/ { print $1 }' | tr '\n' ' ')
  [ -z "$missing" ] || echo "Missing system libraries: $missing"
  [ "$widevine" != ask ] || ask_widevine || widevine=
  [ -z "$widevine" ] || install_widevine || { echo 'Stophium is installed, but installing or updating Widevine failed. Run this again with --widevine.' >&2; exit 1; }
  case ":$PATH:" in
    *":$bin:"*) ;;
    *) echo "Add $bin to your PATH to run it as stophium." ;;
  esac
}

main "$@"
