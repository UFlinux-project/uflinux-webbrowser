#!/usr/bin/env python3
"""Read and rewrite the control archive inside an apk v2 package.

An apk v2 file is a sequence of independent gzip streams concatenated together,
each one a tar: the signature streams (`.SIGN.<algo>.<key>`), the control archive
(the one containing `.PKGINFO`), and the data payload. `abuild-sign` operates on
the control archive on its own, so signing means: pull that stream out *as the
bytes it has in the package*, let abuild-sign rewrite it, and splice it back.
apk-tools checks the digest of those exact bytes, so recompressing the control
archive anywhere in this pipeline invalidates the signature.

Python's `gzip` module cannot do this — it stops after the first stream and has no
way to report the trailing bytes. `zlib.decompressobj(31)` (wbits 31 = gzip header)
does, via `unused_data`, which is the same trick UFLinux's own `builder.py` uses in
`gzip_members()`.

Subcommands:
  apk-control.py extract-control <apk> <out.tar.gz>
  apk-control.py replace-control <apk> <in.tar.gz>     # in place
  apk-control.py list-signatures <apk>                 # one .SIGN.* name per line
  apk-control.py find-control <apk>                    # member index of the control tar
"""

from __future__ import annotations

import io
import os
import sys
import tarfile
import zlib

# 31 = 15 (deflate window) + 16 (gzip header/trailer).
GZIP_WBITS = 31


class ApkError(Exception):
    pass


def members(data: bytes):
    """Yield (compressed_bytes, decompressed_bytes) for each gzip stream."""
    while data:
        decoder = zlib.decompressobj(GZIP_WBITS)
        raw = decoder.decompress(data)
        if not decoder.eof:
            raise ApkError("truncated gzip member")
        consumed = len(data) - len(decoder.unused_data)
        yield data[:consumed], raw
        data = decoder.unused_data


def tar_names(blob: bytes) -> list[str]:
    with tarfile.open(fileobj=io.BytesIO(blob)) as tf:
        return tf.getnames()


def load(path: str) -> list[list[bytes]]:
    with open(path, "rb") as fh:
        return [[c, r] for c, r in members(fh.read())]


def is_signature_stream(names: list[str]) -> bool:
    """True for a `.SIGN.*` stream. The data payload is an empty tar, and `all()`
    is vacuously true for it, so the list has to be non-empty."""
    return bool(names) and all(name.startswith(".SIGN.") for name in names)


def control_index(members_list: list[list[bytes]], path: str) -> int:
    """Index of the control tar. Signature streams may precede it; nothing else may."""
    for index, (_, raw) in enumerate(members_list):
        names = tar_names(raw)
        if ".PKGINFO" in names:
            return index
        if not is_signature_stream(names):
            raise ApkError(
                f"{path}: unexpected member {names[:3]} before the control archive"
            )
    raise ApkError(f"{path}: no control archive found")


def cmd_extract_control(argv: list[str]) -> int:
    """Write the control archive's *compressed* stream, byte for byte.

    abuild-sign signs the file it is handed, and apk-tools checks the digest of
    exactly the bytes that sit between the signature streams and the data
    payload. So the file handed to abuild-sign has to be the stream as it will
    appear in the finished apk - re-compressing it here would change the bytes
    under the signature and every client would report a bad signature.
    """
    apk, out = argv
    ms = load(apk)
    with open(out, "wb") as fh:
        fh.write(ms[control_index(ms, apk)][0])
    return 0


def cmd_replace_control(argv: list[str]) -> int:
    """Splice a signed control stream (plus its new signature streams) back in.

    `in.tar.gz` is what abuild-sign left behind: one gzip stream per signature it
    added, followed by the original control stream untouched. Both parts go into
    the package verbatim, as the first streams of the file.

    Signature streams already in the package are dropped. abuild signs every
    package with the build host's throwaway key, and a client that does not trust
    that key reports the whole package as untrusted, so the release key replaces
    it rather than joining it.
    """
    apk, control = argv
    ms = load(apk)
    control_index(ms, apk)
    with open(control, "rb") as fh:
        signed = list(members(fh.read()))
    new_sigs = [(c, r) for c, r in signed if is_signature_stream(tar_names(r))]
    rest = [(c, r) for c, r in signed if (c, r) not in new_sigs]
    if len(new_sigs) != 1 or len(rest) != 1:
        raise ApkError(f"{control}: expected one signature and one control stream")
    tmp = apk + ".signed"
    with open(tmp, "wb") as fh:
        fh.write(new_sigs[0][0])
        for compressed, raw in ms:
            names = tar_names(raw)
            if ".PKGINFO" in names:
                fh.write(rest[0][0])
            elif not is_signature_stream(names):
                fh.write(compressed)
    os.replace(tmp, apk)
    return 0


def cmd_list_signatures(argv: list[str]) -> int:
    for _, raw in members(open(argv[0], "rb").read()):
        try:
            names = tar_names(raw)
        except tarfile.TarError:
            continue
        for name in names:
            if name.startswith(".SIGN."):
                print(name)
    return 0


def cmd_find_control(argv: list[str]) -> int:
    ms = load(argv[0])
    print(control_index(ms, argv[0]))
    return 0


COMMANDS = {
    "extract-control": cmd_extract_control,
    "replace-control": cmd_replace_control,
    "list-signatures": cmd_list_signatures,
    "find-control": cmd_find_control,
}


def main(argv: list[str]) -> int:
    if len(argv) < 2 or argv[1] not in COMMANDS:
        print(__doc__.strip(), file=sys.stderr)
        return 64
    cmd = COMMANDS[argv[1]]
    want = 2 if argv[1] in ("replace-control", "extract-control") else 1
    args = argv[2:]
    if len(args) != want:
        print(f"apk-control: {argv[1]} needs {want} argument(s)", file=sys.stderr)
        return 64
    try:
        return cmd(args)
    except ApkError as exc:
        print(f"apk-control: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv))
