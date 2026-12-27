#!/usr/bin/env bash
set -eo pipefail
alpine=62d3348bd861a4c1b712799a830d485b33657803
base=https://raw.githubusercontent.com/alpinelinux/aports/$alpine/community/chromium
download() {
    curl -fsSL --retry 5 --retry-all-errors "$1" -o "$2"
    echo "$3  $2" | sha256sum -c -
}
mkdir -p apk
download "$base/APKBUILD" apk/APKBUILD 1223f349fdf494ae19675751cae137eaaf80f19d839d4440be72fb4e3c7ab937
# shellcheck source=/dev/null
source apk/APKBUILD
: "${repo:?}" "${makedepends:?}" "${source:?}" "${sha512sums:?}" "${_testfonts:?}" "${_copium_tag:?}"
if [[ ${BASH_SOURCE[1]:-} == */fetch.sh ]]; then return 0; fi
# Keep the distribution package list, excluding Qt, Mold and test-only tools.
deps=()
for dep in $makedepends; do
    case "$dep" in qt6-qtbase-dev|mold) continue ;; esac
    deps+=("$dep")
done
apk add --no-cache "${deps[@]}" \
    llvm23-dev clang23-libclang cargo libadwaita-dev libdrm-dev gettext-dev gettext py3-packaging \
    desktop-file-utils sqlite ffmpeg dbus xvfb xvfb-run xdotool xwininfo font-opensans \
    mesa-dri-gallium dbus-x11 coreutils vulkan-headers
apk add --no-cache llvm23-static llvm23-gtest cmake zstd binutils jq perf findutils
if [[ $ARCH != "$(apk --print-arch)" ]]; then
    target_deps=()
    for dep in "${deps[@]}"; do
        case "$dep" in
            clang*|llvm*|rust*|hwdata-dev) ;;
            *-dev) target_deps+=("$dep") ;;
        esac
    done
    LLVM_VERSION=23 sh "$repo/ci/cef/cross.sh" "$ARCH" "${target_deps[@]}"
fi
