#!/usr/bin/env bash
# BOLT needs retained text relocations and the full symbol table. Clang's
# -Wa,--crel can make LLD emit CREL even for a mixed native/ThinLTO link.
set -euo pipefail
llvm-readelf -hSdW "$1" >"$2"
grep -Eq ' (\.crel\.text +CREL|\.rela\.text +RELA) ' "$2" || {
    echo "Missing text relocations for BOLT in $1" >&2
    exit 1
}
grep -Eq ' \.symtab +SYMTAB ' "$2" || {
    echo "Missing symbol table for BOLT in $1" >&2
    exit 1
}
if grep -q 'Machine:.*AArch64' "$2" && grep -Eq '\((INIT|FINI)\)' "$2"; then
    echo "AArch64 musl skips legacy BOLT hooks in $1. Link with -Wl,-init=,-fini=" >&2
    exit 1
fi
