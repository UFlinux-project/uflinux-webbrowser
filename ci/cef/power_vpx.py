"""Connect libvpx's VSX implementations to Chromium's POWER dispatch headers."""

import os
import re
import shlex
import subprocess as sp
import sys
from pathlib import Path


VPX = Path("third_party/libvpx")
SRC = VPX / "source/libvpx"
ARCHIVE = Path("obj/third_party/libvpx/libvpx.a")


def quantizers(text, fp):
    # This libvpx revision updated the C and x86 signatures but still passes
    # individual arrays in the two POWER implementations. Keep the VSX bodies.
    prefix = "vp9_quantize_fp" if fp else "vpx_quantize_b"
    fields = {"round_ptr": "round_fp", "quant_ptr": "quant_fp"} if fp else {
        "zbin_ptr": "zbin", "round_ptr": "round", "quant_ptr": "quant",
        "quant_shift_ptr": "quant_shift",
    }
    includes = '#include "vp9/common/vp9_scan.h"\n#include "vp9/encoder/vp9_block.h"\n'
    anchor = '#include "vpx_dsp/ppc/types_vsx.h"\n'
    text = text.replace(anchor, anchor + includes)
    for size in ("", "_32x32"):
        name = f"{prefix}{size}_vsx"
        count = "intptr_t n_coeffs, " if fp or not size else ""
        signature = (
            f"void {name}(const tran_low_t *coeff_ptr, {count}\n"
            "    const struct macroblock_plane *mb_plane, tran_low_t *qcoeff_ptr,\n"
            "    tran_low_t *dqcoeff_ptr, const int16_t *dequant_ptr, uint16_t *eob_ptr,\n"
            "    const struct ScanOrder *scan_order) {\n"
        )
        if not count:
            signature += "  const int n_coeffs = 32 * 32;\n"
        for var, field in fields.items():
            signature += f"  const int16_t *{var} = mb_plane->{field};\n"
        for field in ("scan", "iscan"):
            var = field if fp else field + "_ptr"
            signature += f"  const int16_t *{var} = scan_order->{field};\n"
        text, changes = re.subn(rf"void {name}\([^)]*iscan(?:_ptr)?\) \{{\n", signature, text)
        if changes != 1:
            raise ValueError(f"Unexpected POWER signature for {name}")
    return text


def sources():
    files = sorted(SRC.glob("**/ppc/*_vsx.c"))
    if len(files) != 12:
        raise ValueError("Unexpected POWER libvpx source list")
    return files


def adapt():
    for file, fp in (("vp9/encoder/ppc/vp9_quantize_vsx.c", True),
                     ("vpx_dsp/ppc/quantize_vsx.c", False)):
        path = SRC / file
        path.write_text(quantizers(path.read_text(), fp))


def prepare():
    adapt()
    gn = VPX / "BUILD.gn"
    text = gn.read_text()
    target = "    sources = libvpx_srcs_ppc64\n"
    if text.count(target) != 1:
        raise ValueError("Missing POWER libvpx target")
    extra = "".join(f'      "//{src}",\n' for src in sources())
    gn.write_text(text.replace(target, target + "    sources += [\n" + extra + "    ]\n"))


def link():
    out = Path("out/bld")
    rsp = out / "uf-link.rsp"
    if str(ARCHIVE) not in rsp.read_text().split():
        raise ValueError("Missing libvpx archive")
    files = [ARCHIVE]
    symbols = sp.check_output(["llvm-nm", ARCHIVE], cwd=out, text=True)
    if " T vpx_variance16x16_vsx" not in symbols:
        # A frozen graph has only the generic archive. Keep the original thin
        # archive stable and submit the extra bitcode to the final index.
        adapt()
        obj = str(ARCHIVE.with_suffix("") / "ppc_cpudetect.o")
        command = sp.check_output(["ninja", "-f", "uf-main.ninja", "-t", "commands", obj], cwd=out)
        args = shlex.split(command.splitlines()[-1].decode())
        expected = ["-c", f"../../{SRC}/vpx_ports/ppc_cpudetect.c", "-o", obj]
        if args[-4:] != expected or "-flto=thin" not in args:
            raise ValueError("Unexpected POWER libvpx command")
        extra = ARCHIVE.parent / "power-extra"
        (out / extra).mkdir()
        for index, src in enumerate(sources()):
            dest = extra / f"{index}.o"
            args[args.index("-MF") + 1] = str(dest) + ".d"
            args[-3], args[-1] = f"../../{src}", str(dest)
            sp.run(args, cwd=out, check=True)
            files.append(dest)
        symbols += sp.check_output(["llvm-nm", *files[1:]], cwd=out, text=True)
        with rsp.open("a") as f:
            f.write(" " + " ".join(map(str, files[1:])) + "\n")
    needed = set(re.findall(r" U (\w+_vsx)\b", symbols))
    defined = set(re.findall(r" T (\w+_vsx)\b", symbols))
    if not needed or needed - defined:
        raise ValueError(f"Missing libvpx VSX functions: {sorted(needed - defined)}")
    print(f"Verified {len(needed)} POWER libvpx VSX functions", flush=True)


if __name__ == "__main__":
    if os.environ["ARCH"] != "ppc64le":
        raise ValueError("POWER target required")
    os.environ["PATH"] = "/usr/lib/llvm23/bin:" + os.environ["PATH"]
    os.chdir("/build/src")
    {"prepare": prepare, "link": link}[sys.argv[1]]()
