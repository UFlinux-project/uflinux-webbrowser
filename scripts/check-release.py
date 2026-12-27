"""Stage exactly one APK per target for signing in a clean Actions job."""

import re
from pathlib import Path

import apk3

recipe = Path("aports/uflinux-webbrowser/APKBUILD").read_text()
fields = dict(re.findall(r"^(pkgname|pkgver|pkgrel)=(\S+)$", recipe, re.MULTILINE))
name = fields["pkgname"]
version = f"{fields['pkgver']}-r{fields['pkgrel']}"
for arch in ("x86_64", "aarch64", "ppc64le", "riscv64"):
    (path,) = (Path("candidate") / arch).iterdir()
    if path.name != f"{name}-{version}.{arch}.apk" or path.is_symlink() or not path.is_file():
        raise ValueError(f"Unexpected release file {path}")
    metadata = apk3.metadata(path)
    expected = {"pkgname": name, "origin": name, "pkgver": version, "arch": arch}
    if any(metadata.get(key) != value for key, value in expected.items()):
        raise ValueError(f"Unexpected package identity for {path}")
    path.rename(Path("assets") / path.name)
