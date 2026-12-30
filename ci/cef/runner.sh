#!/usr/bin/env bash
# Host-only setup. Never pass the Actions credential to the Alpine container.
set -euo pipefail
DEADLINE=$(($(date +%s) + 285 * 60))
export DEADLINE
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
sudo apt-get install -y --no-install-recommends libarchive-tools procps zstd
available=$(df -BG --output=avail "$RUNNER_TEMP" | tail -1 | tr -dc 0-9)
swap=$((available > 65 ? 16 : 8))
sudo fallocate -l "${swap}G" "$RUNNER_TEMP/swap"
sudo chmod 600 "$RUNNER_TEMP/swap"
sudo mkswap "$RUNNER_TEMP/swap"
sudo swapon "$RUNNER_TEMP/swap"
df -h "$RUNNER_TEMP"
free -h

python3 ci/cef/pipeline.py
if [[ -f $control/layer.tar.zst ]]; then
    mkdir "$control/packages"
    mv "$control"/{layer.tar.zst,sha256} "$control/packages/"
fi
