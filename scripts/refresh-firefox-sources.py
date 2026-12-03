#!/usr/bin/env python3
"""Pin the Mozilla ESR archive and its matching PPC64LE release assets."""

import argparse
from datetime import datetime, timezone
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[1]
LOCK = ROOT / "config/sources.lock.json"
RECIPE = ROOT / "aports/uflinux-webbrowser/APKBUILD"
SERIES = "ppc64-series.ppc64le-system-nss"
PPC_RELEASES = "https://github.com/runlevel5/firefox-ppc64/releases/download"
PATCH_NAME = re.compile(r"ppc64-[A-Za-z0-9][A-Za-z0-9._-]*\.patch")


class SeriesUnavailable(Exception):
    pass


def download(url, target, series=False):
    result = subprocess.run(
        ["curl", "--fail", "--silent", "--show-error", "--location", "--retry", "2",
         "--max-time", "90", "--output", str(target), "--write-out", "%{http_code}", url],
        capture_output=True, text=True,
    )
    if series and result.returncode == 22 and result.stdout == "404":
        raise SeriesUnavailable(f"PPC64LE system-NSS patch series is pending at {url}")
    if result.returncode:
        raise ValueError(f"{url}: {result.stderr.strip()}")


def firefox_sources(version, scratch):
    esr = f"{version}esr"
    release = f"{PPC_RELEASES}/FIREFOX_{version.replace('.', '_')}esr_RELEASE_PPC64"
    series = scratch / SERIES
    download(f"{release}/{SERIES}", series, series=True)
    names = series.read_bytes().decode("ascii").removesuffix("\n").split("\n")
    if not names or len(set(names)) != len(names) or not all(PATCH_NAME.fullmatch(n) for n in names):
        raise ValueError(f"{release}: invalid PPC64LE system-NSS patch manifest")

    sources = {}
    for asset in [SERIES, *names]:
        url = f"{release}/{asset}"
        local = scratch / asset
        if asset != SERIES:
            download(url, local)
        sources[f"ppc64le-{asset}"] = {
            "name": f"firefox-{esr}-{asset}",
            "url": url,
            "sha512": hashlib.sha512(local.read_bytes()).hexdigest(),
        }

    mozilla = f"https://archive.mozilla.org/pub/firefox/releases/{esr}"
    archive = f"firefox-{esr}.source.tar.xz"
    checksums = scratch / "SHA512SUMS"
    download(f"{mozilla}/SHA512SUMS", checksums)
    digest = re.search(
        rf"(?m)^([a-f0-9]{{128}})\s+\*?source/{re.escape(archive)}$", checksums.read_text()
    )
    if digest is None:
        raise ValueError(f"Mozilla's SHA512SUMS has no digest for {archive}")
    firefox = {
        "version": version,
        "channel": "esr",
        "name": archive,
        "url": f"{mozilla}/source/{archive}",
        "sha512": digest[1],
        "checksum_source": f"{mozilla}/SHA512SUMS",
    }
    return firefox, sources


def update_recipe(text, version, previous_version, sources, old_names):
    # abuild pairs source and sha512sums by position. Replace both groups in
    # place, preserving the order of every unrelated source and checksum.
    def replace_group(block, render, filename):
        lines = block.splitlines(keepends=True)
        indexes = [i for i, line in enumerate(lines) if filename(line) in old_names]
        if len(indexes) != len(old_names):
            raise ValueError("the APKBUILD does not contain the complete current Firefox source group")
        first = indexes[0]
        return "".join(lines[:first] + [render(entry) for entry in sources]
                       + [line for line in lines[first:] if filename(line) not in old_names])

    text, source_count = re.subn(
        r'(?ms)(^source="\n)(.*?)(^[ \t]*"$)',
        lambda match: match[1] + replace_group(
            match[2], lambda entry: f'\t{entry["name"]}::{entry["url"]}\n',
            lambda line: line.strip().split("::")[0].rsplit("/", 1)[-1],
        ) + match[3],
        text,
    )
    text, checksum_count = re.subn(
        r'(?ms)(^sha512sums="\n)(.*?)(^[ \t]*"$)',
        lambda match: match[1] + replace_group(
            match[2], lambda entry: f'{entry["sha512"]}  {entry["name"]}\n',
            lambda line: line.strip().rpartition(" ")[2],
        ) + match[3],
        text,
    )
    if source_count != 1 or checksum_count != 1:
        raise ValueError("the APKBUILD needs one source block and one sha512sums block")
    if version != previous_version:
        text = re.sub(r"(?m)^pkgver=.*$", f"pkgver={version}", text)
        text = re.sub(r"(?m)^pkgrel=.*$", "pkgrel=0", text)
        date = datetime.now(timezone.utc).date()
        text = re.sub(r"(?m)^_releasedate=.*$", f"_releasedate={date}", text)
    return text


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version", help="Firefox ESR version, for example 153.8.0")
    args = parser.parse_args()
    version = args.version.removesuffix("esr")
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version):
        parser.error("Firefox ESR version must contain three numeric components")

    lock = json.loads(LOCK.read_text())
    previous_version = lock["firefox"]["version"]
    old_ppc = {key: value for key, value in lock.items() if key.startswith("ppc64le-")}
    old_names = {lock["firefox"]["name"], *(entry["name"] for entry in old_ppc.values())}
    text = RECIPE.read_text()
    with tempfile.TemporaryDirectory() as directory:
        firefox, ppc = firefox_sources(version, Path(directory))
    firefox = {**lock["firefox"], **firefox}
    updated = update_recipe(text, version, previous_version, [firefox, *ppc.values()], old_names)
    lock["firefox"] = firefox
    for key in old_ppc:
        del lock[key]
    lock.update(ppc)
    RECIPE.write_text(updated)
    LOCK.write_text(json.dumps(lock, indent=2, ensure_ascii=False) + "\n")
    print(f"Pinned Firefox {version} ESR and {len(ppc) - 1} PPC64LE patches")


if __name__ == "__main__":
    try:
        main()
    except SeriesUnavailable as exc:
        print(exc, file=sys.stderr)
        sys.exit(3)
    except (OSError, ValueError) as exc:
        sys.exit(str(exc))
