#!/usr/bin/env python3
"""Adapt the pinned Alpine Chromium build to the CEF 8195 source tree."""

import hashlib
import os
import re
import subprocess as sp
import sys
from pathlib import Path

import configure
import power

work = Path.cwd()
apk = work / "apk"
src = work / "src"
recipe = (apk / "APKBUILD").read_bytes()
if (
    hashlib.sha256(recipe).hexdigest()
    != "1223f349fdf494ae19675751cae137eaaf80f19d839d4440be72fb4e3c7ab937"
):
    sys.exit("Unexpected Alpine Chromium revision")
recipe = recipe.decode()


def replace(file, old, new):
    path = src / file
    text = path.read_text()
    if text.count(old) != 1:
        raise ValueError(f"{file}: expected one occurrence of {old!r}")
    path.write_text(text.replace(old, new))


def apply(patch, content):
    print("Applying", patch, flush=True)
    sp.run(["patch", "--batch", "-p1"], input=content, text=True, cwd=src, check=True)


# CEF's external pump subclasses MessagePumpGlib. Outside Chromium's Run(),
# its GLib source has no delegate, so HandleCheck always returns false.
# A zero timeout here would spin the host GTK loop indefinitely.
replace(
    "base/message_loop/message_pump_glib.cc",
    """int MessagePumpGlib::HandlePrepare() {
  // |state_| may be null during tests.
  if (!state_) {
    return 0;
  }""",
    """int MessagePumpGlib::HandlePrepare() {
  if (!state_) {
    return -1;
  }""",
)

# Use the Alpine patch set with explicit, version-specific changes. Fail closed
# on unhandled conflicts instead of silently dropping optimization or musl fixes.
for name in re.findall(r"^\s*([\w.-]+\.patch)$", recipe, re.MULTILINE):
    patch = apk / name
    if not patch.exists():
        patch = apk / "copium" / name
    text = patch.read_text()
    if name == "compiler.patch":
        text = text[: text.index("@@")] + text[text.index("@@ -614") :]
        replace(
            "build/config/compiler/BUILD.gn",
            'cflags += [ "-fdiagnostics-show-inlining-chain" ]',
            "cflags += []",
        )
    elif name == "no-mallinfo.patch":
        text = text[text.index("--- a/base/process/") :]
        replace(
            "base/trace_event/malloc_dump_provider_mallinfo.cc",
            "#if PA_BUILDFLAG(USE_PARTITION_ALLOC_AS_MALLOC) && !BUILDFLAG(IS_ANDROID)",
            "#if !defined(__GLIBC__)",
        )
    elif name == "cr155-no-python-vendoring.patch":
        replace(
            ".gn",
            'script_executable = [\n  "//third_party/cpython3/host/bin/python3",\n  "-ES",\n]',
            'script_executable = "python3"',
        )
        continue
    elif name == "cr157-crubit-fix-rs_bindings_from_cc-breakages.patch":
        # Use the Chromium 160 Crubit script below.
        continue
    elif name == "cr159-gtk-icon-theme-conflicting.patch":
        # The GTK3 symbols conflict with the system GTK4 header. They are
        # only referenced by the GTK3-specific test helper in this revision.
        for file in ("ui/gtk/gtk.sigs", "ui/gtk/gtk_util.cc"):
            path = src / file
            original = path.read_text()
            if file.endswith("sigs"):
                pattern = r"^void gtk_icon_theme_(get|set)_search_path\(.*\n"
                updated, count = re.subn(pattern, "", original, flags=re.MULTILINE)
                assert count == 2
            else:
                start = original.index(
                    "  if (GtkCheckVersion(4))",
                    original.index("PrependIconThemeSearchPathForTesting("),
                )
                updated = (
                    original[:start] + "  return {};" + original[original.index("\n}", start) :]
                )
            path.write_text(updated)
        continue
    elif name.startswith("cr159-unbundle-zstd-"):
        # Caspian and net_unittests are outside the libcef target.
        continue
    apply(name, text)

replace(
    "cef/include/base/cef_build.h",
    "#elif defined(__pnacl__)",
    """#elif defined(__riscv) && __riscv_xlen == 64
#define ARCH_CPU_RISCV64 1
#define ARCH_CPU_64_BITS 1
#define ARCH_CPU_LITTLE_ENDIAN 1
#elif defined(__pnacl__)""",
)

replace("build/config/compiler/BUILD.gn", 'cflags += [ "-fno-module-local-hints" ]', "cflags += []")

# musl exposes the POSIX timeval types without glibc's private aliases.
replace("media/gpu/v4l2/v4l2_utils.cc", "checked_cast<__time_t>", "checked_cast<time_t>")
replace("media/gpu/v4l2/v4l2_utils.cc", "checked_cast<__suseconds_t>", "checked_cast<suseconds_t>")

# Alpine FFmpeg 9.1 lacks Chromium's AV2 enum. Both GN toolchains share
# these sources, so only use the mappings if both sets of headers support it.
headers = [Path("/usr/include/libavcodec/codec_id.h")]
if os.environ["ARCH"] in ("ppc64le", "riscv64"):
    headers.append(Path("/opt/sysroot/usr/include/libavcodec/codec_id.h"))
if not all(re.search(r"\bAV_CODEC_ID_AV2\b", h.read_text()) for h in headers):
    common = "media/ffmpeg/ffmpeg_common.cc"
    replace(common, "    case AV_CODEC_ID_AV2:\n      return VideoCodec::kAV2;\n", "")
    replace(common, "    case VideoCodec::kAV2:\n      return AV_CODEC_ID_AV2;\n", "")
    replace(
        common,
        "AV_CODEC_ID_AV1 &&\n        codec_context->codec_id != AV_CODEC_ID_AV2",
        "AV_CODEC_ID_AV1",
    )
    replace(
        "media/filters/ffmpeg_demuxer.cc",
        "AV_CODEC_ID_MPEG4 &&\n      stream->codecpar->codec_id != AV_CODEC_ID_AV2",
        "AV_CODEC_ID_MPEG4",
    )

# Alpine substitutes malloc/free for libxml allocation calls in these
# sources. Include the declarations explicitly before running _prepare.
for pattern in (
    "third_party/libxml/chromium/*.cc",
    "third_party/blink/renderer/core/xml/*.cc",
    "third_party/blink/renderer/core/xml/parser/xml_document_parser.cc",
):
    for path in src.glob(pattern):
        text = path.read_text()
        if re.search(r"\bxml(?:Malloc|Free)\b", text) and "#include <stdlib.h>" not in text:
            path.write_text(text.replace("#include ", "#include <stdlib.h>\n#include ", 1))

if os.environ["ARCH"] in ("ppc64le", "riscv64"):
    # Alpine enables cgo for Dawn's Go tools. These generators execute on
    # the builder, even when they generate files for a target toolchain.
    for generator in ("generate-sources-gn.py", "run.py"):
        replace(
            f"third_party/dawn/tools/{generator}",
            "    os.environ['CGO_ENABLED'] = '1'",
            """    os.environ['CGO_ENABLED'] = '1'
    os.environ['CC'] = os.environ['BUILD_CC']
    os.environ['CXX'] = os.environ['BUILD_CXX']""",
        )

if os.environ["ARCH"] == "riscv64":
    apply("riscv.patch", (work / "riscv.patch").read_text())
    # The rv64gc baseline does not provide RVV. Leave vectorization to Clang
    # for the TFLite MoE kernel (tensorflow/tensorflow@cc7b11be2d8c).
    replace(
        "third_party/tflite/src/tensorflow/lite/delegates/xnnpack/moe_block_scale.h",
        "#if __has_feature(address_sanitizer) || __has_feature(hwaddress_sanitizer)",
        "#if (defined(__riscv) && !defined(__riscv_vector)) || "
        "__has_feature(address_sanitizer) || __has_feature(hwaddress_sanitizer)",
    )

if os.environ["ARCH"] == "ppc64le":
    power.patch_sandbox(work / "debian/patches/ppc64le", apply, replace)
    power.patch_skia(work / "debian/patches/ppc64le", apply, replace)
    # Debian's POWER port supplies the Linux register layouts and syscall
    # definitions missing from the upstream Crashpad and Breakpad sources.
    for name in (
        "third_party/0002-third_party-lss-kernel-structs.patch",
        "third_party/0004-third_party-crashpad-port-curl-transport-ppc64.patch",
        "breakpad/0001-Implement-support-for-ppc64-on-Linux.patch",
        "crashpad/0001-Implement-support-for-PPC64-on-Linux.patch",
        "core/add-ppc64-architecture-string.patch",
        "core/add-ppc64-architecture-to-extensions.diff",
    ):
        text = (work / "debian/patches/ppc64le" / name).read_text()
        # The sanitizer-only test changed in Chromium 160 and isn't built by CEF.
        if name.startswith("crashpad/"):
            text = "".join(
                block for block in re.split(r"(?=^Index: )", text, flags=re.MULTILINE)
                if "capture_context_test.cc" not in block
            )
        apply(name, text)

    # musl exposes the register struct via the kernel header and reserves
    # additional space for VSX. Keep Crashpad's layout assertions intact.
    crashpad = src / "third_party/crashpad/crashpad"
    thread = crashpad / "util/linux/thread_info.h"
    signal = crashpad / "snapshot/linux/signal_context.h"
    replace(thread, "#include <sys/ucontext.h>", "#include <asm/ptrace.h>\n#include <sys/ucontext.h>")
    replace(signal, "int64_t vmx_reserve[69];", "decltype(mcontext_t::vmx_reserve) vmx_reserve;")
    replace(signal, "sizeof(_libc_vrstate)", "sizeof(vrregset_t)")
    for path, kind, indent in ((thread, "uint32_t", "      "), (signal, "int32_t", "    ")):
        replace(
            path,
            f"{kind} __pad[3];\n{indent}{kind} vscr_word;",
            f"{kind} vscr_word;\n{indent}{kind} __pad[3];",
        )

    # SwiftShader's LLVM PowerPC target references XCOFF classes even on ELF.
    # UBSan builds already include MCXCOFFObjectTargetWriter in the parent.
    replace(
        "third_party/swiftshader/third_party/llvm-10.0/BUILD.gn",
        'deps += [ ":swiftshader_llvm_ppc" ]',
        """deps += [ ":swiftshader_llvm_ppc" ]
    if (!is_ubsan_vptr) {
      sources = [ "llvm/lib/MC/MCXCOFFObjectTargetWriter.cpp" ]
    }
    sources += [ "llvm/lib/MC/MCAsmInfoXCOFF.cpp" ]""",
    )
    # musl POWER has 8-byte scalar and new alignment. PartitionAlloc needs
    # room for both 64-bit freelist words in even its smallest bucket.
    replace(
        "base/allocator/partition_allocator/src/partition_alloc/partition_alloc_forward.h",
        "IntegralMax(alignof(max_align_t),",
        "IntegralMax(IntegralMax(alignof(max_align_t), 2 * sizeof(void*)),",
    )
    # Clang defines both PPC macros on POWER64. Let Dawn reach its 64-bit branch.
    replace(
        "third_party/dawn/src/utils/platform.h",
        "#elif defined(__PPC__)",
        "#elif defined(__PPC__) && !defined(__PPC64__)",
    )
    # crubit.sh copies these bindings into Chromium after building the host tools.
    # Match the target's bundled libc++ layout and check it on the C++ side.
    support = work / f"crubit-{os.environ['_crubit']}" / "support/cc_std_impl"
    replace(
        support / "string.rs",
        'target_arch = "riscv64") => [u8; 24]',
        'target_arch = "riscv64", all(target_arch = "powerpc64", target_endian = "little")) => [u8; 24]',
    )
    replace(
        support / "conversion_function_helpers.h",
        "#include <string>",
        """#include <string>
#if defined(__PPC64__) && __BYTE_ORDER__ == __ORDER_LITTLE_ENDIAN__
static_assert(sizeof(std::string) == 24 && alignof(std::string) == 8);
#endif""",
    )
    # Keep the native V8 code on the same baseline as the cross compiler.
    replace("v8/BUILD.gn", '"-mcpu=pwr9"', '"-mcpu=pwr8"')
    # The Chromium tarball ships the generic libaom headers for portable targets.
    replace(
        "third_party/libaom/BUILD.gn",
        'else if (current_cpu == "riscv64") {',
        'else if (current_cpu == "riscv64" || current_cpu == "ppc64") {',
    )
    # Select BoringSSL's portable 64-bit implementation only on little-endian
    # POWER. Keep its unsupported-target error for other ABIs.
    replace(
        "third_party/boringssl/src/include/openssl/target.h",
        "#elif defined(__riscv) && __SIZEOF_POINTER__ == 8",
        """#elif defined(__powerpc64__) && __SIZEOF_POINTER__ == 8 && __BYTE_ORDER__ == __ORDER_LITTLE_ENDIAN__
#define OPENSSL_64_BIT
#elif defined(__riscv) && __SIZEOF_POINTER__ == 8""",
    )

configure.patch_tree(src, os.environ["ARCH"] in ("ppc64le", "riscv64"))
(work / "alpine-functions.sh").write_text(configure.adapt(recipe))
