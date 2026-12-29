"""Audit generated Ninja commands before paying for the Chromium build."""

import json
import os
import sys
from pathlib import Path

phase = os.environ["UF_PHASE"]
required = ["media/gpu/vaapi/", "media/gpu/v4l2/"]
# Check the objects going into libcef, excluding host and snapshot tools.
shared_objects = {
    "third_party/blink/renderer/platform/heap/thread_state_storage.cc": ["-fPIC"],
    "v8/src/execution/isolate.cc": ["-fPIC", "-DV8_TLS_USED_IN_LIBRARY"],
}
if os.environ["ARCH"] == "ppc64le":
    shared_objects["third_party/skia/src/opts/SkOpts_vsx.cpp"] = [
        "-fPIC",
        "-flto=thin",
        "-mcpu=power8",
        "-mtune=power8",
        "-faltivec-src-compat=mixed",
    ]
if phase == "generate":
    required += ["-fprofile-generate"]
else:
    required += [
        "-flto=thin",
        "-fsplit-lto-unit",
        "-fwhole-program-vtables",
        "-import-instr-limit=30",
        "-fthinlto-distributor=/repo/ci/cef/dtlto.py",
        "--lto-O2",
    ]
if phase == "use":
    required += ["-fprofile-use=", "cef.profdata", "--emit-relocs", "--no-relax"]
riscv = os.environ["ARCH"] == "riscv64"
if riscv:
    required += [
        "third_party/dawn/src/dawn/native/vulkan/",
        "third_party/angle/src/libANGLE/renderer/vulkan/",
    ]
found = {}
for line in sys.stdin:
    if "allocator_shim_default_dispatch_to_glibc.cc" in line:
        raise SystemExit("The glibc allocator shim cannot link against musl")
    if riscv and "swiftshader/src/Reactor/LLVMJIT.cpp" in line:
        raise SystemExit("RISC-V SwiftShader requires an unavailable LLVM JITLink backend")
    for source, flags in shared_objects.items():
        if f" -c ../../{source} -o obj/" in line:
            for flag in flags:
                if f" {flag} " not in line:
                    raise SystemExit(f"Missing shared-library option {flag} for {source}")
            found[source] = flags
    for marker in required:
        if marker not in found and marker in line:
            start = max(line.index(marker) - 100, 0)
            found[marker] = line[start : start + 250]
Path("/control/diagnostics/commands.json").write_text(json.dumps(found, indent=2))
if missing := (set(required) | shared_objects.keys()) - found.keys():
    raise SystemExit(f"Missing target options or decoders: {missing}")
