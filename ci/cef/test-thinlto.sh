#!/usr/bin/env bash
# Real LLD JSON, including an archive member. No target libc or emulator needed.
set -euo pipefail
export PATH="/usr/lib/llvm23/bin:$PATH" JOBS=2 ENGINE_KEY=smoke
DEADLINE=$(($(date +%s) + 600))
export DEADLINE
export CXX=clang++-23
mkdir -p /build/test /control/diagnostics
cd /build/test
cat >module.cc <<'CPP'
struct Example { virtual int value(); };
int Example::value() { return 7; }
int read_value() { Example e; return e.value(); }
CPP
echo 'int read_value(); int entry() { return read_value(); }' >entry.cc
for i in {0..15}; do
    echo "int helper$i() {return $i;}" >"helper$i.cc"
done
for cpu in x86_64 aarch64 powerpc64le riscv64; do
    export CTARGET="$cpu-alpine-linux-musl"
    case "$cpu" in
        x86_64|aarch64) export UF_PHASE=use ;;
        *) export UF_PHASE=plain ;;
    esac
    "$CXX" --target="$CTARGET" -flto=thin -fPIC -fsplit-lto-unit -fwhole-program-vtables \
        -O2 -c module.cc entry.cc helper*.cc
    llvm-ar rcs modules.a module.o
    echo 'entry.o helper0.o modules.a' >libcef.so.rsp
    link=(/repo/ci/cef/link.sh --target="$CTARGET" -nostdlib -fuse-ld=lld -flto=thin
          "-Wl,--lto-O2" -shared -fthinlto-distributor=/repo/ci/cef/dtlto.py
          "-Wl,--thinlto-jobs=all,-mllvm,-import-instr-limit=30" @./libcef.so.rsp helper{1..15}.o -o ./libcef.so)
    rm -f /control/{backend-state,compiled,diagnostics/dtlto.json} libcef.so
    if STEP=compile "${link[@]}"; then exit 1; fi
    test -f /control/compiled
    rm libcef.so.rsp
    link=(/repo/ci/cef/link.sh --resume)
    for i in {0..3}; do
        rm -f /control/backend-state
        if STEP=backend SHARD=$i WORKERS=4 "${link[@]}" >backend.log 2>&1; then exit 1; fi
        grep -qx complete /control/backend-state || { cat backend.log; exit 1; }
        grep -Eq '"compiled": [1-9]' /control/diagnostics/dtlto.json
        mv /build/backend "$cpu-$i"
    done
    mkdir /build/backend
    for i in {0..2}; do
        mv "$cpu-$i"/* /build/backend/
    done
    # The final link must refuse to fill in missing work on the linker runner.
    if STEP="link" "${link[@]}" >incomplete.log 2>&1; then exit 1; fi
    grep -q 'Unmatched ThinLTO module' incomplete.log
    mv "$cpu-3"/* /build/backend/
    STEP="link" "${link[@]}"
    grep -q '"restored": 18,' /control/diagnostics/dtlto.json
    mv /build/backend "$cpu-joined"
    llvm-readelf -h libcef.so
done
