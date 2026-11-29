#!/usr/bin/env bash
# Build the bundled uBlock Origin xpi from the pinned sources.
#
# Called by the APKBUILD's -ublock subpackage function. Kept out of the APKBUILD
# because the uAssets staging is fiddly enough to want its own failure messages,
# and because it lets CI build and inspect the xpi without a full Firefox build.
#
# Faithful to Alpine's community/ublock-origin recipe, with two deliberate
# differences:
#   * the uAssets trees are moved, not git-cloned, so the build needs no network
#     and no git history (upstream's build script otherwise pulls latest master);
#   * the xpi is stamped with SOURCE_DATE_EPOCH so the subpackage is reproducible.
#
# Usage: build-ublock.sh <srcdir> <out-xpi>
#   <srcdir> contains uBlock-<ver>/ plus the two extracted uAssets-<sha>/ trees,
#   as laid out by abuild's source= extraction.

set -euo pipefail

srcdir=${1:?usage: build-ublock.sh <srcdir> <out-xpi>}
out=${2:?usage: build-ublock.sh <srcdir> <out-xpi>}

# uBlock tags its version in dist/version (one bare number, no quoting); older
# releases used src/version.json.
version=$(head -n 1 "$srcdir"/uBlock-*/dist/version 2>/dev/null | tr -d '[:space:]')
if [ -z "$version" ]; then
	version=$(sed -n 's/^[[:space:]]*version[[:space:]]*=[[:space:]]*'"'"'\([0-9.]*\)'"'"'.*/\1/p' \
		"$srcdir"/uBlock-*/src/version.json 2>/dev/null | head -n 1)
fi
if [ -z "$version" ]; then
	# Fall back to the directory name; abuild names it uBlock-<pkgver>.
	version=$(basename "$(echo "$srcdir"/uBlock-*)" | sed 's/^uBlock-//')
fi

builddir="$srcdir/uBlock-$version"
[ -d "$builddir" ] || {
	echo "build-ublock: no uBlock-$version tree in $srcdir" >&2
	ls -d "$srcdir"/*/ >&2
	exit 1
}

# The two uAssets revisions: main = the filter lists shipped with the extension,
# prod = the gh-pages tree the updater serves. Both are pinned in
# config/sources.lock.json; here we only need to place them where the build
# expects them. abuild extracts each tarball to uAssets-<sha>/, so the two are
# only tellable apart by their contents: the gh-pages branch is the website that
# serves the lists, so it carries the Jekyll config and no build Makefile.
assets_main=
assets_prod=
for d in "$srcdir"/uAssets-*; do
	[ -d "$d" ] || continue
	if [ -f "$d/_config.yml" ]; then
		assets_prod=$d
	else
		assets_main=$d
	fi
done

for d in "$assets_main" "$assets_prod"; do
	[ -d "$d" ] || { echo "build-ublock: missing uAssets tree (looked in $srcdir)" >&2; exit 1; }
	[ -d "$d/filters" ] || { echo "build-ublock: $d is not a uAssets checkout (no filters/)" >&2; exit 1; }
done

mkdir -p "$builddir/dist/build/uAssets"
rm -rf "$builddir/dist/build/uAssets/main" "$builddir/dist/build/uAssets/prod"
cp -a "$assets_main" "$builddir/dist/build/uAssets/main"
cp -a "$assets_prod" "$builddir/dist/build/uAssets/prod"

cd "$builddir"

# `make firefox` produces dist/build/uBlock0.firefox.xpi. It needs node, npm and
# zip; the APKBUILD carries those in makedepends.
make firefox

built="dist/build/uBlock0.firefox.xpi"
[ -s "$built" ] || { echo "build-ublock: $builddir/$built was not produced" >&2; exit 1; }

# Normalise the zip timestamps so the subpackage byte-reproduces. Honour
# SOURCE_DATE_EPOCH when abuild sets it, else the newest source mtime.
epoch=${SOURCE_DATE_EPOCH:-}
if [ -z "$epoch" ]; then
	# busybox' find has no -printf, and the builder image only ships busybox.
	epoch=$(stat -c '%Y' "$builddir"/dist/version 2>/dev/null)
	[ -n "$epoch" ] || epoch=0
fi

if command -v strip-nondeterminism >/dev/null 2>&1; then
	strip-nondeterminism -t zip -T "$epoch" "$built"
else
	echo "build-ublock: strip-nondeterminism missing; xpi is not reproducible" >&2
fi

install -Dm644 "$built" "$out"

# Fail loudly if the xpi lost its signature-free structure along the way: an
# unsigned xpi still loads under our --allow-addon-sideload +
# --with-unsigned-addon-scopes=app,system flags, but a truncated one does not.
python3 - "$out" <<'PY'
import sys, zipfile
path = sys.argv[1]
with zipfile.ZipFile(path) as z:
    names = set(z.namelist())
    required = {"manifest.json"}
    missing = required - names
    if missing:
        sys.exit(f"build-ublock: {path} is missing {sorted(missing)}")
    bad = z.testzip()
    if bad:
        sys.exit(f"build-ublock: {path} has a corrupt entry: {bad}")
    manifest = z.read("manifest.json").decode()
if '"uBlock0@raymondhill.net"' not in manifest and "uBlock0" not in manifest:
    sys.exit("build-ublock: manifest.json does not look like uBlock Origin")
print(f"build-ublock: {path} ok ({len(names)} entries)")
PY
