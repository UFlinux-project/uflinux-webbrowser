#!/usr/bin/env bash
#
# train.sh — PGO + BOLT training driver for the Web Browser.
#
# NOT ON THE RELEASE PATH. This script only runs from refresh-profiles.yml
# (manual dispatch + weekly), which does the full instrument -> train ->
# apply cycle and opens a PR with the result under profiles/. A release
# build replays the committed profiles instead (UFLINUX_APORT_PROFILE_REPLAY=1),
# because training roughly doubles the wall time and the release job has a
# 6 h budget.
#
# Usage:
#   scripts/train.sh --objdir DIR --pkg-dist DIR --out DIR [--with-bolt] [--timeout SECS]
#
#   --objdir DIR     the Firefox object directory (where ./mach lives). The
#                    PGO pass runs `./mach python build/pgo/profileserver.py`
#                    here, exactly like Alpine's APKBUILD build() env block.
#   --pkg-dist DIR   the staged dist/firefox tree (the directory that holds
#                    the `firefox` binary, libxul.so and friends). With
#                    --with-bolt these must be the *instrumented* binaries:
#                    the APKBUILD runs llvm-bolt --instrument over them
#                    first, with
#                      --instrumentation-file=<out>/<name>.fdata
#                      --instrumentation-file-append-pid
#                    so the runtime drops <name>.fdata.<pid> shards in --out.
#   --out DIR        profile output directory. Everything pack-profiles.sh
#                    needs ends up here: merged.profdata, jarlog,
#                    firefox.fdata, libxul.so.fdata.
#   --with-bolt      also run the instrumented binaries against the local
#                    training pages in scripts/train-pages/ and merge the
#                    resulting fdata shards.
#   --timeout SECS   per-page wall-clock cap for the BOLT training runs
#                    (default 90). A timeout is expected — firefox is
#                    SIGTERM'd and the BOLT runtime flushes on exit.
#
# BOLT tools are found on PATH, or in $UFLINUX_APORT_BOLT_DIR when set
# (see the contract block in scripts/build-bolt.sh).

set -euo pipefail

export PATH="${UFLINUX_APORT_BOLT_DIR:+$UFLINUX_APORT_BOLT_DIR:}$PATH"

objdir=""
pkgdist=""
out=""
with_bolt=0
timeout_secs=90

die() {
	echo "train.sh: $*" >&2
	exit 1
}

while [ "$#" -gt 0 ]; do
	case $1 in
		--objdir) objdir=${2:?--objdir needs a value}; shift 2 ;;
		--pkg-dist) pkgdist=${2:?--pkg-dist needs a value}; shift 2 ;;
		--out) out=${2:?--out needs a value}; shift 2 ;;
		--with-bolt) with_bolt=1; shift ;;
		--timeout) timeout_secs=${2:?--timeout needs a value}; shift 2 ;;
		*) die "unknown argument: $1" ;;
	esac
done

[ -n "$objdir" ] && [ -n "$pkgdist" ] && [ -n "$out" ] ||
	die "usage: train.sh --objdir DIR --pkg-dist DIR --out DIR [--with-bolt] [--timeout SECS]"
[ -d "$objdir" ] || die "no such objdir: $objdir"
[ -d "$pkgdist" ] || die "no such pkg-dist: $pkgdist"
mkdir -p "$out"
out=$(cd "$out" && pwd)

scriptdir=$(cd "$(dirname "$0")" && pwd)
xdg_runtime=$(mktemp -d "$out/pgo-runtime-XXXXXX")

# ---------------------------------------------------------------------------
# 1. PGO: the profileserver pass, verbatim from Alpine's firefox APKBUILD.
#    Writes merged.profdata (into the objdir) and jarlog (into --out).
# ---------------------------------------------------------------------------
cd "$objdir"
LLVM_PROFDATA=llvm-profdata \
JARLOG_FILE="$out/jarlog" \
GDK_BACKEND=x11 \
LD_LIBRARY_PATH="$pkgdist" \
XDG_RUNTIME_DIR="$xdg_runtime" \
MOZ_ENABLE_WAYLAND=0 \
xvfb-run -a -s "-screen 0 1920x1080x24 -nolisten local" \
dbus-run-session -- \
./mach python build/pgo/profileserver.py

cp -f merged.profdata "$out/merged.profdata"
test -s "$out/merged.profdata" || die "profileserver produced an empty merged.profdata"
test -s "$out/jarlog" || die "profileserver produced an empty jarlog"

# ---------------------------------------------------------------------------
# 2. BOLT: run the instrumented binaries against a small local page set so
#    the profile covers real browsing, not just startup. Each page gets its
#    own fresh-profile run (append-pid means every run adds a shard); the
#    run normally ends when `timeout` sends SIGTERM, which the BOLT runtime
#    treats as a flush point.
# ---------------------------------------------------------------------------
if [ "$with_bolt" -eq 1 ]; then
	command -v merge-fdata >/dev/null 2>&1 ||
		die "merge-fdata not on PATH and UFLINUX_APORT_BOLT_DIR not set"

	train_page() {
		local page=$1 profile rc=0
		profile=$(mktemp -d "$out/train-profile-XXXXXX")
		echo "train.sh: training on $page"
		timeout -k 5 "$timeout_secs" env \
			LD_LIBRARY_PATH="$pkgdist" \
			GDK_BACKEND=x11 \
			MOZ_ENABLE_WAYLAND=0 \
			XDG_RUNTIME_DIR="$xdg_runtime" \
			MOZ_CRASHREPORTER_DISABLE=1 \
			MOZ_NO_REMOTE=1 \
			MOZ_DISABLE_CONTENT_SANDBOX=1 \
			MOZ_DISABLE_GPU_SANDBOX=1 \
			MOZ_DISABLE_SOCKET_PROCESS_SANDBOX=1 \
			xvfb-run -a -s "-screen 0 1920x1080x24 -nolisten local" \
			dbus-run-session -- \
			"$pkgdist/firefox" -no-remote -profile "$profile" \
			-new-window "file://$page" || rc=$?
		# 124 = the expected "page loaded, firefox still open, SIGTERM'd".
		# Anything else means the instrumented binary actually broke.
		if [ "$rc" -ne 0 ] && [ "$rc" -ne 124 ]; then
			die "instrumented firefox failed on $page (exit $rc)"
		fi
	}

	for page in index.html scroll.html video.html; do
		train_page "$scriptdir/train-pages/$page"
	done

	# 3. Merge the per-pid shards into one fdata per binary. The shard glob
	#    <name>.fdata.* never matches the merged <name>.fdata itself.
	shopt -s nullglob
	for name in firefox libxul.so; do
		shards=("$out/$name.fdata".*)
		[ "${#shards[@]}" -gt 0 ] ||
			die "no BOLT shards $out/$name.fdata.* — the instrumented run collected nothing"
		merge-fdata "${shards[@]}" >"$out/$name.fdata.tmp"
		mv "$out/$name.fdata.tmp" "$out/$name.fdata"
		test -s "$out/$name.fdata" || die "merged $out/$name.fdata is empty"
		echo "train.sh: merged ${#shards[@]} shards into $name.fdata"
	done
	shopt -u nullglob
fi

echo "train.sh: profiles ready in $out"
