#!/usr/bin/env bash
set -euo pipefail
usage='usage: package.sh <unpacked browser> <version> amd64|arm64 <out>: build the stophium-browser .deb and .rpm with nfpm'
[ $# -eq 4 ] || { echo "$usage" >&2; exit 2; }

unpacked=$(realpath "$1")
version=$2
arch=$3
out=$4
here=$(dirname "$(realpath "$0")")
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
