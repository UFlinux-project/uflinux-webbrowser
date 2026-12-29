#!/usr/bin/env bash
# Run in a fresh build directory. Download only inputs pinned by digest or commit.
set -eo pipefail
: "${repo:?}"
version=160.0.8195.19
cef=2ac1e63c992fa2987abb5eb247cd9a2c794cd526
source "$repo/ci/cef/deps.sh"
source "$repo/ci/cef/env.sh"
if [[ $ARCH == ppc64le ]]; then
    # Debian chromium_156.0.8078.159-1.debian.tar.xz, archived by content.
    download https://snapshot.debian.org/file/55b5931bf484d9cdb054630175285d5e666fa7c2 power.tar.xz \
        5efbfdaf56ec5f6d420bfc6d8573983b22d7e3ed79ee16ec49e5ea8426bf9886
    tar -xf power.tar.xz debian/patches/ppc64le
elif [[ $ARCH == riscv64 ]]; then
    # Chromium review 4935120, patch set 17 (RISC-V Linux sandbox).
    curl -fsSL --retry 5 --retry-all-errors \
        'https://chromium-review.googlesource.com/changes/4935120/revisions/17/patch?download' \
        -o riscv.patch.base64
    base64 -d riscv.patch.base64 >riscv.patch
    echo 'ba47a27a7c3c06c7f6b036f02e64552ca466b9303ed4485464e882e4fcc9604d  riscv.patch' | sha256sum -c -
fi
(
    cd apk
    # Fetch the pinned patch set in one request. The recipe also verifies
    # every selected patch individually before prepare.py applies it.
    download "https://codeload.github.com/alpinelinux/aports/tar.gz/$alpine" aports.tar.gz \
        4ebff103c95590000533368c308931609174e1cca947884bff420e1afe8b3cca
    tar -xzf aports.tar.gz --strip-components=3 --wildcards "aports-$alpine/community/chromium/*.patch"
    for name in $source; do
        case "$name" in
            *.patch) test -s "$name" ;;
            test_fonts-*|copium-*) curl -fsSL --retry 4 "${name#*::}" -o "${name%%::*}" ;;
            *) continue ;;
        esac
        echo "$sha512sums" | awk -v file="${name%%::*}" '$2==file' | sha512sum -c -
    done
    tar -xf "test_fonts-$_testfonts.tar.gz" -C ..
    tar -xf "copium-$_copium_tag.tar.gz"
)
download "https://codeload.github.com/google/crubit/tar.gz/$_crubit" crubit.tar.gz bc17be0a1e4206539ac2e12d4b0ccb724031abcb704e8a722fbbef47ca526efe
tar -xf crubit.tar.gz
download "https://github.com/chromium-linux-tarballs/chromium-tarballs/releases/download/$version/chromium-$version-linux.tar.xz" chromium.tar.xz 22c5fdc2b8b84d8dde1b745e717993caa79b9758371841d48f18b6ffc60db8fa
mkdir src
tar -xf chromium.tar.xz --strip-components=1 -C src
rm chromium.tar.xz
git -C src init -q
git init -q -b 8195 src/cef
git -C src/cef fetch --depth 1 https://github.com/chromiumembedded/cef.git "$cef"
git -C src/cef checkout -q -B 8195 FETCH_HEAD
test "$(git -C src/cef rev-parse HEAD)" = "$cef"
git -C src/cef apply "$repo/patches/cef-4358-deferred-paint.patch"
git -C src/cef apply "$repo/patches/cef-uflinux-pacing.patch"
git -C src/cef apply "$repo/patches/cef-uflinux-hdr.patch"
grep -q CEF_COLOR_TYPE_RGBA_F16 src/cef/include/internal/cef_types_color.h
mkdir -p src/third_party/llvm-build/Release+Asserts
ln -s /usr/lib/llvm23/bin src/third_party/llvm-build/Release+Asserts/bin
(
    cd src/cef
    python3 tools/patcher.py
    python3 tools/version_manager.py -u --fast-check
    for callback in on_accelerated_paint2 on_frame_demand use_software_paint; do
        grep -q "$callback" include/capi/cef_render_handler_capi.h
    done
)
git -C src apply "$repo/patches/chromium-uflinux-media.patch"
git -C src apply "$repo/patches/chromium-cef-musl.patch"
grep -q uflinux_media_v1 src/third_party/blink/renderer/core/html/media/uflinux_media.h
python3 "$repo/ci/cef/prepare.py"
bash "$repo/ci/cef/test-libc.sh"
