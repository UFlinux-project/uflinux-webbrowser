#!/usr/bin/env bash
# Resolve Alpine once per target, before either native setup worker starts.
set -euo pipefail
image=$RUNNER_TEMP/toolchain.tar.zst
trap 'docker rm -f toolchain >/dev/null || true' EXIT
# Export only the container filesystem. The checkout and scratch directory
# are mounts and no Actions credentials are passed into the container.
docker run --name toolchain -w /build -v "$PWD:/repo:ro" --tmpfs /build \
    -e ARCH -e repo=/repo alpine:3.25.0 sh -ec '
    apk add --no-cache alpine-sdk bash curl tar xz patch python3 git
    bash /repo/ci/cef/deps.sh
'
docker export toolchain | zstd -T2 -3 -o "$image"
echo "sha256=$(sha256sum "$image" | cut -d' ' -f1)" >>"$GITHUB_OUTPUT"
