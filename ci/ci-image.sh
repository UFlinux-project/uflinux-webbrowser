#!/usr/bin/env bash
#
# ci-image.sh — make sure the builder image for ARCH exists on the runner.
#
# GitHub Actions has no container-image layer cache, so the image is stored in
# actions/cache as an OCI archive keyed on the image tag (which itself is the
# sha256 of ci/Containerfile). The archive path is agreed with the workflow:
#
#   IMAGE_CACHE  file the archive is loaded from / saved to
#
# If IMAGE_CACHE exists the image is loaded from it; otherwise the image is
# built and written there, and the workflow's cache-save step uploads it. A
# rebuild therefore costs one job per Containerfile revision, not one per job.

set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)

arch=${1:-}
[ -n "$arch" ] || {
	echo "ci-image.sh: usage: ci-image.sh ARCH" >&2
	exit 2
}

cache=${IMAGE_CACHE:-$root/.image-cache.tar}
tag=$(bash "$root/ci/container.sh" name "$arch")

if [ -f "$cache" ]; then
	echo "ci-image.sh: loading $tag from $cache"
	if bash "$root/ci/container.sh" load "$arch" "$cache"; then
		exit 0
	fi
	echo "ci-image.sh: cached image unusable, rebuilding" >&2
fi

echo "ci-image.sh: building $tag"
mkdir -p "$(dirname "$cache")"
bash "$root/ci/container.sh" build "$arch" >/dev/null
bash "$root/ci/container.sh" save "$arch" "$cache"
