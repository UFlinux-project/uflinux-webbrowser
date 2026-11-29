#!/usr/bin/env bash
# Host-side wrapper: sign, verify and compress the finished .apk files by
# running ci/collect-phase.sh inside the Alpine builder image.
#
# Usage: ci/collect.sh [arch]     # arch only selects the builder image
#
# Expects the .apk files in $PWD/artifacts/in and writes the .apk.zst release
# assets to $PWD/artifacts/out. The signing key comes from
# UFLINUX_APK_SIGNING_KEY (PEM text) or UFLINUX_APK_SIGNING_KEY_FILE (path);
# see scripts/sign-apk.sh.
#
# The signing happens in the container because apk-tools and abuild are not
# packaged for Ubuntu, which is what the runner itself runs. /work and
# /artifacts are bind mounts, so the signed packages and the assets land back on
# the host.

set -eu

scriptdir=$(cd -- "$(dirname -- "$0")" && pwd)
arch=${1:-x86_64}

indir=$PWD/artifacts/in
[ -d "$indir" ] || {
	echo "collect: $indir does not exist (unpack the apks artifacts there first)" >&2
	exit 1
}
mkdir -p "$PWD/artifacts/out" "$PWD/distfiles"

# The container runs unprivileged and cannot read arbitrary host paths, so a key
# given as a file has its directory bind-mounted; a key given as PEM text is
# passed through as an environment variable. EXTRA_MOUNTS is a colon-separated
# list of host:dest pairs (see ci/container.sh), so paths may not contain a
# colon.
env_args=()
key_file=${UFLINUX_APK_SIGNING_KEY_FILE:-}
if [ -n "$key_file" ]; then
	[ -f "$key_file" ] || {
		echo "collect: UFLINUX_APK_SIGNING_KEY_FILE=$key_file is not a file" >&2
		exit 1
	}
	key_file=$(readlink -f -- "$key_file")
	case $key_file in
	*[$' \t']* | *:*)
		echo "collect: key path must contain no whitespace or colons (got $key_file)" >&2
		exit 1
		;;
	esac
	key_dir=$(dirname -- "$key_file")
	export EXTRA_MOUNTS=${EXTRA_MOUNTS:+$EXTRA_MOUNTS:}$key_dir:/signing-key
	env_args+=(--env "UFLINUX_APK_SIGNING_KEY_FILE=/signing-key/$(basename -- "$key_file")")
else
	[ -n "${UFLINUX_APK_SIGNING_KEY:-}" ] || {
		echo "collect: set UFLINUX_APK_SIGNING_KEY or UFLINUX_APK_SIGNING_KEY_FILE" >&2
		exit 1
	}
	env_args+=(--env "UFLINUX_APK_SIGNING_KEY=$UFLINUX_APK_SIGNING_KEY")
fi

# ZSTD_ARGS contains spaces, and a quoted ${VAR:+...} expansion stays one word,
# so pass it as its own --env pair.
[ -z "${ZSTD_ARGS:-}" ] || env_args+=(--env "ZSTD_ARGS=$ZSTD_ARGS")
exec "$scriptdir/container.sh" run "$arch" \
	"${env_args[@]}" \
	--env "APKS_IN=/artifacts/in" \
	--env "ASSETS_OUT=/artifacts/out" \
	--env "KEYS_DIR=/tmp/apk-keys" \
	-- /work/ci/collect-phase.sh
