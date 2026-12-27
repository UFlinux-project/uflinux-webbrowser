#!/usr/bin/env bash
# GN's unbundled linker driver. Only defer the main CEF shared library.
set -euo pipefail
out=
prev=
for arg in "$@"; do
    if [[ $prev == -o ]]; then out=$arg; fi
    prev=$arg
done
if [[ ${out##*/} == libcef.so ]]; then
    printf '%s\n' "$@" > /control/diagnostics/link-command
    if [[ $UF_PHASE != generate ]]; then
        grep -qx -- '-flto=thin' /control/diagnostics/link-command
        grep -qx -- '-Wl,--lto-O2' /control/diagnostics/link-command
        grep -q '^-fthinlto-distributor=' /control/diagnostics/link-command
        if grep -qx -- '-Wl,--lto-O0' /control/diagnostics/link-command; then exit 1; fi
    fi
    if [[ $STEP == compile ]]; then
        # All Ninja inputs are ready. Leave this edge dirty for the next job.
        touch /control/compiled
        exit 75
    fi
fi
exec "$CXX" "$@"
