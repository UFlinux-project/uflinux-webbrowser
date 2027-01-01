"""Supply Chromium 160's portable XNNPACK kernels to the POWER8 build."""

import os
import re
import shlex
import subprocess as sp
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path


GN = Path("third_party/xnnpack/BUILD.gn")
OBJ = "obj/third_party/xnnpack"


def portable_groups(gn):
    # The generator puts scalar kernels and common operators in baseline
    # groups. RVV has separate arch=... groups with ISA-specific cflags.
    groups = {}
    for name, body in re.findall(r'    source_set\("([^"]+_riscv64)"\) \{(.*?)\n    }', gn, re.S):
        if "cflags = []" not in body or "arch=" in name:
            raise ValueError(f"Unexpected XNNPACK target flags for {name}")
        groups[name] = re.findall(r'"(src/src/[^"]+\.(?:c|cc))"', body)
    if not {"configs_riscv64", "enums_riscv64", "operators_riscv64"} <= groups.keys():
        raise ValueError("Missing portable XNNPACK groups")
    if not all(groups.values()):
        raise ValueError("Empty XNNPACK source group")
    return groups


def prepare(gn, groups):
    # Reuse the generated source sets, including their private configs.
    fallback = "} else {\n  xnnpack_deps = []"
    targets = '\nif (current_cpu == "riscv64") {'
    if gn.count(fallback) != 1 or gn.count(targets) != 1:
        raise ValueError("Unexpected XNNPACK GN layout")
    deps = "".join(f'      ":{name}",\n' for name in groups)
    power = '\n  if (current_cpu == "ppc64" && build_with_chromium) {\n'
    power += "    xnnpack_deps += [\n" + deps + "    ]\n  }"
    return gn.replace(fallback, fallback + power).replace(
        targets, '\nif (current_cpu == "riscv64" || current_cpu == "ppc64") {'
    )


def template(source):
    target = f"{OBJ}/xnnpack/{Path(source).stem}.o"
    commands = sp.check_output(["ninja", "-f", "uf-main.ninja", "-t", "commands", target])
    args = shlex.split(commands.splitlines()[-1].decode())
    expected = ["-c", f"../../third_party/xnnpack/src/src/{source}", "-o", target]
    if args[-4:] != expected or "-flto=thin" not in args or not Path(target).stat().st_size:
        raise ValueError(f"Unexpected XNNPACK compile command for {target}")
    return args


def link(groups):
    # An old checkpoint has a frozen graph without any of the scalar groups.
    # Replay the core target's C/C++ commands with the same GN configs and
    # unique output paths (some of the sources have identical basenames).
    os.chdir("out/bld")
    rsp = Path("uf-link.rsp")
    inputs = rsp.read_text().split()
    if f"{OBJ}/xnnpack/subgraph.o" not in inputs:
        raise ValueError("Missing XNNPACK core")
    present = {p.split("/")[-2] for p in inputs if p.startswith(OBJ + "/")}
    if groups.keys() <= present:
        return
    if groups.keys() & present:
        raise ValueError("Partial XNNPACK graph")
    templates = {".c": template("subgraph.c"), ".cc": template("pack-lh.cc")}
    sources = sorted({src for files in groups.values() for src in files})
    extra = Path(OBJ) / "power-extra"
    extra.mkdir()

    def compile_one(item):
        index, source = item
        args = templates[Path(source).suffix].copy()
        dest = str(extra / f"{index}.o")
        args[args.index("-MF") + 1] = dest + ".d"
        args[-3] = f"../../third_party/xnnpack/{source}"
        args[-1] = dest
        sp.run(args, check=True)
        return dest

    print(f"Adding {len(sources)} portable XNNPACK sources to the POWER checkpoint", flush=True)
    with ThreadPoolExecutor(min(int(os.environ["JOBS"]), 3)) as pool:
        objects = list(pool.map(compile_one, enumerate(sources)))
    with rsp.open("a") as f:
        f.write(" " + " ".join(objects) + "\n")


if __name__ == "__main__":
    if os.environ["ARCH"] != "ppc64le":
        raise ValueError("POWER target required")
    os.environ["PATH"] = "/usr/lib/llvm23/bin:" + os.environ["PATH"]
    os.chdir("/build/src")
    text = GN.read_text()
    groups = portable_groups(text)
    if sys.argv[1] == "prepare":
        GN.write_text(prepare(text, groups))
    elif sys.argv[1] == "link":
        link(groups)
    else:
        raise ValueError("Expected prepare or link")
