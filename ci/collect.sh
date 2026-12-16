#!/bin/bash
# Audit abuild outputs without release credentials, then isolate extraction.
set -euo pipefail
mkdir -p artifacts/out distfiles
ci/container.sh run "${1:-x86_64}" -- /work/ci/collect-phase.sh
apk=$(PYTHONPATH=scripts python3 -c 'import apk3;print(apk3.binary())')
docker run --rm --network none -v "$apk:/bin/apk3:ro" -v "$PWD/scripts:/scripts:ro" \
    -v "$PWD/artifacts/in:/in:ro" -v "$PWD/artifacts/out:/out" \
    python:3.13-alpine@sha256:8451adc2cf05f2fb0c76ef80e3a9f9b6866b1d20137f6d39e9dc955c41cb7f56 python3 -B /scripts/pack-release.py
