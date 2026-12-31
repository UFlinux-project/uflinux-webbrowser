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
if [[ $component == cef ]]; then
    # A short-lived renderer can exit while LLVM is writing its own file.
    # Never discard browser profiles, or ignore any other kind of corruption.
    inputs=()
    children=0
    complete=0
    for file in "$@"; do
        if [[ ${file##*/} =~ ^child-[0-9]+\.profraw$ ]]; then
            ((children += 1))
            if [[ -f $file && ! -s $file ]]; then
                echo "Skipping empty child profile $file" >&2
                continue
            fi
            if ! result=$(llvm-profdata show "$file" 2>&1); then
                if [[ $result == *": truncated profile data" ]]; then
                    echo "Skipping truncated child profile $file" >&2
                    continue
                fi
                echo "$result" >&2
                exit 1
            fi
            ((complete += 1))
        fi
        inputs+=("$file")
    done
    if (( ${#inputs[@]} == complete || (children && !complete) )); then
        echo "Missing browser or complete child profiles" >&2
        exit 1
    fi
    echo "Complete child profiles: $complete of $children"
    set -- "${inputs[@]}"
fi
# A parallel merge can hold multiple copies of Chromium's counters in memory.
# Keep zero-count functions in the profile, but only inspect executed names.
llvm-profdata merge --num-threads=1 --failure-mode=any -o "$output" "$@"
llvm-profdata show "$output"
llvm-profdata show --covered --all-functions "$output" |
    awk -v pattern="$filter" '$0 ~ pattern {n++}
        END {print "Matching executed functions:", n+0; exit !n}'
