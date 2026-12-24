#!/usr/bin/env bash
set -euo pipefail
patches=$(realpath "$(dirname "$0")")
cd "$1"
export GIT_CEILING_DIRECTORIES
GIT_CEILING_DIRECTORIES=$(dirname "$PWD")
for change in "$patches"/*.patch; do
  if ! git apply --reverse --check "$change" 2>/dev/null; then
    git apply "$change"
  fi
done
grep -Fq 'stophium_blocks' chrome/browser/chrome_content_browser_client.cc
