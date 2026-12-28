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
# Simulate a stale GN stamp reached through a dependency, even with -f.
rule gn
  command = exit 1
build build.ninja.stamp: gn
  generator = 1
  depfile = build.ninja.d

build build.ninja: phony build.ninja.stamp
  generator = 1

rule gen
  command = echo '#define GENERATED 42' > $out
build generated.h: gen | build.ninja
rule link
  command = clang++-23 -fuse-ld=lld -nostdlib -shared $in -o $out
rule cef_link
  command = /repo/ci/cef/link.sh -fuse-ld=lld -nostdlib -shared @$out.rsp -o $out
  rspfile = $out.rsp
  rspfile_content = $in
NINJA
echo '#define VALUE 1' >"$out/header.h"
objects=()
for i in {0..7}; do
    printf '#include "generated.h"\n#include "header.h"\nint fn%d() {return VALUE + GENERATED;}\n' "$i" >"$out/$i.cc"
    echo "build $i.o: cxx $i.cc | generated.h" >>"$out/build.ninja"
    objects+=("$i.o")
done
echo "build libtest.so: link ${objects[*]}" >>"$out/build.ninja"
echo "build libcef.so: cef_link ${objects[*]}" >>"$out/build.ninja"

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

# Simulate the training library handoff. Its fresh linker runner has the
# objects and checkpoint, but neither a live Ninja graph nor the original rsp.
export UF_PHASE=generate CXX=clang++-23
mkdir -p /control/diagnostics
touch /tmp/before
if STEP=compile ninja -C "$out" -f uf-main.ninja libcef.so >defer.log 2>&1; then exit 1; fi
test -f /control/compiled || { cat defer.log; exit 1; }
bash /repo/ci/cef/build.sh save objects
rm "$out"/uf-link.{args,rsp}
bash /repo/ci/cef/build.sh restore
rm -f "$out/libcef.so.rsp" "$out/build.ninja" "$out/uf-main.ninja"
(cd "$out" && STEP="link" /repo/ci/cef/link.sh --resume)
test -s "$out/libcef.so"
