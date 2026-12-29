#!/usr/bin/env bash
# Build the same Rust frontend against the unmodified CEF 160 API on Fedora.
set -euo pipefail
cd /repo
case "$(uname -m)" in
    x86_64) platform=linux64; digest=e70a08e0416acc6167f7a3b81a9c0e03aa9619a3b4710e71c775f1c9dae1538e ;;
    aarch64) platform=linuxarm64; digest=34e7a891ebf6f604f3ccf257da9548c182d2ed3564346145d6251fafb3c0b4da ;;
    *) exit 2 ;;
esac
export CEF_ROOT=/build/sdk CARGO_TARGET_DIR=/tmp/target
export CC=clang CXX=clang++ AR=llvm-ar RUSTFLAGS="-Clinker=clang -Clink-arg=-fuse-ld=lld"
archive="cef_binary_160.1.0%2Bg2ac1e63%2Bchromium-160.0.8195.19_${platform}_beta_minimal.tar.xz"
mkdir "$CEF_ROOT" /build/program
curl -fsSL --retry 5 --retry-all-errors "https://cef-builds.spotifycdn.com/$archive" -o /tmp/sdk.tar.xz
echo "$digest  /tmp/sdk.tar.xz" | sha256sum -c -
tar xf /tmp/sdk.tar.xz --strip-components=1 -C "$CEF_ROOT"
rm /tmp/sdk.tar.xz
cargo build --locked --release -j 3 -p webbrowser --features preview
install -m755 "$CARGO_TARGET_DIR/release/webbrowser" /build/program
make -C extensions/codec-filter/host clean all CC=clang LDFLAGS=-fuse-ld=lld
extensions/codec-filter/host/uflinux-codec-probe --selftest
install -m755 extensions/codec-filter/host/uflinux-codec-probe /build/program
cd "$CEF_ROOT"
mv Release/chrome-sandbox Release/chrome_sandbox
mv CREDITS.html about_credits.html
cp -R Resources/. Release/
cd /repo
python3 ci/preview/runtime.py "$CEF_ROOT" /build/program
