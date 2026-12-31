#!/usr/bin/env bash
set -euo pipefail
version=23.1.6
src=/build
prefix=/build/tools
name=llvm-project-$version.src
test "$(llvm-config --version)" = "$version"
if [[ ! -e $name/bolt/CMakeLists.txt ]]; then
    curl -fsSL --retry 4 "https://github.com/llvm/llvm-project/releases/download/llvmorg-$version/$name.tar.xz" -o "$name.tar.xz"
    echo "03beadbaf13ec29911d3934395cfa19a7d77d6c50532e70375f5c1d43369a9b17c10f00325c08d874776df6679a3bee77ce50110408748a3f661372f1fdfbce6  $name.tar.xz" | sha512sum -c -
    tar xf "$name.tar.xz"
    rm "$name.tar.xz"
fi
case $(uname -m) in
	x86_64) target=X86 ;;
	aarch64) target=AArch64 ;;
	*) echo "BOLT requires an x86_64 or aarch64 builder" >&2; exit 2 ;;
esac

boltsrc=$src/$name
build=$src/bolt-build

cmake -S "$boltsrc/bolt" -B "$build" -G Ninja \
	-DCMAKE_BUILD_TYPE=Release \
	-DCMAKE_C_COMPILER=clang-23 -DCMAKE_CXX_COMPILER=clang++-23 \
	-DCMAKE_INSTALL_PREFIX="$prefix" -DLLVM_DIR=/usr/lib/llvm23/lib/cmake/llvm \
	-DLLVM_LINK_LLVM_DYLIB=ON -DBOLT_TARGETS_TO_BUILD="$target" -DBOLT_ENABLE_RUNTIME=ON -DLLVM_INCLUDE_TESTS=OFF
cmake --build "$build" --parallel "${JOBS:-2}" --target llvm-bolt merge-fdata bolt_rt

install -Dm755 "$build/bin/llvm-bolt" "$prefix/bin/llvm-bolt"
install -Dm755 "$build/bin/merge-fdata" "$prefix/bin/merge-fdata"

ln -sf llvm-bolt "$prefix/bin/perf2bolt"
runtime=$(find "$build/bolt_rt-bins" -name libbolt_rt_instr.a -print -quit)
test -n "$runtime"
install -Dm644 "$runtime" "$prefix/lib/libbolt_rt_instr.a"
if [ -f "$build/bolt_rt-bins/lib/libbolt_rt_hugify.a" ]; then
	install -Dm644 "$build/bolt_rt-bins/lib/libbolt_rt_hugify.a" "$prefix/lib/libbolt_rt_hugify.a"
fi

bash /repo/ci/cef/test-profiles.sh
