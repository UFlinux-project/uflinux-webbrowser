"""Match Chromium's POWER libvpx dispatch to its configured implementations."""

import os
import re
import shlex
import subprocess as sp
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path


CONFIG = Path("third_party/libvpx/source/config/linux/ppc64")
ARCHIVE = Path("obj/third_party/libvpx/libvpx.a")


def dispatch(text):
    # Chromium 160 configured libvpx without VSX and ships only the C
    # implementations in its POWER GN target. The generated aliases disagree.
    def select(match):
        name = match[1]
        if f"{name}_c(" not in text:
            raise ValueError(f"No portable libvpx implementation for {name}")
        return f"#define {name} {name}_c"

    result, count = re.subn(r"^#define (\w+) \1_vsx$", select, text, flags=re.MULTILINE)
    if not count or re.search(r"^#define .*_vsx\b", result, re.MULTILINE):
        raise ValueError("Unexpected POWER libvpx dispatch")
    return result


def prepare():
    if "#define HAVE_VSX 0" not in (CONFIG / "vpx_config.h").read_text().splitlines():
        raise ValueError("Review updated POWER libvpx configuration")
    for name in ("vp9_rtcd.h", "vpx_dsp_rtcd.h"):
        path = CONFIG / name
        path.write_text(dispatch(path.read_text()))


def verify(out):
    symbols = sp.check_output(["llvm-nm", ARCHIVE], cwd=out, text=True)
    needed = set(re.findall(r" U ((?:vpx|vp[89])_\w+)\b", symbols))
    defined = set(re.findall(r" [BCDRSTVW] ((?:vpx|vp[89])_\w+)\b", symbols))
    if any(name.endswith("_vsx") for name in needed):
        return False
    if not needed or needed - defined:
        raise ValueError(f"Unresolved libvpx functions: {sorted(needed - defined)}")
    return True


def link():
    out = Path("out/bld")
    if str(ARCHIVE) not in (out / "uf-link.rsp").read_text().split():
        raise ValueError("Missing libvpx archive")
    if verify(out):
        return
    # A frozen graph uses an unindexed thin archive. Its entries refer
    # directly to the object files, so only those need to be recompiled.
    prepare()
    with (out / ARCHIVE).open("rb") as f:
        if f.read(8) != b"!<thin>\n":
            raise ValueError("Expected thin libvpx archive")
    members = sp.check_output(["llvm-ar", "t", ARCHIVE], cwd=out, text=True).splitlines()
    commands = sp.check_output(["ninja", "-f", "uf-main.ninja", "-t", "commands", ARCHIVE], cwd=out)
    compile_args = {}
    for line in commands.splitlines():
        if b" -c ../../third_party/libvpx/" not in line:
            continue
        args = shlex.split(line.decode())
        if args[-2] == "-o" and "-flto=thin" in args:
            compile_args[args[-1]] = args
    if not members or set(members) != compile_args.keys():
        raise ValueError("Incomplete POWER libvpx compile commands")
    print(f"Rebuilding {len(members)} POWER libvpx modules with configured dispatch", flush=True)
    with ThreadPoolExecutor(min(int(os.environ["JOBS"]), 3)) as pool:
        list(pool.map(lambda name: sp.run(compile_args[name], cwd=out, check=True), members))
    if not verify(out):
        raise ValueError("POWER libvpx still references unconfigured VSX code")
    Path("/build/vpx-recompiled").touch()


if __name__ == "__main__":
    if os.environ["ARCH"] != "ppc64le":
        raise ValueError("POWER target required")
    os.environ["PATH"] = "/usr/lib/llvm23/bin:" + os.environ["PATH"]
    os.chdir("/build/src")
    {"prepare": prepare, "link": link}[sys.argv[1]]()
