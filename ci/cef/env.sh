#!/usr/bin/env bash
# Sourced in each fresh Alpine stage. BUILD_* always describes runnable tools.
export PATH="/usr/lib/llvm23/bin:$PATH"
export BUILD_CC=clang-23 BUILD_CXX=clang++-23 BUILD_AR=llvm-ar BUILD_NM=llvm-nm
export AR=llvm-ar NM=llvm-nm LD=ld.lld
export LIBCLANG_PATH=/usr/lib/llvm23/lib RUSTC_BOOTSTRAP=1
export LDFLAGS="-fuse-ld=lld" BUILD_LDFLAGS="-fuse-ld=lld"
export RUSTFLAGS="-Clinker=clang-23 -Clink-arg=-fuse-ld=lld"
export CARCH="${ARCH:?}" CTARGET GN_CPU
host=$(apk --print-arch)
CTARGET=$(rustc -vV | sed -n 's/^host: //p')
case "$host:$ARCH" in
  x86_64:x86_64) GN_CPU=x64 ;;
  aarch64:aarch64) GN_CPU=arm64 ;;
  x86_64:ppc64le) GN_CPU=ppc64; CTARGET=powerpc64le-alpine-linux-musl ;;
  x86_64:riscv64) GN_CPU=riscv64; CTARGET=riscv64-alpine-linux-musl ;;
  *) echo "Unsupported build host and target: $host -> $ARCH" >&2; exit 1 ;;
esac
export CC="$BUILD_CC" CXX="$BUILD_CXX" PKG_CONFIG=pkg-config
export CFLAGS="" CXXFLAGS="" CPPFLAGS=""
export _llvmver=23 _crubit=eb002c31665fa41c640479d29dc5655919900c72
export srcdir=/build builddir=/build/src
export CEF_ROOT=/build/sdk
msg() { echo "$*"; }
# Keep these flags out of host Crubit, gnrt and Cargo build scripts.
target_env() {
    if [[ $ARCH != "$host" ]]; then
        export CC="$CTARGET-clang" CXX="$CTARGET-clang++" PKG_CONFIG="$CTARGET-pkg-config"
        export PKG_CONFIG_ALLOW_CROSS=1
        export "PKG_CONFIG_${CTARGET//-/_}=$PKG_CONFIG"
        export "CC_${CTARGET//-/_}=$CC" "CXX_${CTARGET//-/_}=$CXX"
        export "BINDGEN_EXTRA_CLANG_ARGS_${CTARGET//-/_}=--target=$CTARGET --sysroot=/opt/sysroot"
    fi
    export RUSTFLAGS="-Clinker=$CC -Clink-arg=-fuse-ld=lld"
}
