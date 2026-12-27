#!/usr/bin/env bash
# Run only in a disposable CI container. Simulate four fresh, isolated runners.
set -euo pipefail
export repo=/repo
mkdir -p /build /control
cd /build
mkdir src
out=src/out/bld
mkdir -p "$out"
cat >"$out/toolchain.ninja" <<'NINJA'
rule cc
  command = clang-23 -MD -MF $out.d -fPIC -c $in -o $out
  depfile = $out.d
  deps = gcc
rule cxx
  command = clang++-23 -MD -MF $out.d -fPIC -c $in -o $out
  depfile = $out.d
  deps = gcc
NINJA
cat >"$out/build.ninja" <<'NINJA'
include toolchain.ninja
rule gen
  command = echo '#define GENERATED 42' > $out
build generated.h: gen
rule link
  command = clang++-23 -fuse-ld=lld -nostdlib -shared $in -o $out
NINJA
echo '#define VALUE 1' >"$out/header.h"
objects=()
for i in {0..7}; do
    printf '#include "generated.h"\n#include "header.h"\nint fn%d() {return VALUE + GENERATED;}\n' "$i" >"$out/$i.cc"
    echo "build $i.o: cxx $i.cc | generated.h" >>"$out/build.ninja"
    objects+=("$i.o")
done
echo "build libtest.so: link ${objects[*]}" >>"$out/build.ninja"

ninja -C "$out" -t graph libtest.so | python3 /repo/ci/cef/shards.py plan 4
ninja -C "$out" -f uf-shared.ninja uf-work
mv src shared
for i in {0..3}; do
    cp -a shared src
    touch /tmp/before
    ninja -C "$out" -f "uf-$i.ninja" uf-work
    SHARD=$i bash /repo/ci/cef/build.sh save shard
    mv /control/layer.tar.zst "worker-$i.tar.zst"
    mv src "worker-$i"
done
mv shared src
for i in 3 1 0 2; do
    mv "worker-$i.tar.zst" /control/layer.tar.zst
    bash /repo/ci/cef/build.sh restore
done
# Only the link should run. An implicit header change must then dirty all objects.
ninja -C "$out" -f uf-main.ninja libtest.so | tee join.log
test -s "$out/libtest.so"
if grep -q ' -c ' join.log; then exit 1; fi
touch "$out/header.h"
ninja -C "$out" -f uf-main.ninja -n libtest.so >changed.log
test "$(grep -c ' -c ' changed.log)" = 8
