#!/usr/bin/env bash
# GN's unbundled linker driver. Only defer the main CEF shared library.
set -euo pipefail
# Reuse the terminal driver invocation without asking Ninja to rebuild inputs
# on a new runner. Only libcef.so is packaged, the Ninja TOC has no consumers.
if [[ ${1:-} == --resume ]]; then
    [[ $STEP == backend || $STEP == link ]]
    mapfile -d '' -t args <uf-link.args
    set -- "${args[@]}"
    test -s uf-link.rsp
    cp uf-link.rsp libcef.so.rsp
    export LC_ALL=C
fi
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
        if [[ $UF_PHASE == use ]]; then
            grep -qx -- '-Wl,--emit-relocs' /control/diagnostics/link-command
            grep -qx -- '-Wl,--no-relax' /control/diagnostics/link-command
        fi
    fi
    if [[ $STEP == compile ]]; then
        # Samurai owns the response file and may remove it after we exit.
        # Save both files in the object checkpoint, with argument boundaries intact.
        grep -Eq '^@(\./)?libcef\.so\.rsp$' /control/diagnostics/link-command
        test -s libcef.so.rsp
        cp libcef.so.rsp uf-link.rsp
        printf '%s\0' "$@" >uf-link.args
        touch /control/compiled
        exit 75
    fi
fi
exec "$CXX" "$@"
