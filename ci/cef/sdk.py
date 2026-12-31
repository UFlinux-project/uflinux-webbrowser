"""Check the CEF SDK before caching and after every cache restore."""

import json
import re
import sys
from pathlib import Path

from dtlto import backend_flags
from pipeline import NATIVE, sha256
from verify import verify_elf


def triple(arch):
    cpu = "powerpc64le" if arch == "ppc64le" else arch
    return f"{cpu}-alpine-linux-musl"


def validate_gn(args, arch):
    required = {
        "blink_heap_inside_shared_library": "true",
        "use_vaapi": "true",
        "use_v4l2_codec": "true",
        "use_thin_lto": "true",
        "thin_lto_enable_optimizations": "true",
        "chrome_pgo_phase": "2" if arch in NATIVE else "0",
    }
    if arch in NATIVE:
        required["pgo_data_path"] = '"//out/cef.profdata"'
    for name, value in required.items():
        if not re.search(rf"^\s*{name}\s*=\s*{re.escape(value)}\s*$", args, re.MULTILINE):
            raise ValueError(f"Missing GN option {name}={value}")


def validate_link(args, arch, phase):
    required = {"--target=" + triple(arch)}
    if phase == "generate":
        required.add("-fprofile-generate")
    else:
        required.update(
            {
                "-flto=thin",
                "-Wl,--lto-O2",
                "-Wl,-mllvm,-import-instr-limit=30",
                "-fthinlto-distributor=/repo/ci/cef/dtlto.py",
            }
        )
    if phase == "use":
        required.update({"-Wl,--emit-relocs", "-Wl,--no-relax"})
        if arch == "aarch64":
            required.add("-Wl,-init=,-fini=")
    if missing := required.difference(args):
        raise ValueError(f"Missing libcef link options: {sorted(missing)}")
    if any(arg.startswith("-Wl,--lto-O") and arg != "-Wl,--lto-O2" for arg in args):
        raise ValueError("Unexpected libcef ThinLTO level")
    if ("-fprofile-generate" in args) != (phase == "generate"):
        raise ValueError("Unexpected libcef optimization phase")


def validate_optimizations(root, arch):
    phase = "use" if arch in NATIVE else "plain"
    validate_gn((root / "args.gn").read_text(), arch)
    validate_link((root / "link-command").read_text().splitlines(), arch, phase)
    stats = json.loads((root / "dtlto.json").read_text())
    if stats["restored"] <= 0 or stats["pending"] or stats["compiled"]:
        raise ValueError("Incomplete distributed ThinLTO")
    target = triple(arch)
    required = {"-O2", "--target=" + target, *backend_flags(target, phase)}
    if missing := required.difference(stats["args"]):
        raise ValueError(f"Missing ThinLTO backend options: {sorted(missing)}")
    if arch in NATIVE and not re.search(
        r"\b[1-9]\d* out of \d+ functions.*non-empty execution profile",
        (root / "cef-bolt.log").read_text(),
    ):
        raise ValueError("Missing BOLT results")


def validate(root, arch, key):
    dll = root / "Release/libcef.so"
    if not any(lib.startswith("libavcodec.so") for lib in verify_elf(dll, arch)):
        raise ValueError("System FFmpeg missing")
    for name in (
        "Release/chrome_sandbox",
        "Release/v8_context_snapshot.bin",
        "Release/resources.pak",
        "include/uflinux_media_v1.h",
        "include/capi/cef_render_handler_capi.h",
    ):
        if not (root / name).stat().st_size:
            raise ValueError(name)
    validate_optimizations(root, arch)
    return {
        "arch": arch,
        "key": key,
        "dll": sha256(dll),
        "args": sha256(root / "args.gn"),
        "api": sha256(root / "include/capi/cef_render_handler_capi.h"),
    }


if __name__ == "__main__":
    mode, key, arch = sys.argv[1:]
    root = Path("sdk")
    manifest = root / "manifest.json"
    values = validate(root, arch, key)
    if mode == "record":
        manifest.write_text(json.dumps(values, indent=2))
    elif mode != "verify" or values != json.loads(manifest.read_text()):
        raise ValueError("CEF SDK manifest mismatch")
