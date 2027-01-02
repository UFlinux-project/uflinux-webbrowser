"""Repack, verify and install a target candidate inside the build container."""

import os
import shutil
import subprocess
import sys
from pathlib import Path

import apk3
from pipeline import NATIVE, sha256
from verify import LIB, closure


def install(source, arch, directory):
    (key,) = (Path.home() / ".config/abuild").glob("*.rsa")
    target = directory / f"{source.stem}.{arch}.apk"
    tool = apk3.binary()
    apk3.pack(source, target, private=key, apk=tool)
    subprocess.run([tool, "verify", target], check=True)
    fields = apk3.metadata(target)
    if (
        fields["pkgname"] != "uflinux-webbrowser"
        or fields["origin"] != fields["pkgname"]
        or fields["arch"] != arch
        or source.stem != f"{fields['pkgname']}-{fields['pkgver']}"
    ):
        raise ValueError(f"Unexpected APK identity: {fields}")
    preview = os.getenv("UF_PREVIEW") == "1"
    if preview != ("_pre1-r" in fields["pkgver"]):
        raise ValueError("Unexpected preview package version")
    if preview and any(
        name.startswith("so:")
        for field in ("depends", "provides")
        for name in fields.get(field, [])
    ):
        raise ValueError("The private runtime must not participate in system SONAME resolution")
    if not preview and any(
        name.startswith("so:libvulkan.so.1=") for name in fields.get("provides", [])
    ):
        raise ValueError("The browser must use the system Vulkan loader")
    # Install into an empty root so build dependencies cannot hide missing
    # package dependencies. Never execute target scripts in a foreign root.
    root = Path("/target")
    keys = root / "etc/apk/keys"
    keys.mkdir(parents=True)
    for pub in (Path("/usr/share/apk/keys") / arch).glob("*.pub"):
        shutil.copy(pub, keys)
    shutil.copy(key.with_suffix(".rsa.pub"), keys)
    shutil.copy("/etc/apk/repositories", root / "etc/apk")
    subprocess.run(
        [
            tool,
            "--arch",
            arch,
            "--root",
            root,
            "--no-scripts",
            "--initdb",
            "add",
            "--no-cache",
            target,
        ],
        check=True,
    )
    closure(root, arch, preview=preview)
    for name in ("webbrowser", "uflinux-codec-probe", "libcef.so"):
        stage = Path("/build/sdk/Release" if name == "libcef.so" else "/build/program")
        if sha256(stage / name) != sha256(root / LIB / name):
            raise ValueError(f"{name} changed during packaging")
    if arch in NATIVE:
        subprocess.run([tool, "add", target], check=True)


if __name__ == "__main__":
    install(Path(sys.argv[1]), sys.argv[2], Path(sys.argv[3]))
