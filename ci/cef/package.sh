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
cd aports/uflinux-webbrowser
abuild-keygen -a -n
cp "$HOME"/.config/abuild/*.pub /etc/apk/keys/
# All build dependencies are already installed. abuild traces target libraries
# in CBUILDROOT and must never install foreign build tools on the host.
abuild -F -d -P /packages -r
cd "$repo"
mapfile -t packages < <(find /packages -name 'uflinux-webbrowser-*.apk')
test "${#packages[@]}" = 1
mkdir /control/packages
PYTHONPATH=scripts python3 ci/cef/package.py "${packages[0]}" "$ARCH" /control/packages
if [[ $host == "$ARCH" ]]; then
    adduser -D smoke
    su smoke -c "dbus-run-session -- xvfb-run -a env UF_EXPECT_NATIVE_MEDIA=1 bash '$repo/ci/cef/smoke.sh' /usr/bin/webbrowser"
    su smoke -c "dbus-run-session -- xvfb-run -a env LD_LIBRARY_PATH=/usr/lib/uflinux-webbrowser GDK_BACKEND=x11 '$repo/target/debug/examples/smoke' --pacing"
fi
