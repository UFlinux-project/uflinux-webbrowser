#!/usr/bin/env bash
set -euo pipefail
shopt -s nullglob
browser=$1 tools=$2 out=$3 pages=$4
work=$(mktemp -d "$out/bolt-training.XXXXXX")
trap 'rm -rf "$work"' EXIT
# abuild strips when it packages, not when it builds, so the compiled tree still
# carries its debug info, and that is most of the 1.25 GB libxul that gets handed
# to BOLT. It costs more than time and memory: BOLT reported 28346 relocations it
# could not analyse, and instrumentation moves code, so a relocation BOLT could not
# account for is a pointer to where a function used to be. The instrumented output
# loses its debug sections regardless - BOLT warns that it strips them - so they are
# removed here instead of carried through, from the tree that is also the optimize
# step's input below.
for binary in firefox libxul.so; do
	strip --strip-debug "$browser/$binary"
done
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
		# Whether the tree cannot run at all or only cannot run instrumented is the
		# difference between an unusable build and an unusable instrumentation, and
		# it is cheap to settle: the same page, in the browser as it was before BOLT
		# touched it.
		rc2=0
		other=$(mktemp -d "$work/plain.XXXXXX")
		timeout --kill-after=15 45s dbus-run-session -- \
			env LD_LIBRARY_PATH="$browser" MOZ_DISABLE_CONTENT_SANDBOX=1 \
			MOZ_CRASHREPORTER_DISABLE=1 \
			"$browser/firefox" --headless --no-remote --profile "$other" \
			"file://$page" || rc2=$?
		echo "bolt: the same page in the uninstrumented tree ended with status $rc2" >&2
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
