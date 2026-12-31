"""Audit generated Ninja commands before paying for the Chromium build."""

import json
import os
import shlex
import sys
from pathlib import Path

from sdk import triple, validate_link

phase = os.environ["UF_PHASE"]
arch = os.environ["ARCH"]
required = ["media/gpu/vaapi/", "media/gpu/v4l2/"]
# Check the objects going into libcef, excluding host and snapshot tools.
shared_objects = {
    "cef/libcef/browser/context.cc": ["-fPIC"],
    "third_party/blink/renderer/platform/heap/thread_state_storage.cc": ["-fPIC"],
    "v8/src/execution/isolate.cc": ["-fPIC", "-DV8_TLS_USED_IN_LIBRARY"],
}
if arch == "ppc64le":
    shared_objects["third_party/skia/src/opts/SkOpts_vsx.cpp"] = [
        "-fPIC",
        "-mcpu=power8",
        "-mtune=power8",
        "-faltivec-src-compat=mixed",
    ]
options = ["--target=" + triple(arch)]
if phase == "generate":
    options.append("-fprofile-generate")
else:
    options += ["-flto=thin", "-fsplit-lto-unit", "-fwhole-program-vtables"]
if phase == "use":
    options.append("-fprofile-use=../cef.profdata")
riscv = arch == "riscv64"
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
    if "/repo/ci/cef/link.sh " in line and "libcef.so.rsp" in line:
        args = shlex.split(line.split("/repo/ci/cef/link.sh ", 1)[1])
        validate_link(args, arch, phase)
        found["libcef.so"] = [arg for arg in args if arg.startswith("-")]
    for source, flags in shared_objects.items():
        if f" -c ../../{source} -o obj/" in line:
            for flag in flags + options:
                if f" {flag} " not in line:
                    raise SystemExit(f"Missing shared-library option {flag} for {source}")
            profiles = [
                arg for arg in line.split() if arg.startswith(("-fprofile-generate", "-fprofile-use"))
            ]
            if any(arg not in options for arg in profiles):
                raise SystemExit(f"Unexpected profile for {source}: {profiles}")
            if " -O0 " in line or (phase != "generate" and " -fno-lto " in line):
                raise SystemExit(f"Optimizations disabled for {source}")
            found[source] = flags + options
    for marker in required:
        if marker not in found and marker in line:
            start = max(line.index(marker) - 100, 0)
            found[marker] = line[start : start + 250]
Path("/control/diagnostics/commands.json").write_text(json.dumps(found, indent=2))
if missing := (set(required) | shared_objects.keys() | {"libcef.so"}) - found.keys():
    raise SystemExit(f"Missing target options or decoders: {missing}")
