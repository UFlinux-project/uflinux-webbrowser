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
echo 'int read_value(); int helper0(); int entry() { return read_value() + helper0(); }' >entry.cc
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
            if [[ $cpu == aarch64 ]]; then bolt_flags+=("-Wl,-init=,-fini="); fi
            ;;
        powerpc64le)
            export UF_PHASE=plain
            cpu_flags=(-mcpu=power8 -mabi=elfv2 -mtune=power8 -faltivec-src-compat=mixed)
            ;;
        riscv64)
            export UF_PHASE=plain
            cpu_flags=(-march=rv64gc -mabi=lp64d)
            ;;
    esac
    "$CXX" --target="$CTARGET" -flto=thin -fPIC -fsplit-lto-unit -fwhole-program-vtables \
        "${cpu_flags[@]}" -O2 -c module.cc entry.cc helper*.cc
    "$CXX" --target="$CTARGET" -fPIC -O2 -Wa,--crel,--allow-experimental-crel -c native.cc
    llvm-ar rcs modules.a module.o
    # LLD extracts bitcode from .rlib archives too. Exercise the archive
    # member and its importer without needing four Rust standard libraries.
    llvm-ar rcs helpers.rlib helper0.o
    echo 'native.o entry.o helpers.rlib modules.a' >libcef.so.rsp
    link=(/repo/ci/cef/link.sh --target="$CTARGET" -nostdlib -fuse-ld=lld -flto=thin
          "-Wl,--lto-O2" "${bolt_flags[@]}" -shared -fthinlto-distributor=/repo/ci/cef/dtlto.py
          "-Wl,--thinlto-jobs=all" "-Wl,-mllvm,-import-instr-limit=30" @./libcef.so.rsp helper{1..15}.o -o ./libcef.so)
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
    grep -q 'Incomplete ThinLTO cache' incomplete.log
    mv "$cpu-3"/* /build/backend/
    # All four workers finished. Give LLD one changed module so a stale key
    # must be reconciled using the final index on every architecture.
    echo 'int helper15() {return 1515;}' | "$CXX" --target="$CTARGET" -flto=thin -fPIC \
        -fsplit-lto-unit -fwhole-program-vtables "${cpu_flags[@]}" -O2 -x c++ -c - -o helper15.o
    STEP="link" "${link[@]}"
    grep -q '"restored": 18,' /control/diagnostics/dtlto.json
    grep -q '"recompiled": 1,' /control/diagnostics/dtlto.json
    STEP="link" "${link[@]}"
    grep -q '"recompiled": 0,' /control/diagnostics/dtlto.json
    if [[ $cpu == powerpc64le ]]; then
        # A legacy POWER checkpoint has no backend for the new scalar inputs.
        extra=obj/third_party/xnnpack/power-extra
        mkdir -p "$extra"
        echo 'int portable_kernel() {return 1;}' | "$CXX" --target="$CTARGET" -flto=thin -fPIC \
            -fsplit-lto-unit -fwhole-program-vtables "${cpu_flags[@]}" -O2 -x c++ -c - -o "$extra/0.o"
        echo "$extra/0.o" >>uf-link.rsp
        STEP="link" "${link[@]}"
        grep -q '"restored": 19,' /control/diagnostics/dtlto.json
        grep -q '"recompiled": 1,' /control/diagnostics/dtlto.json
        llvm-nm -C --defined-only libcef.so | grep -F ' T portable_kernel()'
        # Correcting the old POWER dispatch makes two archive members live.
        extra=obj/third_party/libvpx/libvpx
        mkdir -p "$extra"
        for member in deblock subtract; do
            echo "int $member() {return 2;}" | "$CXX" --target="$CTARGET" -flto=thin -fPIC \
                -fsplit-lto-unit -fwhole-program-vtables "${cpu_flags[@]}" -O2 -x c++ -c - -o "$extra/$member.o"
            echo "$extra/$member.o" >>uf-link.rsp
        done
        touch /build/vpx-recompiled
        STEP="link" "${link[@]}"
        rm /build/vpx-recompiled
        grep -q '"restored": 21,' /control/diagnostics/dtlto.json
        grep -q '"recompiled": 2,' /control/diagnostics/dtlto.json
    fi
    PYTHONPATH=/repo/ci/cef python3 - "$cpu" <<'PY'
import os, sys
from pathlib import Path
from sdk import validate_link
from verify import check_header

arch = "ppc64le" if sys.argv[1] == "powerpc64le" else sys.argv[1]
validate_link(Path("/control/diagnostics/link-command").read_text().splitlines(), arch, os.environ["UF_PHASE"])
check_header(Path("libcef.so").read_bytes()[:64], arch)
PY
    if [[ $cpu == powerpc64le ]]; then
        grep -q '"-mcpu=power8"' /control/diagnostics/dtlto.json
        grep -q '"-mabi=elfv2"' /control/diagnostics/dtlto.json
        llvm-objdump --mcpu=pwr8 --disassemble-symbols=scale_pixel libcef.so >pixel.asm
        grep -w xvmulsp pixel.asm
    elif [[ $cpu == riscv64 ]]; then
        grep -q '"-march=rv64gc"' /control/diagnostics/dtlto.json
        grep -q '"-mabi=lp64d"' /control/diagnostics/dtlto.json
    else
        grep -q '"-enable-ext-tsp-block-placement=1"' /control/diagnostics/dtlto.json
    fi
    mv /build/backend "$cpu-joined"
    llvm-readelf -h libcef.so
    if [[ $UF_PHASE == use ]]; then
        bash /repo/ci/cef/check-bolt.sh libcef.so sections
        # Also cover ordinary RELA and a link without --emit-relocs.
        plain=("$CXX" --target="$CTARGET" -nostdlib -fuse-ld=lld -shared -fPIC -O2 native.cc -o plain.so)
        "${plain[@]}"
        if bash /repo/ci/cef/check-bolt.sh plain.so sections 2>/dev/null; then exit 1; fi
        "${plain[@]}" -Wl,--emit-relocs
        bash /repo/ci/cef/check-bolt.sh plain.so sections
        if [[ $cpu == aarch64 ]]; then
            # Simulate the legacy tags supplied by musl's startup objects.
            echo 'extern "C" void _init() {} extern "C" void _fini() {}' >legacy.cc
            "${plain[@]}" legacy.cc -Wl,--emit-relocs
            if bash /repo/ci/cef/check-bolt.sh plain.so sections 2>/dev/null; then exit 1; fi
            "${plain[@]}" legacy.cc "${bolt_flags[@]}"
            bash /repo/ci/cef/check-bolt.sh plain.so sections
        fi
    fi
done
