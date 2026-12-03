#!/usr/bin/env bash
#
# train.sh — PGO training driver for the Web Browser.
#
# Run the Mozilla profileserver against the instrumented build.
set -euo pipefail

objdir=""
pkgdist=""
out=""

die() {
	echo "train.sh: $*" >&2
	exit 1
}

while [ "$#" -gt 0 ]; do
	case $1 in
		--objdir) objdir=${2:?--objdir needs a value}; shift 2 ;;
		--pkg-dist) pkgdist=${2:?--pkg-dist needs a value}; shift 2 ;;
		--out) out=${2:?--out needs a value}; shift 2 ;;
		*) die "unknown argument: $1" ;;
	esac
done

[ -n "$objdir" ] && [ -n "$pkgdist" ] && [ -n "$out" ] ||
	die "usage: train.sh --objdir DIR --pkg-dist DIR --out DIR"
[ -d "$objdir" ] || die "no such objdir: $objdir"
[ -d "$pkgdist" ] || die "no such pkg-dist: $pkgdist"
mkdir -p "$out"
out=$(cd "$out" && pwd)

xdg_runtime=$(mktemp -d "$out/pgo-runtime-XXXXXX")
trap 'rm -rf "$xdg_runtime"' EXIT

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
"$objdir/../mach" python "$objdir/../build/pgo/profileserver.py" --binary "$pkgdist/firefox"

cp -f merged.profdata "$out/merged.profdata"
test -s "$out/merged.profdata" || die "profileserver produced an empty merged.profdata"
test -s "$out/jarlog" || die "profileserver produced an empty jarlog"
