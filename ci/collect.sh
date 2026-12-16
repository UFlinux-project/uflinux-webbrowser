#!/bin/bash
# Audit abuild outputs without release credentials, then isolate extraction.
set -euo pipefail
mkdir -p artifacts/out distfiles
ci/container.sh run "${1:-x86_64}" -- /work/ci/collect-phase.sh
apk=$(PYTHONPATH=scripts python3 -c 'import apk3;print(apk3.binary())')
docker run --rm --network none -v "$apk:/bin/apk3:ro" -v "$PWD/scripts:/scripts:ro" \
    -v "$PWD/artifacts/in:/in:ro" -v "$PWD/artifacts/out:/out" \
    python:3.13-alpine -B /scripts/pack-release.py
