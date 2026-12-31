#!/usr/bin/env bash
# Run in the disposable native tools job, before training a full browser.
set -euo pipefail
export PATH="/build/tools/bin:/usr/lib/llvm23/bin:$PATH"
cd /build
mkdir raw program sdk
mkdir sdk/Release
lib=/build/sdk/Release/libcef.so
exe=/build/program/webbrowser
export LLVM_PROFILE_FILE='/build/raw/%m-%p.profraw'
bolt=("-Wl,--emit-relocs" "-Wl,--no-relax" "-Wl,--build-id=sha1")
if [[ $ARCH == aarch64 ]]; then bolt+=("-Wl,-init=,-fini="); fi

cat >hot.c <<'C'
static volatile int n;
// This name matches the Rust filter, but its counters must stay cold.
int browser_ui(void) { return 0; }
__attribute__((noinline)) void CefBrowserHot(int x) {
    if (x & 1) n += x; else n -= x;
}
int train(void) {
    for (int i = 1; i <= 20000; i++) CefBrowserHot(i);
    return n != -10000;
}
C
echo 'int train(void); int main(void) { return train(); }' >driver.c
cc=(clang-23 -O2 -fPIC -shared -fuse-ld=lld hot.c -o "$lib")
"${cc[@]}" -fprofile-generate
clang-23 -fuse-ld=lld driver.c "$lib" -o "$exe"
"$exe"
"$exe"
bash /repo/ci/cef/merge-profile.sh cef cef.profdata raw/*.profraw
llvm-profdata show --all-functions cef.profdata >functions
grep -q browser_ui functions
if bash /repo/ci/cef/merge-profile.sh rust wrong.profdata raw/*.profraw; then exit 1; fi
mv raw cef-raw
mkdir raw
"${cc[@]}" -fprofile-use=cef.profdata -Werror=profile-instr-out-of-date -flto=thin \
    -Wa,--crel,--allow-experimental-crel "${bolt[@]}"

check_bolt() {
    local component=$1 binary=$2
    "$exe"
    bash /repo/ci/cef/profile.sh "$component" instrument
    mv "$binary" original
    install -m755 instrumented/image "$binary"
    "$exe"
    merge-fdata raw/data.fdata.* >"$component.fdata"
    mv instrumented/original.sha256 "$component.sha256"
    mv original "$binary"
    bash /repo/ci/cef/profile.sh "$component" rewrite
    "$exe"
    mv raw "$component-bolt-raw"
    mkdir raw
}
check_bolt cef "$lib"

cat >hot.rs <<'RUST'
#[inline(never)]
fn browser_ui(x: i32, n: i32) -> i32 { if x & 1 != 0 { n + x } else { n - x } }
fn main() {
    let n = (1..=20000).fold(0, |n, x| browser_ui(std::hint::black_box(x), n));
    assert_eq!(n, -10000);
}
RUST
rust=(rustc -Clinker=clang-23 -Clink-arg=-fuse-ld=lld -Clto=fat -Copt-level=3 -Ccodegen-units=1 hot.rs -o "$exe")
"${rust[@]}" -Cprofile-generate=/build/raw
"$exe"
bash /repo/ci/cef/merge-profile.sh rust rust.profdata raw/*.profraw
"${rust[@]}" -Cprofile-use=/build/rust.profdata "${bolt[@]/#/-Clink-arg=}"
check_bolt rust "$exe"
