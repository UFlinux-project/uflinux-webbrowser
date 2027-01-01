"""Check target ELF headers and resolve DT_NEEDED without executing foreign code."""

import posixpath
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


def elf_info(path, arch, interpreter=None):
    with path.open("rb") as f:
        try:
            check_header(f.read(64), arch)
        except ValueError as ex:
            raise ValueError(f"{path}: {ex}") from ex
    info = sp.check_output(["readelf", "-Wld", path], text=True)
    loader = re.search(r"Requesting program interpreter: (.*?)\]", info)
    musl = "powerpc64le" if arch == "ppc64le" else arch
    if interpreter is not None and (not loader or loader[1] != interpreter):
        raise ValueError(f"Expected interpreter {interpreter} in {path}")
    if interpreter is None and loader and loader[1] != f"/lib/ld-musl-{musl}.so.1":
        raise ValueError(f"Unexpected interpreter in {path}: {loader[1]}")
    needed = re.findall(r"\(NEEDED\).*?\[(.*?)\]", info)
    paths = dict(re.findall(r"\((RUNPATH|RPATH)\).*?\[(.*?)\]", info))
    return needed, paths.get("RUNPATH", paths.get("RPATH", ""))


def verify_elf(path, arch, interpreter=None):
    return elf_info(path, arch, interpreter)[0]


def runpaths(root, path, value):
    """Resolve this object's ELF search directories inside the installed root."""
    origin = "/" + str(path.parent.relative_to(root))
    for entry in value.split(":"):
        entry = entry.replace("${ORIGIN}", origin).replace("$ORIGIN", origin)
        if not entry.startswith("/") or "$" in entry:
            continue
        # Normalize .. in the target namespace, before prefixing the host path.
        yield root / posixpath.normpath(entry).lstrip("/")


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


def closure(root, arch, preview=False):
    directory = root / LIB
    sandbox = (directory / "chrome-sandbox").stat()
    if sandbox.st_uid != 0 or sandbox.st_mode & 0o4777 != 0o4755:
        raise ValueError("Missing setuid sandbox")
    binaries = ["webbrowser", "uflinux-codec-probe", "libcef.so", "chrome-sandbox"]
    todo = [directory / name for name in binaries] + list(directory.glob("*.so*"))
    search = (directory, root / "lib", root / "usr/lib")
    interpreter = None
    if preview:
        runtime = directory / "runtime"
        search = (runtime, directory)
        loader = {"x86_64": "ld-linux-x86-64.so.2", "aarch64": "ld-linux-aarch64.so.1"}[arch]
        interpreter = f"/{LIB}/runtime/{loader}"
        if not (runtime / loader).is_file():
            raise ValueError(f"Missing private loader {loader}")
        todo.extend(runtime.glob("*.so*"))
    visited = set()
    while todo:
        path = todo.pop()
        if path in visited:
            continue
        visited.add(path)
        expected = (
            interpreter
            if path.name in ("webbrowser", "uflinux-codec-probe", "chrome-sandbox")
            else None
        )
        if preview and path == runtime / "libc.so.6":
            # glibc is also executable as a version reporter. We only load it as a DSO.
            expected = (
                "/lib64/ld-linux-x86-64.so.2" if arch == "x86_64" else "/lib/ld-linux-aarch64.so.1"
            )
        needed, runpath = elf_info(path, arch, expected)
        # Alpine libraries such as libpulse carry their own private RUNPATH.
        # A preview must remain self-contained in its bundled runtime.
        locations = search if preview else (*runpaths(root, path, runpath), *search)
        for soname in needed:
            for base in locations:
                dep = resolve(root, base / soname)
                if dep:
                    todo.append(dep)
                    break
            else:
                raise ValueError(f"Unresolved {soname} needed by {path}")
    print(f"Verified {len(visited)} ELF files for {arch}")
