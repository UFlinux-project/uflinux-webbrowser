#!/usr/bin/env bash
#
# build-bolt.sh — build the BOLT toolchain (llvm-bolt, merge-fdata and the
# instrumented runtime) from the pinned LLVM source tarball.
#
# Adapted nearly verbatim from the UFLinux distro's
# settings/scripts/build-bolt.sh, which uses this exact contract for its
# PGO+BOLT aports (gpu-screen-recorder, uflinux-settings, uflinux-rds).
#
# Usage:  scripts/build-bolt.sh <extracted-llvm-source-dir> <install-prefix>
#
#   $1  directory that contains the extracted llvm-project source (i.e. the
#       directory holding ./bolt, or its single llvm-project-*.src parent —
#       both spellings are accepted).
#   $2  prefix; llvm-bolt + merge-fdata land in <prefix>/bin, the BOLT
#       instrumented runtime in <prefix>/lib.
#
# ---------------------------------------------------------------------------
# APORT ENV CONTRACT (consumed by the APKBUILD's _bolt_optimize, not here)
# ---------------------------------------------------------------------------
#   UFLINUX_APORT_BOLT_DIR        Directory that contains llvm-bolt and
#                                 merge-fdata (this script's <prefix>/bin).
#                                 The APKBUILD prepends it to PATH before
#                                 instrumenting/optimising. Unset => BOLT
#                                 tools must already be on PATH.
#   UFLINUX_APORT_PROFILES        Directory holding the committed profile
#                                 inputs: merged.profdata, jarlog and
#                                 <binary>.fdata (extracted from
#                                 profiles/webbrowser-<arch>.tar.gz). The
#                                 APKBUILD defaults it to a work dir when
#                                 unset, i.e. "train from scratch here".
#   UFLINUX_APORT_PROFILE_REPLAY  "1" => replay the committed profiles: skip
#                                 the instrumented build and the BOLT
#                                 training pass, only *use* merged.profdata
#                                 / jarlog / *.fdata. This is what keeps a
#                                 release build inside the 6 h job budget.
#                                 Anything else (or unset) => full
#                                 instrument -> train -> apply, which is the
#                                 refresh-profiles.yml path, not the release
#                                 path.
# ---------------------------------------------------------------------------
#
# Arch policy: BOLT in the pinned 22.1.3 build supports only the X86 and
# AArch64 backends, and BOLT cannot be trained under qemu-user (host perf
# cannot sample guest instruction addresses — the distro's musl-bolt.py
# boots a whole system guest for exactly that reason). On every other arch
# this script exits 2 so the caller can fall back to ThinLTO-only.
#
# The BOLT target for the current arch is read from config/arches.json
# (.arches[$arch].bolt_target); the built-in X86/AArch64 mapping is only a
# fallback for when python3 or the config file is unavailable.

set -euo pipefail

usage() {
	echo "usage: $0 <extracted-llvm-source-dir> <install-prefix>" >&2
	exit 64
}

[ "$#" -eq 2 ] || usage
src=$1
prefix=$2

root=$(cd "$(dirname "$0")/.." && pwd)
arch=${CARCH:-$(uname -m)}

# bolt_target from config/arches.json for this arch ("" when absent/null).
target=""
if command -v python3 >/dev/null 2>&1 && [ -f "$root/config/arches.json" ]; then
	target=$(python3 - "$root/config/arches.json" "$arch" <<'PY' || true
import json, sys
data = json.load(open(sys.argv[1]))
print(((data.get("arches") or {}).get(sys.argv[2]) or {}).get("bolt_target") or "")
PY
)
fi
if [ -z "$target" ]; then
	# Same mapping the distro script hardcodes, kept as the no-python fallback.
	case $arch in
		x86_64) target=X86 ;;
		aarch64) target=AArch64 ;;
		*) target="" ;;
	esac
fi
if [ -z "$target" ]; then
	echo "build-bolt.sh: no BOLT support for arch '$arch' (only x86_64 and aarch64 have a bolt_target in config/arches.json); caller must fall back to ThinLTO-only" >&2
	exit 2
fi

# Accept either the dir that directly contains ./bolt or the tarball's
# llvm-project-*.src top level.
boltsrc=$src
if [ ! -d "$boltsrc/bolt" ]; then
	for candidate in "$src"/llvm-project-*.src "$src"/*; do
		if [ -d "$candidate/bolt" ]; then
			boltsrc=$candidate
			break
		fi
	done
fi
[ -d "$boltsrc/bolt" ] || { echo "build-bolt.sh: no bolt/ directory under $src" >&2; exit 1; }

build=$src/bolt-build

cmake -S "$boltsrc/bolt" -B "$build" -G Ninja \
	-DCMAKE_BUILD_TYPE=Release \
	-DCMAKE_C_COMPILER=clang-22 -DCMAKE_CXX_COMPILER=clang++-22 \
	-DCMAKE_INSTALL_PREFIX="$prefix" -DLLVM_DIR=/usr/lib/llvm22/lib/cmake/llvm \
	-DBOLT_TARGETS_TO_BUILD="$target" -DBOLT_ENABLE_RUNTIME=ON -DLLVM_INCLUDE_TESTS=OFF
cmake --build "$build" --parallel "${JOBS:-2}" --target llvm-bolt merge-fdata

install -Dm755 "$build/bin/llvm-bolt" "$prefix/bin/llvm-bolt"
install -Dm755 "$build/bin/merge-fdata" "$prefix/bin/merge-fdata"

# Only the instruction-counting runtime is used: libbolt_rt_hugify.a needs
# hugetlbfs, which the build chroot does not mount. Install it anyway when it
# was built, so the prefix matches the distro's layout.
install -Dm644 "$build/bolt_rt-bins/lib/libbolt_rt_instr.a" "$prefix/lib/libbolt_rt_instr.a"
if [ -f "$build/bolt_rt-bins/lib/libbolt_rt_hugify.a" ]; then
	install -Dm644 "$build/bolt_rt-bins/lib/libbolt_rt_hugify.a" "$prefix/lib/libbolt_rt_hugify.a"
fi
