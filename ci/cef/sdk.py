"""Check the CEF SDK before caching and after every cache restore."""

import json
import re
import sys
from pathlib import Path

from pipeline import NATIVE, sha256
from verify import verify_elf


def validate_gn(args, arch):
    required = {
        "blink_heap_inside_shared_library": "true",
        "use_vaapi": "true",
        "use_v4l2_codec": "true",
        "use_thin_lto": "true",
        "chrome_pgo_phase": "2" if arch in NATIVE else "0",
    }
    for name, value in required.items():
        if not re.search(rf"^\s*{name}\s*=\s*{value}\s*$", args, re.MULTILINE):
            raise ValueError(f"Missing GN option {name}={value}")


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
    validate_gn((root / "args.gn").read_text(), arch)
    stats = json.loads((root / "dtlto.json").read_text())
    if stats["restored"] <= 0 or stats["pending"] or stats["compiled"]:
        raise ValueError("Incomplete distributed ThinLTO")
    link = (root / "link-command").read_text()
    if "-Wl,--lto-O2" not in link or "-fthinlto-distributor=" not in link:
        raise ValueError("Unexpected CEF linker options")
    if arch in NATIVE and "non-empty execution profile" not in (root / "cef-bolt.log").read_text():
        raise ValueError("Missing BOLT results")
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
