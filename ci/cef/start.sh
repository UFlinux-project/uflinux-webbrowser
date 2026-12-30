#!/usr/bin/env bash
# Called only after pipeline.py verifies the snapshot against the checkpoint.
set -euo pipefail
control=$RUNNER_TEMP/control
sandbox=$(python3 ci/cef/browser_sandbox.py source)
zstd -dc "$control/toolchain.tar.zst" | docker import - cef-builder:local
rm "$control/toolchain.tar.zst"

# Allow one compiler per core with at least 3.5 GiB per process. Keep the
# smaller pool for memory-intensive LLD and BOLT jobs.
cores=$(nproc)
memory=$(awk '/^MemTotal:/ {print int($2 / (3584 * 1024))}' /proc/meminfo)
jobs=$((cores < memory ? cores : memory))
(( jobs >= 1 )) || jobs=1
(( jobs <= 4 )) || jobs=4
docker run -d ${sandbox:+"$sandbox"} --name builder --shm-size=2g -w /build \
    -v "$PWD:/repo" -v "$control:/control" -v "$RUNNER_TEMP/build:/build" \
    -e ARCH -e repo=/repo -e JOBS="$jobs" cef-builder:local sleep infinity
docker exec builder bash /repo/ci/cef/build.sh inventory
