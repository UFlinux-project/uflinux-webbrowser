#!/usr/bin/env bash
# Host-only setup. Never pass the Actions credential to the Alpine container.
set -euo pipefail
DEADLINE=$(($(date +%s) + 285 * 60))
export DEADLINE
sandbox=$(python3 ci/cef/browser_sandbox.py source)
control=$RUNNER_TEMP/control
mkdir -p "$RUNNER_TEMP/build" "$control/diagnostics"
vmstat -w -t 60 >"$control/diagnostics/usage" &
monitor=$!
cleanup() {
    kill "$monitor" 2>/dev/null || true
    {
        df -h "$RUNNER_TEMP"
        free -h
        docker stats --no-stream || true
        docker exec builder cat /sys/fs/cgroup/memory.{peak,events} || true
    } | tee "$control/diagnostics/resources"
    docker rm -f builder || true
}
trap cleanup EXIT

sudo rm -rf /usr/local/lib/android /usr/share/dotnet /opt/ghc \
    /usr/local/share/powershell /opt/hostedtoolcache/CodeQL /usr/local/.ghcup \
    /usr/local/share/boost /usr/share/swift /opt/az /opt/google/chrome
sudo apt-get update -qq
sudo apt-get install -y --no-install-recommends libarchive-tools procps
available=$(df -BG --output=avail "$RUNNER_TEMP" | tail -1 | tr -dc 0-9)
swap=$((available > 65 ? 16 : 8))
sudo fallocate -l "${swap}G" "$RUNNER_TEMP/swap"
sudo chmod 600 "$RUNNER_TEMP/swap"
sudo mkswap "$RUNNER_TEMP/swap"
sudo swapon "$RUNNER_TEMP/swap"
df -h "$RUNNER_TEMP"
free -h

# Allow one compiler per core with at least 3.5 GiB per process. Keep the
# smaller pool for memory-intensive LLD and BOLT jobs.
cores=$(nproc)
memory=$(awk '/^MemTotal:/ {print int($2 / (3584 * 1024))}' /proc/meminfo)
jobs=$((cores < memory ? cores : memory))
(( jobs >= 1 )) || jobs=1
(( jobs <= 4 )) || jobs=4
docker run -d ${sandbox:+"$sandbox"} --name builder --shm-size=2g -w /build \
    -v "$PWD:/repo" -v "$control:/control" -v "$RUNNER_TEMP/build:/build" \
    -e ARCH -e repo=/repo -e JOBS="$jobs" alpine:3.25.0 sleep infinity
docker exec builder sh -ec '
    apk add --no-cache alpine-sdk bash curl tar xz patch python3 git
    bash /repo/ci/cef/build.sh setup
'
python3 ci/cef/pipeline.py
if [[ -f $control/layer.tar.zst ]]; then
    mkdir "$control/packages"
    mv "$control"/{layer.tar.zst,sha256} "$control/packages/"
fi
