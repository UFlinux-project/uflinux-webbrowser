#!/usr/bin/env bash
# Generate headers before sharding. At link time check the restored files as-is.
set -euo pipefail
out=$1
heap=gen/third_party/blink/renderer/platform/heap/heap_buildflags.h
media=gen/media/gpu/buildflags.h
sandbox=gen/sandbox/sandbox_buildflags.h
if [[ $STEP == shared ]]; then
    ninja -C "$out" -f uf-main.ninja -j "$JOBS" "$heap" "$media" "$sandbox"
fi
cp "$out/$heap" "$out/$media" "$out/$sandbox" /control/diagnostics/

require_flag() {
    grep -Eq "^#define BUILDFLAG_INTERNAL_$2\\(\\) +\\(1\\)$" "$out/$1" || {
        echo "Required target flag $2 is disabled or missing in $1" >&2
        exit 1
    }
}
require_flag "$media" USE_VAAPI
require_flag "$media" USE_V4L2_CODEC
require_flag "$sandbox" USE_SECCOMP_BPF
require_flag "$heap" BLINK_HEAP_INSIDE_SHARED_LIBRARY
if [[ $STEP == link ]]; then exit 0; fi

# -fPIC alone cannot override Blink's explicit TLS model. Exercise the
# actual header and target linker without executing a foreign binary.
"$CXX" -std=c++23 -O2 -fPIC -shared -fuse-ld=lld -nostdlib++ -Wl,-z,defs \
    -I. -I"$out/gen" -x c++ - -o /tmp/blink-tls.so <<'CPP'
#include "third_party/blink/renderer/platform/heap/thread_local.h"
constinit thread_local void* heap __attribute__((tls_model(BLINK_HEAP_THREAD_LOCAL_MODEL))) = nullptr;
extern "C" void* get_heap() { return heap; }
CPP
