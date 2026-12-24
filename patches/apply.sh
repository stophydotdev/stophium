#!/usr/bin/env bash
set -euo pipefail
patches=$(realpath "$(dirname "$0")")
cd "$1"
export GIT_CEILING_DIRECTORIES
GIT_CEILING_DIRECTORIES=$(dirname "$PWD")
while IFS= read -r entry || [[ -n "$entry" ]]; do
  [[ -z "$entry" || "$entry" == \#* ]] && continue
  change="$patches/$entry"
  [[ -f "$change" ]] || { echo "Missing patch: $entry" >&2; exit 1; }
  if ! git apply --reverse --check "$change" 2>/dev/null; then
    git apply "$change"
  fi
done < "$patches/series"
grep -Fq 'stophium_blocks' chrome/browser/chrome_content_browser_client.cc
