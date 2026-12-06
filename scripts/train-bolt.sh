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

# How long the browser gets to show a page before it is asked to shut down, and
# how long it is then given to do so. The first is a browsing window, not a
# deadline: what a run has to leave behind is a profile, so the page is open for
# this long and the process is then sent TERM the way any Firefox is. The second
# exists because the profile is written by the instrumentation runtime during
# shutdown, and that runtime walks every counter it holds: the first run of this
# script spent an hour between the browser being asked to stop and it stopping.
window=${UFLINUX_BOLT_WINDOW:-180}
dump_wait=${UFLINUX_BOLT_DUMP_WAIT:-1200}

run_page() { # $1: browser tree to run, $2: page, $3: where to keep its log
	local tree=$1 page=$2 log=$3 rc=0 pid=0 waited=0 profile
	profile=$(mktemp -d "$work/profile.XXXXXX")
	# setsid so that the whole browser, launcher and content processes alike, is
	# in one process group that a single kill can reach: TERM to the launcher
	# alone leaves Firefox's children behind, and an orphan that still holds the
	# step's output open keeps the job running after the run itself is over.
	# --wait keeps setsid itself alive as that group's leader, so the pid this
	# shell holds is one that can be signalled and waited for whatever setsid
	# would otherwise have chosen to do about forking.
	setsid --wait dbus-run-session -- \
		env LD_LIBRARY_PATH="$tree" MOZ_DISABLE_CONTENT_SANDBOX=1 MOZ_CRASHREPORTER_DISABLE=1 \
		"$tree/firefox" --headless --no-remote --profile "$profile" \
		"file://$page" >"$log" 2>&1 &
	pid=$!
	# Polled rather than one long sleep, because a browser that cannot start is
	# known in seconds and there is no reason to spend the whole window finding
	# that out before saying so.
	while [ "$waited" -lt "$window" ] && kill -0 "$pid" 2>/dev/null; do
		sleep 5
		waited=$((waited + 5))
	done
	if ! kill -0 "$pid" 2>/dev/null; then
		echo "bolt: the browser was gone after ${waited}s of its ${window}s window" >&2
	fi
	kill -TERM -- "-$pid" 2>/dev/null || true
	waited=0
	while kill -0 "$pid" 2>/dev/null; do
		if [ "$waited" -ge "$dump_wait" ]; then
			echo "bolt: still writing its profile after ${dump_wait}s, stopping it" >&2
			kill -KILL -- "-$pid" 2>/dev/null || true
			break
		fi
		sleep 10
		waited=$((waited + 10))
	done
	wait "$pid" || rc=$?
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
	# Into a file rather than a pipe: gdb's inferior outlives gdb itself by a
	# moment or two, and a process that still holds the far end of a pipe keeps
	# `tail` reading and the step unclosed long after its own timeout fired.
	env LD_LIBRARY_PATH="$work/firefox" MOZ_DISABLE_CONTENT_SANDBOX=1 \
		MOZ_CRASHREPORTER_DISABLE=1 \
		timeout --kill-after=30 300s gdb -batch -ex run -ex 'bt 15' \
		--args "$work/firefox/firefox" --headless --no-remote \
		--profile "$dir/profile" "file://$1" >"$dir/gdb.txt" 2>&1 || true
	tail -40 "$dir/gdb.txt" >&2 || true
}

echo "bolt: instrumenting $binary ($(stat -c %s "$browser/$binary") bytes), " \
	"$(awk '/MemAvailable/ { print int($2 / 1024) " MiB" }' /proc/meminfo) available"
# The profile file gets the writing process's PID appended, because Firefox is
# several processes and every one of them loads libxul: with one shared name, each
# dump replaces the last and what is left is a profile of whichever content process
# exited last rather than of the browsing that was being trained.
# No --instrumentation-sleep-time: the runtime is asked to dump at exit only. The
# instrumented libxul carries 3.6 million counters over 279 thousand functions, and
# a dump walks every one of them, so a timer set to ten seconds spends the run
# writing the same profile over and over instead of browsing - which is what the
# first attempt here took an hour to notice, on a browser that never got as far as
# opening its first content process.
"$tools/bin/llvm-bolt" "$browser/$binary" --instrument \
	--runtime-instrumentation-lib="$tools/lib/libbolt_rt_instr.a" \
	--instrumentation-binpath="$work/firefox/$binary" \
	--instrumentation-file="$work/$binary.fdata" \
	--instrumentation-file-append-pid \
	--instrumentation-no-counters-clear \
	"${veneer[@]+"${veneer[@]}"}" -o "$work/firefox/$binary"

mkdir -p "$work/shards"
index=0
for page in "$work/pages"/{index,scroll,video}.html; do
	index=$((index + 1))
	rc=0
	run_page "$work/firefox" "$page" "$work/run-$index.log" || rc=$?
	tail -6 "$work/run-$index.log" >&2 || true
	collected=0
	for profile in "$work/$binary.fdata".*; do
		test -s "$profile" || continue
		mv "$profile" "$work/shards/$index-$collected.fdata"
		collected=$((collected + 1))
	done
	if [ "$collected" = 0 ]; then
		echo "BOLT wrote no profile while showing $page (browser status $rc)" >&2
		# Whether the tree cannot run at all or only cannot run instrumented is the
		# difference between an unusable build and an unusable instrumentation, and
		# it is cheap to settle: the same page in the browser as it was before BOLT
		# touched it. Status 0 there, or a status of 137 from a run this script had
		# to stop itself, means it ran the whole window.
		plain=0
		run_page "$browser" "$page" "$work/control-$index.log" || plain=$?
		echo "bolt: the same page in the uninstrumented tree ended with status $plain" >&2
		backtrace "$page"
		ls -l "$work" >&2
		exit 1
	fi
	echo "bolt: $collected process profiles from $(basename "$page") (browser status $rc)"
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
