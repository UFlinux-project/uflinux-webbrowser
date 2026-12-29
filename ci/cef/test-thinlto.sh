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
// Exercise the shared-library TLS model used by Blink and V8.
thread_local int counter __attribute__((tls_model("local-dynamic"))) = 7;
struct Example { virtual int value(); };
int Example::value() { return counter++; }
int read_value() { Example e; return e.value(); }
#ifdef __powerpc64__
// Exercise the four-float vector type in the VSX raster pipeline.
using Pixel = float __attribute__((ext_vector_type(4)));
extern "C" Pixel scale_pixel(Pixel color, Pixel scale) { return color * scale; }
#endif
CPP
echo 'int read_value(); int entry() { return read_value(); }' >entry.cc
# Mix native and bitcode inputs like the real link. With -nostdlib, POWER
# would otherwise lack the early .TOC. reference normally supplied by crti.o.
echo 'extern thread_local int counter; int current() { return counter; }' >native.cc
for i in {0..15}; do
    echo "int helper$i() {return $i;}" >"helper$i.cc"
done
for cpu in x86_64 aarch64 powerpc64le riscv64; do
    export CTARGET="$cpu-alpine-linux-musl"
    bolt_flags=()
    cpu_flags=()
    case "$cpu" in
        x86_64|aarch64)
            export UF_PHASE=use
            bolt_flags=("-Wl,--emit-relocs" "-Wl,--no-relax")
            ;;
        powerpc64le)
            export UF_PHASE=plain
            cpu_flags=(-mcpu=power8 -mtune=power8 -faltivec-src-compat=mixed)
            ;;
        *) export UF_PHASE=plain ;;
    esac
    "$CXX" --target="$CTARGET" -flto=thin -fPIC -fsplit-lto-unit -fwhole-program-vtables \
        "${cpu_flags[@]}" -O2 -c module.cc entry.cc helper*.cc
    "$CXX" --target="$CTARGET" -fPIC -O2 -c native.cc
    llvm-ar rcs modules.a module.o
    echo 'native.o entry.o helper0.o modules.a' >libcef.so.rsp
    link=(/repo/ci/cef/link.sh --target="$CTARGET" -nostdlib -fuse-ld=lld -flto=thin
          "-Wl,--lto-O2" "${bolt_flags[@]}" -shared -fthinlto-distributor=/repo/ci/cef/dtlto.py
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
    if [[ $cpu == powerpc64le ]]; then
        grep -q '"-mcpu=power8"' /control/diagnostics/dtlto.json
        llvm-objdump --mcpu=pwr8 --disassemble-symbols=scale_pixel libcef.so >pixel.asm
        grep -w xvmulsp pixel.asm
    fi
    mv /build/backend "$cpu-joined"
    llvm-readelf -h libcef.so
    if [[ $UF_PHASE == use ]]; then
        llvm-readelf -SW libcef.so >sections
        grep -q ' \.rela\.text ' sections
    fi
done
