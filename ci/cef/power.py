"""Adapt Debian's pinned POWER patches to Chromium 160 on musl."""

import re


def sandbox_patch(text):
    # Keep Alpine's musl clone/TLS handling. Skip the glibc fcntl and
    # fstat workarounds. Chromium 160 also changed the socket guards.
    skip = {
        "credentials.cc": {96, 104},
        "syscall_parameters_restrictions.cc": {324},
        "syscall_sets.cc": {499, 528, 619},
        "syscall_sets.h": {46},
    }
    for block in re.split(r"(?=^Index: )", text, flags=re.MULTILINE):
        if not block:
            continue
        name = block.splitlines()[0].split("/")[-1]
        if name == "sigsys_handlers.cc":
            continue
        for part in re.split(r"(?=^@@ -)", block, flags=re.MULTILINE):
            match = re.match(r"@@ -(\d+)", part)
            if not match or int(match[1]) not in skip.get(name, set()):
                yield part


def patch_sandbox(directory, apply, replace):
    port = directory / "sandbox/0001-sandbox-Enable-seccomp_bpf-for-ppc64.patch"
    apply(port.name, "".join(sandbox_patch(port.read_text())))
    broker = directory / "sandbox/0009-sandbox-ignore-byte-span-error.patch"
    apply(broker.name, broker.read_text())
    replace(
        "sandbox/linux/bpf_dsl/seccomp_macros.h",
        "// Manually define greg_t on ppc64\ntypedef unsigned long long greg_t;",
        "#include <sys/ucontext.h>",
    )

    # Match the 64-bit Linux socket policy for the new i386-inclusive
    # guards. POWER also provides recv and the older socketcall syscall.
    root = "sandbox/linux/seccomp-bpf-helpers/syscall_sets."
    for ext, guard, next_line in (
        ("cc", "__aarch64__", "#if defined(__NR_accept)"),
        ("cc", "__aarch64__", "bool SyscallSets::IsNetworkSocketInformation"),
        ("h", "__aarch64__", "  static bool IsNetworkSocketInformation"),
        ("cc", "__aarch64__", "    case __NR_recvfrom:"),
        ("cc", "ARCH_CPU_32_BITS)", "    case __NR_recv:"),
        ("h", "ARCH_CPU_32_BITS)", "  // Big multiplexing system call for sockets."),
    ):
        replace(
            root + ext, f"{guard})\n{next_line}", f"{guard}) || defined(__powerpc64__)\n{next_line}"
        )


def skia_patch(text):
    """Keep the Chromium GN targets and the kernels used by libcef."""
    files = {
        "skia/BUILD.gn",
        "third_party/skia/gn/opts.gni",
        "third_party/skia/gn/shared_sources.gni",
        "third_party/skia/src/opts/SkBitmapProcState_opts.h",
        "third_party/skia/src/opts/SkOpts_vsx.cpp",
        "third_party/skia/src/opts/SkRasterPipeline_opts.h",
        "third_party/skia/src/opts/SkSwizzler_opts.inc",
    }
    for block in re.split(r"(?=^Index: )", text, flags=re.MULTILINE):
        if not block:
            continue
        name = block.splitlines()[0].partition("/")[2]
        if name not in files:
            continue
        files.remove(name)
        if name.endswith("/SkSwizzler_opts.inc"):
            # A comparison of two AltiVec floats can return a scalar bool.
            # Select zero directly for transparent pixels using a vector mask.
            block = block.replace(
                "vector float vCmp{static_cast<float>(vA != vC)};",
                "auto transparent = vec_cmpeq(vA, vC);",
            ).replace("vec_and(vCmp, q)[0]", "vec_sel(q, vC, transparent)[0]")
        if name.endswith("/SkRasterPipeline_opts.h"):
            # Select the backend and wide ABI below. Omit the disabled
            # POWER9 half-float intrinsics and use Skia's portable conversion.
            block = re.sub(
                r"^@@ -(?:81|1658|1681|1761),.*?(?=^@@ -)",
                "",
                block,
                flags=re.MULTILINE | re.DOTALL,
            )
            # Make signed/unsigned vector bit casts explicit for Clang.
            block = block.replace(
                "return vec_or((vector unsigned", "return (I32)vec_or((vector unsigned"
            )
            block = block.replace(
                "return vec_cts((vector float)vec_rint(v*scale)",
                "return (U32)vec_cts((vector float)vec_rint(v*scale)",
            )
            block = block.replace("return vec_adds(a, (I16)b);", "return (U16)vec_adds(a, (I16)b);")
            # Chromium 160 split out bilerp and now returns channels via pointers.
            block = block.replace(
                "     const uint32_t* ptr;\n@@ -7186,",
                "     // `roundDownAtInteger` is only used by nearest-neighbor (`gather_*`) stages.\n@@ -7186,",
            ).replace("     r = lerpY(topR, bottomR);", "     *r = lerpY(topR, bottomR);")
        yield block
    if files:
        raise ValueError(f"Missing Debian Skia patch sections: {sorted(files)}")


def patch_skia(directory, apply, replace):
    port = directory / "third_party/skia-vsx-instructions.patch"
    apply(port.name, "".join(skia_patch(port.read_text())))
    # Keep Clang 23's vector comparison semantics. XL mode produces
    # unreadable ThinLTO bitcode for this pipeline with LLVM 23.1.6.
    replace(
        "skia/BUILD.gn",
        '      "-mtune=power8",',
        '      "-mtune=power8",\n      "-faltivec-src-compat=mixed",',
    )
    # Clang's POWER8 wrappers implement SSSE3 intrinsics with AltiVec/VSX.
    # Scope the selection to these kernels, after the shared Skia headers.
    for kernel in ("SkBitmapProcState", "SkBlitRow", "SkSwizzler"):
        replace(
            f"third_party/skia/src/core/{kernel}_opts.cpp",
            "#define SK_OPTS_TARGET SK_OPTS_TARGET_DEFAULT",
            """#if defined(__POWER8_VECTOR__) && defined(__VSX__)
#define NO_WARN_X86_INTRINSICS
#define SK_PPC64_HAS_SSE_COMPAT
#define SK_CPU_X64_LEVEL SK_CPU_X64_LEVEL_SSSE3
#endif
#define SK_OPTS_TARGET SK_OPTS_TARGET_DEFAULT""",
        )
    # Chromium 160 already uses _mm_loadl_epi64 for unaligned LCD masks.
    replace(
        "third_party/skia/src/core/SkBlitter_ARGB32.cpp",
        "#if SK_CPU_X64_LEVEL >= SK_CPU_X64_LEVEL_SSE2",
        """#if defined(__POWER8_VECTOR__) && defined(__VSX__)
#define NO_WARN_X86_INTRINSICS
#define SK_CPU_X64_LEVEL SK_CPU_X64_LEVEL_SSE2
#endif
#if SK_CPU_X64_LEVEL >= SK_CPU_X64_LEVEL_SSE2""",
    )
    core = "third_party/skia/src/core/SkOpts.cpp"
    replace(core, "    void Init_lasx();", "    void Init_lasx();\n    void Init_vsx();")
    replace(
        core,
        "#elif defined(SK_CPU_LOONGARCH)",
        "#elif defined(__powerpc64__)\n        Init_vsx();\n#elif defined(SK_CPU_LOONGARCH)",
    )
    opts = "third_party/skia/src/opts/"
    replace(
        opts + "SkOpts_vsx.cpp",
        "#define SK_OPTS_NS vsx",
        """#if !defined(__POWER8_VECTOR__) || !defined(__VSX__) || defined(_ARCH_PWR9)
#error Skia VSX must target the POWER8 baseline
#endif
#define NO_WARN_X86_INTRINSICS
#define SKRP_CPU_VSX
#define SK_OPTS_NS vsx""",
    )
    raster = opts + "SkRasterPipeline_opts.h"
    replace(
        raster,
        "#if defined(SKRP_CPU_SCALAR) || defined(SKRP_CPU_NEON)",
        "#if defined(SKRP_CPU_VSX) || defined(SKRP_CPU_SCALAR) || defined(SKRP_CPU_NEON)",
    )
    replace(
        raster,
        "#elif defined(__x86_64__) || defined(SK_CPU_ARM64) || defined(SK_CPU_LOONGARCH)",
        "#elif defined(SKRP_CPU_VSX) || defined(__x86_64__) || defined(SK_CPU_ARM64) || defined(SK_CPU_LOONGARCH)",
    )
