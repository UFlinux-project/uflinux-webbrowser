#!/usr/bin/env bash
#
# build-bolt.sh — build the BOLT toolchain (llvm-bolt, merge-fdata and the
# instrumented runtime) from the pinned LLVM source tarball.
#
# Usage: build-bolt.sh <LLVM source directory> <install prefix>

set -euo pipefail

usage() {
	echo "usage: $0 <extracted-llvm-source-dir> <install-prefix>" >&2
	exit 64
}

[ "$#" -eq 2 ] || usage
src=$1
prefix=$2

case $(uname -m) in
	x86_64) target=X86 ;;
	aarch64) target=AArch64 ;;
	*) echo "BOLT requires an x86_64 or aarch64 builder" >&2; exit 2 ;;
esac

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
	-DLLVM_LINK_LLVM_DYLIB=ON -DBOLT_TARGETS_TO_BUILD="$target" -DBOLT_ENABLE_RUNTIME=ON -DLLVM_INCLUDE_TESTS=OFF
cmake --build "$build" --parallel "${JOBS:-2}" --target llvm-bolt merge-fdata bolt_rt

install -Dm755 "$build/bin/llvm-bolt" "$prefix/bin/llvm-bolt"
install -Dm755 "$build/bin/merge-fdata" "$prefix/bin/merge-fdata"

# Only the instruction-counting runtime is used: libbolt_rt_hugify.a needs
# hugetlbfs, which the build chroot does not mount. Install it anyway when it
# was built, so the prefix matches the distro's layout.
runtime=$(find "$build/bolt_rt-bins" -name libbolt_rt_instr.a -print -quit)
test -n "$runtime"
install -Dm644 "$runtime" "$prefix/lib/libbolt_rt_instr.a"
if [ -f "$build/bolt_rt-bins/lib/libbolt_rt_hugify.a" ]; then
	install -Dm644 "$build/bolt_rt-bins/lib/libbolt_rt_hugify.a" "$prefix/lib/libbolt_rt_hugify.a"
fi
