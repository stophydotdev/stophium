#!/usr/bin/env bash
set -euo pipefail
usage='usage: package.sh <unpacked browser> amd64|arm64 <out>: build the stophium-browser .deb and .rpm with nfpm'
[ $# -eq 3 ] || { echo "$usage" >&2; exit 2; }

unpacked=$(realpath "$1")
arch=$2
out=$3
here=$(dirname "$(realpath "$0")")
version=$(cat "$here/VERSION")
test -x "$unpacked/chrome"
chmod -R u=rwX,go=rX "$unpacked"

config=$(mktemp)
trap 'rm -f "$config"' EXIT
sed -e "s|\${VERSION}|$version|g" -e "s|\${ARCH}|$arch|g" -e "s|\${UNPACKED}|$unpacked|g" \
  "$here/nfpm.yaml" > "$config"
mkdir -p "$out"
for packager in deb rpm; do
  nfpm package --config "$config" --packager "$packager" --target "$out"
done
