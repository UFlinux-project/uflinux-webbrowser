#!/usr/bin/env bash
set -euo pipefail
shopt -s nullglob
browser=$1 tools=$2 out=$3 pages=$4
work=$(mktemp -d "$out/bolt-training.XXXXXX")
trap 'rm -rf "$work"' EXIT
cp -a "$browser" "$work/firefox"
cp -R "$pages" "$work/pages"
ffmpeg -v error -f lavfi -i testsrc=size=320x240:rate=30 -t 2 \
	-c:v libx264 -pix_fmt yuv420p -y "$work/pages/training.mp4"

for binary in firefox libxul.so; do
	# An exit 137 here means the runner ran out of memory: llvm-bolt holds the whole
	# binary, its relocations and its function map at once. The failure is only a
	# signal, so record the size it was handed next to the memory there was for it.
	echo "bolt: instrumenting $binary ($(stat -c %s "$browser/$binary") bytes), " \
		"$(awk '/MemAvailable/ { print int($2 / 1024) " MiB" }' /proc/meminfo) available"
	"$tools/bin/llvm-bolt" "$browser/$binary" --instrument \
		--runtime-instrumentation-lib="$tools/lib/libbolt_rt_instr.a" \
		--instrumentation-binpath="$work/firefox/$binary" \
		--instrumentation-file="$work/$binary.fdata" \
		--instrumentation-sleep-time=10 --instrumentation-no-counters-clear \
		-o "$work/firefox/$binary"
done
for page in "$work/pages"/{index,scroll,video}.html; do
	profile=$(mktemp -d "$work/profile.XXXXXX")
	rc=0
	timeout --kill-after=15 65s dbus-run-session -- \
		env LD_LIBRARY_PATH="$work/firefox" MOZ_DISABLE_CONTENT_SANDBOX=1 MOZ_CRASHREPORTER_DISABLE=1 \
		"$work/firefox/firefox" --headless --no-remote --profile "$profile" \
		"file://$page" || rc=$?
	if [[ $rc != 124 ]]; then
		echo "BOLT browser training ended early (status $rc): $page" >&2
		exit 1
	fi
	for binary in firefox libxul.so; do
		test -s "$work/$binary.fdata"
		mv "$work/$binary.fdata" "$work/$binary.fdata.${page##*/}"
	done
done
for binary in firefox libxul.so; do
	shards=("$work/$binary.fdata".*)
	test "${#shards[@]}" -gt 0
	"$tools/bin/merge-fdata" "${shards[@]}" >"$work/$binary.fdata"
	test -s "$work/$binary.fdata"
	"$tools/bin/llvm-bolt" "$browser/$binary" --data="$work/$binary.fdata" \
		--no-huge-pages --reorder-blocks=ext-tsp --reorder-functions=cdsort \
		--dyno-stats -o "$work/$binary.optimized" 2>&1 | tee "$work/$binary.log"
	grep -Eq '[1-9][0-9]* out of [0-9]+ functions.*non-empty execution profile' "$work/$binary.log"
	test -s "$work/$binary.optimized"
	if cmp -s "$browser/$binary" "$work/$binary.optimized"; then
		echo "BOLT returned an unchanged $binary" >&2
		exit 1
	fi
	mv "$work/$binary.optimized" "$browser/$binary"
done
