#!/usr/bin/env bash
#
# unpack-profile.sh — extract profiles/webbrowser-<arch>.tar.gz and verify it
# still matches this tree.
#
# Usage: scripts/unpack-profile.sh <arch> <dest>
#
# Exits 3 when the archive's MANIFEST disagrees with the current tree on the
# Firefox version or the patch-set hash. That is the staleness rule: the
# caller (the APKBUILD's BOLT/PGO path) must then fail the build rather than
# optimise a binary with a profile trained on different code. Exit 4 means
# the archive is missing or malformed.
#
# The patch-set hash is computed exactly as in scripts/pack-profiles.sh
# (sorted patches/*.patch, then mozconfig.in) — keep the two in sync.

set -euo pipefail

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

[ "$#" -eq 2 ] || {
	echo "usage: $0 <arch> <dest>" >&2
	exit 64
}
arch=$1
dest=$2
archive=${PROFILES_DIR:-$root/profiles}/webbrowser-$arch.tar.gz

[ -f "$archive" ] || { echo "unpack-profile.sh: no profile archive: $archive" >&2; exit 4; }

mkdir -p "$dest"
dest=$(cd "$dest" && pwd)
tar -xzf "$archive" -C "$dest" || { echo "unpack-profile.sh: cannot unpack $archive" >&2; exit 4; }

manifest=$dest/MANIFEST
[ -f "$manifest" ] || { echo "unpack-profile.sh: $archive has no MANIFEST" >&2; exit 4; }

manifest_value() {
	sed -n "s/^$1=//p" "$manifest" | head -n1
}

want_firefox=$(manifest_value firefox_version)
want_patchset=$(manifest_value patchset_sha256)
{ [ -n "$want_firefox" ] && [ -n "$want_patchset" ]; } || {
	echo "unpack-profile.sh: $manifest is missing firefox_version/patchset_sha256" >&2
	exit 4
}

command -v python3 >/dev/null 2>&1 || { echo "unpack-profile.sh: python3 required" >&2; exit 1; }
have_firefox=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["firefox"]["version"])' "$root/config/sources.lock.json")
have_patchset=$(patchset_sha256)

if [ "$have_firefox" != "$want_firefox" ]; then
	echo "unpack-profile.sh: STALE PROFILE for $arch: trained on Firefox $want_firefox, tree is $have_firefox" >&2
	exit 3
fi
if [ "$have_patchset" != "$want_patchset" ]; then
	echo "unpack-profile.sh: STALE PROFILE for $arch: patch set changed since the profile was trained" >&2
	echo "  archive $want_patchset" >&2
	echo "  tree    $have_patchset" >&2
	exit 3
fi

echo "unpack-profile.sh: $arch profile matches the tree (firefox $have_firefox, patchset ${have_patchset:0:12}…, llvm $(manifest_value llvm_version), bolt $(manifest_value bolt_version), created $(manifest_value created))"
