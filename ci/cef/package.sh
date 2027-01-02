#!/usr/bin/env bash
# Stage exactly the approved binaries. Signing keys live only in this container.
set -euo pipefail
: "${repo:?}"
source "$repo/ci/cef/env.sh"
cd "$repo"
if [[ $host == "$ARCH" ]]; then
    test -s /build/program/rust-bolt.log
    export LD_LIBRARY_PATH="$CEF_ROOT/Release"
    cargo test --locked --workspace -j "$JOBS"
    cargo build --locked -p browser-engine --example smoke -j "$JOBS"
    unset LD_LIBRARY_PATH
fi
make -C po check
# Retain symbols and relocations through BOLT. Strip just the staged copies.
for image in /build/program/{webbrowser,uflinux-codec-probe} "$CEF_ROOT"/Release/{chrome_sandbox,libcef.so}; do
    llvm-strip --strip-unneeded "$image"
done
unset srcdir builddir
if [[ $host != "$ARCH" ]]; then
    export CHOST="$CTARGET" CBUILDROOT=/opt/sysroot
fi
source "$repo/ci/cef/stage.sh"
if [[ $host == "$ARCH" ]]; then
    adduser -D smoke
    su smoke -c "dbus-run-session -- xvfb-run -a env UF_EXPECT_NATIVE_MEDIA=1 bash '$repo/ci/cef/smoke.sh' /usr/bin/webbrowser"
    # CEF locates its helper and graphics libraries beside the executable.
    # Run the test from the installed layout, with the same GTK settings.
    install -m755 target/debug/examples/smoke /usr/lib/uflinux-webbrowser/smoke
    su smoke -c "dbus-run-session -- xvfb-run -a env GDK_BACKEND=x11 GTK_A11Y=none /usr/lib/uflinux-webbrowser/smoke --pacing"
fi
