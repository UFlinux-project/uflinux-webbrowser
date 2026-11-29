#!/usr/bin/env bash
#
# pack-profiles.sh — pack one arch's training output into the committed
# profile archive profiles/webbrowser-<arch>.tar.gz.
#
# NOT ON THE RELEASE PATH: run from refresh-profiles.yml after scripts/train.sh.
#
# Usage: scripts/pack-profiles.sh <arch> <profile-dir> [output-dir]
#
#   <arch>          x86_64 | aarch64 (must have pgo=true in config/arches.json)
#   <profile-dir>   the --out directory of scripts/train.sh; must contain
#                   merged.profdata and jarlog, plus firefox.fdata and
#                   libxul.so.fdata when the arch uses BOLT.
#   [output-dir]    where to write webbrowser-<arch>.tar.gz
#                   (default: <repo>/profiles).
#
# The archive carries a MANIFEST that keys the profiles on the exact tree
# they were trained against. scripts/unpack-profile.sh re-checks it and
# exits 3 on a mismatch, so a stale profile can never silently ship.
#
# The patch-set hash is reproducible: sha256 over the concatenation of every
# aports/uflinux-webbrowser/patches/*.patch (sorted by name) followed by
# aports/uflinux-webbrowser/mozconfig.in. The same computation is duplicated
# verbatim in scripts/unpack-profile.sh — keep the two in sync.

set -euo pipefail

# llvm-bolt/merge-fdata live in the build-bolt.sh prefix, not on the base PATH.
export PATH="${UFLINUX_APORT_BOLT_DIR:+$UFLINUX_APORT_BOLT_DIR:}$PATH"

root=$(cd "$(dirname "$0")/.." && pwd)
aportdir=$root/aports/uflinux-webbrowser

patchset_sha256() {
	{
		for patch in "$aportdir"/patches/*.patch; do
			cat "$patch"
		done
		cat "$aportdir/mozconfig.in"
	} | sha256sum | cut -d' ' -f1
}

[ "$#" -ge 2 ] && [ "$#" -le 3 ] || {
	echo "usage: $0 <arch> <profile-dir> [output-dir]" >&2
	exit 64
}
arch=$1
profiles=$2
outdir=${3:-$root/profiles}

[ -d "$profiles" ] || { echo "pack-profiles.sh: no such profile dir: $profiles" >&2; exit 1; }
command -v python3 >/dev/null 2>&1 || { echo "pack-profiles.sh: python3 required" >&2; exit 1; }

lock=$root/config/sources.lock.json
firefox_version=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["firefox"]["version"])' "$lock")
llvm_version=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["llvm-bolt"]["version"])' "$lock")
# llvm-bolt's banner is "LLVM (...): / LLVM version 22.1.3 / ..."; grab the
# number rather than a line index so a banner reflow cannot break the manifest.
bolt_version=$(llvm-bolt --version 2>/dev/null |
	sed -n 's/.*[Vv]ersion \([0-9][0-9.]*\).*/\1/p' | head -n1) || true
bolt_version=${bolt_version:-unknown}

# Files that must be present, keyed on whether the arch uses BOLT
# (config/arches.json, not the source lock).
bolt=$(python3 -c 'import json,sys; print("yes" if ((json.load(open(sys.argv[1])).get("arches") or {}).get(sys.argv[2]) or {}).get("bolt") else "no")' "$root/config/arches.json" "$arch")

required=(merged.profdata jarlog)
if [ "$bolt" = yes ]; then
	required+=(firefox.fdata libxul.so.fdata)
fi
for name in "${required[@]}"; do
	test -s "$profiles/$name" || {
		echo "pack-profiles.sh: $profiles/$name missing or empty" >&2
		exit 1
	}
done

manifest=$(mktemp "$profiles/MANIFEST.XXXXXX")
{
	echo "arch=$arch"
	echo "firefox_version=$firefox_version"
	echo "patchset_sha256=$(patchset_sha256)"
	echo "llvm_version=$llvm_version"
	echo "bolt_version=$bolt_version"
	echo "created=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
} >"$manifest"

mkdir -p "$outdir"
archive=$outdir/webbrowser-$arch.tar.gz

# Normalised tar so a refresh that changes nothing else does not churn the
# blob: sorted names, uid/gid 0, fixed mtime when SOURCE_DATE_EPOCH is set.
tar_args=(--format=gnu --sort=name --owner=0 --group=0 --numeric-owner)
if [ -n "${SOURCE_DATE_EPOCH:-}" ]; then
	tar_args+=(--mtime="@${SOURCE_DATE_EPOCH}")
fi

files=(MANIFEST merged.profdata jarlog)
if [ "$bolt" = yes ]; then
	files+=(firefox.fdata libxul.so.fdata)
fi

# mktemp mode is 0600; the archive must not carry a root-only manifest.
install -m644 "$manifest" "$profiles/MANIFEST"
rm -f "$archive"
tar "${tar_args[@]}" -C "$profiles" -czf "$archive" "${files[@]}"
rm -f "$profiles/MANIFEST"

echo "pack-profiles.sh: wrote $archive"
