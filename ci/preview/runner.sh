#!/usr/bin/env bash
# Both containers run natively on the selected standard GitHub runner.
set -euo pipefail
sandbox=$(python3 ci/cef/browser_sandbox.py preview)
mkdir -p "$RUNNER_TEMP/build" "$RUNNER_TEMP/control"
# Bootstrap on the host. apk3 verifies the distribution signature and pinned
# manifest here and rechecks the manifest and executable hashes in Alpine.
HOME="$RUNNER_TEMP/preview-tools" PYTHONPATH=scripts python3 -c 'import apk3; apk3.binary()'
docker run --rm -v "$PWD:/repo" -v "$RUNNER_TEMP/build:/build" registry.fedoraproject.org/fedora:45 bash -ec '
    dnf -y --setopt=install_weak_deps=False install cargo rust clang clang-devel llvm lld \
        gcc-c++ make pkgconf-pkg-config curl tar xz python3 gettext-devel \
        gtk4-devel libadwaita-devel libdrm-devel sqlite-devel libva-devel vulkan-headers \
        libXScrnSaver libXcomposite at-spi2-atk cups-libs nss nss-sysinit nss-softokn p11-kit-trust pulseaudio-libs alsa-lib \
        libglvnd-gles libglvnd-glx mesa-libEGL mesa-libGL mesa-dri-drivers libva
    bash /repo/ci/preview/build.sh
'
docker run --rm "$sandbox" --shm-size=2g -v "$PWD:/repo" -v "$RUNNER_TEMP/build:/build" \
    -v "$RUNNER_TEMP/preview-tools/.cache/uflinux-apk:/root/.cache/uflinux-apk" \
    -v "$RUNNER_TEMP/control:/control" alpine:3.25.0 sh -ec '
    apk add --no-cache alpine-sdk bash curl tar python3 gettext desktop-file-utils \
        binutils patchelf openssl ffmpeg sqlite dbus dbus-x11 xvfb xvfb-run xdotool xwininfo mesa-dri-gallium
    bash /repo/ci/preview/package.sh
'
