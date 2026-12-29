"""Stage exactly one APK per selected target for signing in a clean Actions job."""

import argparse
import re
from pathlib import Path

import apk3

NATIVE = ("x86_64", "aarch64")
ALL = (*NATIVE, "ppc64le", "riscv64")


def stage(mode):
    recipe = Path("aports/uflinux-webbrowser/APKBUILD").read_text()
    fields = dict(re.findall(r"^(pkgname|pkgver|pkgrel)=(\S+)$", recipe, re.MULTILINE))
    name = fields["pkgname"]
    suffix = "_pre1" if mode == "preview" else ""
    version = f"{fields['pkgver']}{suffix}-r{fields['pkgrel']}"
    targets = ALL if mode == "all" else NATIVE
    if {p.name for p in Path("candidate").iterdir()} != set(targets):
        raise ValueError(f"Expected exactly {targets}")
    for arch in targets:
        (path,) = (Path("candidate") / arch).iterdir()
        if path.name != f"{name}-{version}.{arch}.apk" or path.is_symlink() or not path.is_file():
            raise ValueError(f"Unexpected release file {path}")
        metadata = apk3.metadata(path)
        expected = {"pkgname": name, "origin": name, "pkgver": version, "arch": arch}
        if any(metadata.get(key) != value for key, value in expected.items()):
            raise ValueError(f"Unexpected package identity for {path}")
        path.rename(Path("assets") / path.name)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mode", choices=("all", "native", "preview"), default="all")
    stage(parser.parse_args().mode)
