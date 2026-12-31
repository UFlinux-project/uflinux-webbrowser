#!/usr/bin/env bash
# Build the executable once. Packaging consumes the validated binary verbatim.
set -euo pipefail
: "${repo:?}"
source "$repo/ci/cef/env.sh"
cd "$repo"
target_env
export CARGO_TARGET_DIR=/build/cargo
# Pass the literal ELF loader token through Cargo.
# shellcheck disable=SC2016
RUSTFLAGS+=' -Clink-arg=-Wl,-rpath,$ORIGIN -Clink-arg=-Wl,--build-id=sha1'
case "$1" in
    generate) RUSTFLAGS+=' -Cprofile-generate=/build/raw' ;;
    use)
        test -s /build/rust.profdata
        RUSTFLAGS+=' -Cprofile-use=/build/rust.profdata -Clink-arg=-Wl,--emit-relocs -Clink-arg=-Wl,--no-relax'
        # AArch64 musl runs the finalizer array, but skips BOLT's DT_FINI hook.
        if [[ $ARCH == aarch64 ]]; then RUSTFLAGS+=' -Clink-arg=-Wl,-init=,-fini='; fi
        ;;
    plain|harness) ;;
    *) exit 2 ;;
esac
export RUSTFLAGS
log=/control/diagnostics/rust.log
cargo build -vv --locked --release --jobs "$JOBS" --target "$CTARGET" -p webbrowser >"$log" 2>&1 || {
    tail -c 5000 "$log"; exit 1;
}
grep 'rustc .*--crate-name webbrowser ' "$log" | tail -1 >/control/diagnostics/rust-command
for flag in 'opt-level=3' 'lto(=fat)?( |$)' 'codegen-units=1'; do
    grep -Eq -- "-C ?$flag" /control/diagnostics/rust-command
done
if [[ $1 == generate ]]; then
    grep -Fq -- '-Cprofile-generate=/build/raw' /control/diagnostics/rust-command
elif [[ $1 == use ]]; then
    grep -Fq -- '-Cprofile-use=/build/rust.profdata' /control/diagnostics/rust-command
    if grep -Ei 'hash mismatch|profile data may be out of date|invalid instrumentation profile' "$log"; then exit 1; fi
fi
test -s "$CEF_ROOT/include/uflinux_media_v1.h"
readelf -W --dyn-syms "$CARGO_TARGET_DIR/$CTARGET/release/webbrowser" | grep ' GLOBAL .* uflinux_media_v1$'
mkdir -p /build/program
install -m755 "$CARGO_TARGET_DIR/$CTARGET/release/webbrowser" /build/program/
if [[ $1 == use ]]; then
    bash "$repo/ci/cef/check-bolt.sh" /build/program/webbrowser /control/diagnostics/sections
fi
CFLAGS=-O2 make -C extensions/codec-filter/host CC="$CC" PKG_CONFIG="$PKG_CONFIG" LDFLAGS="$LDFLAGS" clean all
install -m755 extensions/codec-filter/host/uflinux-codec-probe /build/program/
