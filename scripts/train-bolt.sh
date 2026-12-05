#!/usr/bin/env bash
set -euo pipefail
shopt -s nullglob
browser=$1 tools=$2 out=$3 pages=$4

# libxul.so is the only thing instrumented. It holds essentially all of Firefox's
# code; the launcher is a stub that loads it and calls XRE_main, and it is the one
# binary in the tree whose image the recipe itself disturbs - ci/train-phase.sh
# gives it a DT_NEEDED entry with patchelf, and BOLT reads the result as having its
# _DYNAMIC symbol outside .dynamic. Instrumenting it would also mean a second image
# writing a profile: Firefox re-executes the launcher for every content process, so
# what it contributes is whatever the last child to exit happened to collect.
binary=libxul.so

# Alpine's linker puts Cortex-A53 erratum 843419 workaround veneers into the aarch64
# binaries it links, and BOLT refuses to rewrite one until it is told to drop them.
# The erratum affects Cortex-A53 r0p0 through r0p4 and bites code that changes what
# lives at an address after it has been fetched from; BOLT rewrites every branch in
# the binary anyway, so what it would be preserving here is a sequence it has
# already replaced. The same reasoning is why the apps repository passes this flag.
veneer=()
if [[ $(uname -m) == aarch64 ]]; then
	veneer=(--drop-cortex-a53-843419-veneers)
fi

work=$(mktemp -d "$out/bolt-training.XXXXXX")
trap 'rm -rf "$work"' EXIT

# abuild strips when it packages, not when it builds, so the compiled tree still
# carries its debug info, and that was most of the 1.25 GB libxul handed to BOLT on
# the first attempt at this: 37 minutes to instrument, 16 GB of runner and 16 GB of
# swap, against the 2 minutes it takes now. BOLT discards the debug sections in its
# output anyway, and warns that it does, so they come off first rather than being
# carried through, from the tree that is also the optimize step's input below.
strip --strip-debug "$browser/$binary"

cp -a "$browser" "$work/firefox"
cp -R "$pages" "$work/pages"
ffmpeg -v error -f lavfi -i testsrc=size=320x240:rate=30 -t 2 \
	-c:v libx264 -pix_fmt yuv420p -y "$work/pages/training.mp4"

run_page() { # $1: browser tree to run, $2: page to open in it
	local tree=$1 page=$2 rc=0 profile
	profile=$(mktemp -d "$work/profile.XXXXXX")
	timeout --kill-after=15 65s dbus-run-session -- \
		env LD_LIBRARY_PATH="$tree" MOZ_DISABLE_CONTENT_SANDBOX=1 MOZ_CRASHREPORTER_DISABLE=1 \
		"$tree/firefox" --headless --no-remote --profile "$profile" \
		"file://$page" || rc=$?
	return "$rc"
}

backtrace() { # $1: the page the instrumented browser died on
	if ! command -v gdb >/dev/null; then
		echo "bolt: no gdb in the builder image, so no backtrace" >&2
		return 0
	fi
	local dir
	dir=$(mktemp -d "$work/core.XXXXXX")
	echo "bolt: the instrumented browser under gdb" >&2
	env LD_LIBRARY_PATH="$work/firefox" MOZ_DISABLE_CONTENT_SANDBOX=1 \
		MOZ_CRASHREPORTER_DISABLE=1 \
		timeout --kill-after=30 240s gdb -batch -ex run -ex 'bt 15' \
		--args "$work/firefox/firefox" --headless --no-remote \
		--profile "$dir/profile" "file://$1" 2>&1 | tail -40 >&2 || true
}

echo "bolt: instrumenting $binary ($(stat -c %s "$browser/$binary") bytes), " \
	"$(awk '/MemAvailable/ { print int($2 / 1024) " MiB" }' /proc/meminfo) available"
# The profile file gets the writing process's PID appended, because Firefox is
# several processes and every one of them loads libxul: with one shared name, each
# dump replaces the last and what is left is a profile of whichever content process
# exited last rather than of the browsing that was being trained.
"$tools/bin/llvm-bolt" "$browser/$binary" --instrument \
	--runtime-instrumentation-lib="$tools/lib/libbolt_rt_instr.a" \
	--instrumentation-binpath="$work/firefox/$binary" \
	--instrumentation-file="$work/$binary.fdata" \
	--instrumentation-file-append-pid \
	--instrumentation-sleep-time=10 --instrumentation-no-counters-clear \
	"${veneer[@]+"${veneer[@]}"}" -o "$work/firefox/$binary"

mkdir -p "$work/shards"
index=0
for page in "$work/pages"/{index,scroll,video}.html; do
	index=$((index + 1))
	rc=0
	run_page "$work/firefox" "$page" || rc=$?
	# 124 is timeout's own status for a run it had to stop, which is what a training
	# run is meant to end as: the browser is still alive and browsing when the window
	# closes, and the runtime has been writing a profile every ten seconds.
	if [ "$rc" != 124 ]; then
		echo "BOLT browser training ended early (status $rc): $page" >&2
		# Whether the tree cannot run at all or only cannot run instrumented is the
		# difference between an unusable build and an unusable instrumentation, and
		# it is cheap to settle: the same page in the browser as it was before BOLT
		# touched it. Status 124 there means it ran the whole window.
		plain=0
		run_page "$browser" "$page" || plain=$?
		echo "bolt: the same page in the uninstrumented tree ended with status $plain" >&2
		backtrace "$page"
		exit 1
	fi
	collected=0
	for profile in "$work/$binary.fdata".*; do
		test -s "$profile" || continue
		mv "$profile" "$work/shards/$index-$collected.fdata"
		collected=$((collected + 1))
	done
	if [ "$collected" = 0 ]; then
		echo "BOLT wrote no profile while showing $page" >&2
		ls -l "$work" >&2
		exit 1
	fi
	echo "bolt: $collected process profiles from $(basename "$page")"
done

shards=("$work"/shards/*.fdata)
test "${#shards[@]}" -gt 0
"$tools/bin/merge-fdata" "${shards[@]}" >"$work/$binary.fdata"
test -s "$work/$binary.fdata"
"$tools/bin/llvm-bolt" "$browser/$binary" --data="$work/$binary.fdata" \
	--no-huge-pages --reorder-blocks=ext-tsp --reorder-functions=cdsort \
	--dyno-stats "${veneer[@]+"${veneer[@]}"}" \
	-o "$work/$binary.optimized" 2>&1 | tee "$work/$binary.log"
grep -Eq '[1-9][0-9]* out of [0-9]+ functions.*non-empty execution profile' "$work/$binary.log"
test -s "$work/$binary.optimized"
if cmp -s "$browser/$binary" "$work/$binary.optimized"; then
	echo "BOLT returned an unchanged $binary" >&2
	exit 1
fi
mv "$work/$binary.optimized" "$browser/$binary"
