#!/usr/bin/env bash
# Package the private runtime on Alpine. Never register its SONAMEs in apk.
set -euo pipefail
ARCH=$(apk --print-arch)
export ARCH
export UF_PREVIEW=1 repo=/repo CEF_ROOT=/build/sdk
cd "$repo"
case "$ARCH" in
    x86_64) loader=ld-linux-x86-64.so.2 ;;
    aarch64) loader=ld-linux-aarch64.so.1 ;;
    *) exit 2 ;;
esac
dir=/usr/lib/uflinux-webbrowser
release="$CEF_ROOT/Release"
test -x "$release/runtime/$loader"
# An explicit interpreter preserves /proc/self/exe for Chromium subprocesses.
# In particular the setuid helper must only resolve from root-owned paths.
for f in /build/program/{webbrowser,uflinux-codec-probe} "$release/chrome_sandbox"; do
    strip --strip-unneeded "$f"
    patchelf --set-interpreter "$dir/runtime/$loader" --force-rpath --set-rpath "$dir/runtime:$dir" "$f"
done
for f in "$release"/*.so*; do
    strip --strip-unneeded "$f"
    patchelf --force-rpath --set-rpath "$dir/runtime:$dir" "$f"
done
# Fedora plugin paths (e.g. PulseAudio and TinySPARQL) override the
# executable's inherited library path. Redirect them to the private tree.
for f in "$release"/runtime/*.so*; do
    if [[ -n $(patchelf --print-rpath "$f") ]]; then
        patchelf --force-rpath --set-rpath "$dir/runtime" "$f"
    fi
done
source "$repo/ci/cef/stage.sh"
test -u "$dir/chrome-sandbox"
"$dir/runtime/$loader" --list "$dir/webbrowser"
"$dir/uflinux-codec-probe" --selftest
mkdir -p /opt/preview-tests
install -m644 ci/cef/{smoke.sh,memory.py} /opt/preview-tests/
adduser -D smoke
su smoke -c "dbus-run-session -- xvfb-run -a env UF_PREVIEW=1 bash /opt/preview-tests/smoke.sh /usr/bin/webbrowser"
