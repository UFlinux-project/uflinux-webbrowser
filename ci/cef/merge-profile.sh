#!/usr/bin/env bash
# Merge just one component's raw LLVM profiles from a single training job.
set -euo pipefail
component=$1
output=$2
shift 2
case "$component" in
    cef) filter='CefBrowser|CefContext|CefRequest' ;;
    rust) filter='browser_ui|browser_core' ;;
    *) exit 2 ;;
esac
(( $# > 0 )) || { echo "No raw profiles for $component" >&2; exit 1; }
# A parallel merge can hold multiple copies of Chromium's counters in memory.
# Keep zero-count functions in the profile, but only inspect executed names.
llvm-profdata merge --num-threads=1 --failure-mode=any -o "$output" "$@"
llvm-profdata show "$output"
llvm-profdata show --covered --all-functions "$output" |
    awk -v pattern="$filter" '$0 ~ pattern {n++}
        END {print "Matching executed functions:", n+0; exit !n}'
