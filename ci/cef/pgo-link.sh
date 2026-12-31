#!/usr/bin/env bash
# Only the phase 1 link needs the external-pump profiling changes. The
# generation objects are also the last reusable checkpoint before this step.
set -euo pipefail
export PATH="/usr/lib/llvm23/bin:$PATH"
cd /build/src
out=out/bld
grep -qx 'chrome_pgo_phase = 1' "$out/args.gn"
patch --batch --fuzz=0 -p1 < /repo/patches/cef-pgo-shutdown.patch

# Replay the three original GN commands without re-running generators or
# changing the saved response file. All dependencies were built by Ninja.
cd "$out"
for object in obj/cef/libcef_static/main_runner.o \
              obj/chrome/browser/lifetime/impl/browser_shutdown.o \
              obj/content/common/common/profiling_utils.o; do
    test -s "$object"
    grep -Fq "$object" uf-link.rsp
    command=$(ninja -f uf-main.ninja -t commands "$object" | tail -n 1)
    [[ $command == *" -fprofile-generate "* && $command == *" -o $object" ]] || {
        echo "Unexpected training compiler command for $object" >&2
        exit 1
    }
    echo "Rebuilding $object for CEF training"
    rm "$object"
    bash -ec "$command"
    test -s "$object"
done
