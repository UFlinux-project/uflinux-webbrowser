#!/usr/bin/env bash
# Shared by source and preview packages in disposable Alpine containers.
set -euo pipefail
: "${repo:?}" "${ARCH:?}"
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
