"""Adapt Debian's pinned POWER sandbox port to Chromium 160 on musl."""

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
        replace(root + ext, f"{guard})\n{next_line}", f"{guard}) || defined(__powerpc64__)\n{next_line}")
