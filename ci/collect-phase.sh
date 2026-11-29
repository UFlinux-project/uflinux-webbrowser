#!/bin/sh
# Turn finished .apk files into signed, compressed release assets.
#
# Runs *inside* the builder container (ci/collect.sh is the host-side wrapper),
# because signing needs abuild-sign and `apk verify`, and neither is packaged
# for Ubuntu, which is what the runner itself runs. Alpine has both, and it is
# the same image the packages were built in.
#
# The order matters: a package is only signed once it has passed the audit, and
# only compressed once the signature has been checked, so a bad package cannot
# reach a release asset.
#
# Env:
#   APKS_IN     directory holding the .apk files       (default /artifacts/in)
#   ASSETS_OUT  directory the .apk.zst assets go to    (default /artifacts/out)
#   KEYS_DIR    trusted-key directory for apk verify   (default /tmp/apk-keys)
#   ZSTD_ARGS   zstd arguments                         (default -19 --long=27)
#   UFLINUX_APK_SIGNING_KEY[_FILE], UFLINUX_APK_PUBKEY  see scripts/sign-apk.sh

set -eu

scriptdir=$(cd -- "$(dirname -- "$0")/.." && pwd)
indir=${APKS_IN:-/artifacts/in}
outdir=${ASSETS_OUT:-/artifacts/out}
zstd_args=${ZSTD_ARGS:--19 --long=27}

# /etc/apk/keys is root-owned and this runs unprivileged, so sign-apk.sh gets an
# explicit directory to drop the public key in.
export KEYS_DIR="${KEYS_DIR:-/tmp/apk-keys}"

set --
for apk in "$indir"/*.apk; do
	[ -f "$apk" ] || continue
	set -- "$@" "$apk"
done
[ "$#" -gt 0 ] || {
	echo "collect: no .apk files in $indir" >&2
	exit 1
}

echo "collect: auditing $# package(s)"
"$scriptdir/scripts/verify-package.sh" "$@"

echo "collect: signing in-package (EC P-384 inside the apk v2 RSA256 stream)"
"$scriptdir/scripts/sign-apk.sh" sign "$@"

echo "collect: verifying against the published public key"
mkdir -p "$KEYS_DIR"
"$scriptdir/scripts/sign-apk.sh" verify "$@"

mkdir -p "$outdir"
for apk in "$@"; do
	# shellcheck disable=SC2086
	zstd -q $zstd_args -o "$outdir/$(basename -- "$apk").zst" "$apk"
done

# The signature covers the control stream, so recompressing an apk would not
# break it, but a round-trip proves every asset is readable before it is
# uploaded.
for asset in "$outdir"/*.zst; do
	zstd -qt "$asset"
done

ls -l "$outdir"
asset_count=$(find "$outdir" -maxdepth 1 -name '*.zst' | wc -l)
printf 'collect: %s package(s) signed, %s asset(s) written\n' "$#" "$asset_count"
