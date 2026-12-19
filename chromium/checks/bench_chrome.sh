#!/bin/sh
for arg in "$@"; do
    case "$arg" in
    --user-data-dir=*) echo "$(date +%s) ${arg#--user-data-dir=}" >> "${TMPDIR:-/tmp}/bench-chrome-profiles" ;;
    esac
done
exec "${BENCH_REAL_CHROME:-/usr/lib/chromium/chromium}" "$@"
