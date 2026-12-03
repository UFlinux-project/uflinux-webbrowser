#!/usr/bin/env python3
"""Validate APK metadata and retain existing per-target asset names."""
import gzip
import json
from pathlib import Path
import shutil
import sys
import tarfile


def members(package):
    with gzip.GzipFile(fileobj=package) as payload, tarfile.open(
        fileobj=payload, mode="r|", ignore_zeros=True
    ) as apk:
        for member in apk:
            if member.name == ".PKGINFO":
                return dict(
                    line.decode().strip().split(" = ", 1)
                    for line in apk.extractfile(member)
                    if b" = " in line
                )
    raise ValueError(f"{package.name}: missing .PKGINFO")


def main():
    matrix, artifacts, output = sys.argv[1:]
    targets = sorted(row["arch"] for row in json.loads(matrix)["include"])
    output = Path(output)
    output.mkdir(parents=True, exist_ok=True)
    noarch = {"uflinux-webbrowser-ublock", "uflinux-webbrowser-intl"}
    release_version = None
    for target in targets:
        seen = set()
        path = Path(artifacts) / f"apks-{target}" / "apks.tar"
        if not path.is_file():
            raise ValueError(f"{target}: missing APK artifact")
        with tarfile.open(path, mode="r:") as archive:
            for entry in archive:
                if entry.isdir():
                    continue
                if not entry.isfile() or not entry.name.endswith(".apk"):
                    raise ValueError(f"{path}: unexpected member {entry.name}")
                info = members(archive.extractfile(entry))
                name, version, arch = (info[key] for key in ("pkgname", "pkgver", "arch"))
                if name in seen or arch != ("noarch" if name in noarch else target):
                    raise ValueError(f"{path}: unexpected architecture or duplicate package {name} ({arch})")
                if release_version is None:
                    release_version = version
                if version != release_version:
                    raise ValueError(f"{path}: package versions disagree")
                seen.add(name)
                dest = output / f"{name}-{version}.{target}.apk"
                with dest.open("xb") as file:
                    shutil.copyfileobj(archive.extractfile(entry), file)
        required = noarch | {"uflinux-webbrowser", "uflinux-webbrowser-codec-filter"}
        if required - seen:
            raise ValueError(f"{path}: missing packages {sorted(required - seen)}")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, tarfile.TarError) as error:
        sys.exit(f"collect-apks: {error}")
