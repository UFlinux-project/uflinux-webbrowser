"""Check target ELF headers and resolve DT_NEEDED without executing foreign code."""

import re
import struct
import subprocess as sp
from pathlib import Path

MACHINES = {"x86_64": 62, "aarch64": 183, "ppc64le": 21, "riscv64": 243}
LIB = Path("usr/lib/uflinux-webbrowser")


def check_header(header, arch):
    if header[:6] != b"\x7fELF\x02\x01" or len(header) < 64:
        raise ValueError("Expected little endian ELF64")
    machine = struct.unpack_from("<H", header, 18)[0]
    flags = struct.unpack_from("<I", header, 48)[0]
    if machine != MACHINES[arch]:
        raise ValueError(f"Unexpected e_machine {machine} for {arch}")
    if arch == "ppc64le" and flags & 3 != 2:
        raise ValueError("Expected ELFv2")
    if arch == "riscv64" and flags & 6 != 4:
        raise ValueError("Expected LP64D")


def verify_elf(path, arch):
    with path.open("rb") as f:
        try:
            check_header(f.read(64), arch)
        except ValueError as ex:
            raise ValueError(f"{path}: {ex}") from ex
    info = sp.check_output(["readelf", "-Wld", path], text=True)
    loader = re.search(r"Requesting program interpreter: (.*?)\]", info)
    musl = "powerpc64le" if arch == "ppc64le" else arch
    if loader and loader[1] != f"/lib/ld-musl-{musl}.so.1":
        raise ValueError(f"Unexpected interpreter in {path}: {loader[1]}")
    return re.findall(r"\(NEEDED\).*?\[(.*?)\]", info)


def resolve(root, path):
    # Some Alpine libraries use absolute symlinks. Interpret them in the target.
    for _ in range(32):
        if not path.is_symlink():
            path = path.resolve()
            if not path.is_relative_to(root):
                raise ValueError(f"Dependency outside target root: {path}")
            return path if path.is_file() else None
        link = path.readlink()
        path = root / link.relative_to("/") if link.is_absolute() else path.parent / link
    raise ValueError(f"Symlink loop: {path}")


def closure(root, arch):
    directory = root / LIB
    if not (directory / "chrome-sandbox").stat().st_mode & 0o4000:
        raise ValueError("Missing setuid sandbox")
    binaries = ["webbrowser", "uflinux-codec-probe", "libcef.so", "chrome-sandbox"]
    todo = [directory / name for name in binaries] + list(directory.glob("*.so*"))
    visited = set()
    while todo:
        path = todo.pop()
        if path in visited:
            continue
        visited.add(path)
        for soname in verify_elf(path, arch):
            for base in (directory, root / "lib", root / "usr/lib"):
                dep = resolve(root, base / soname)
                if dep:
                    todo.append(dep)
                    break
            else:
                raise ValueError(f"Unresolved {soname} needed by {path}")
    print(f"Verified {len(visited)} ELF files for {arch}")
