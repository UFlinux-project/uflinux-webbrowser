#!/bin/sh
# Install an Alpine target sysroot without running target package scripts.
set -eu
arch=$1
case "$arch" in
	ppc64le) triple=powerpc64le-alpine-linux-musl; baseline="-mcpu=power8 -mabi=elfv2" ;;
	riscv64) triple=riscv64-alpine-linux-musl; baseline="-march=rv64gc -mabi=lp64d" ;;
	*) exit 2 ;;
esac
sysroot=/opt/sysroot
mkdir -p "$sysroot/etc/apk"
mkdir -p "$sysroot/etc/apk/keys"
cp /usr/share/apk/keys/"$arch"/*.pub "$sysroot/etc/apk/keys/"
cp /etc/apk/repositories "$sysroot/etc/apk/"
apk --root "$sysroot" --arch "$arch" --initdb --no-scripts add --no-cache \
	alpine-baselayout musl-dev linux-headers gcc g++ rust compiler-rt \
	alsa-lib-dev aom-dev at-spi2-core-dev bsd-compat-headers cairo-dev dav1d-dev \
	dbus-dev dbus-glib-dev ffmpeg-dev fontconfig-dev freetype-dev fribidi-dev \
	glib-dev gtk+3.0-dev harfbuzz-dev hunspell-dev icu-dev libdrm-dev libepoxy-dev \
	libevent-dev libffi-dev libjpeg-turbo-dev libnotify-dev libogg-dev libpng-dev \
	libsm-dev libtheora-dev libva-dev libvorbis-dev libvpx-dev libwebp-dev \
	libxcomposite-dev libxkbcommon-dev libxshmfence-dev libxt-dev mesa-dev \
	nspr-dev nss-dev opus-dev pipewire-dev pixman-dev pulseaudio-dev wayland-dev \
	wireless-tools-dev

# Use the matching target std from the same Alpine Rust release.
test "$(apk info -v rust | head -n 1)" = "$(apk --root "$sysroot" info -v rust | head -n 1)"
rustlib=$(rustc --print sysroot)/lib/rustlib
ln -sf "$sysroot/usr/lib/rustlib/$triple" "$rustlib/$triple"
rustc --target "$triple" --print target-libdir
cat >/tmp/target-check.rs <<'RUST'
fn main() {}
RUST

# All binary utilities run on the runner. LLVM strip/objcopy can also
# handle the x86-64 Widevine helper ELF files in the PPC64 package.
for tool in ar ranlib nm objcopy objdump readelf strip; do
	ln -sf "$(command -v "llvm-$tool")" "/usr/local/bin/$triple-$tool"
done
# The wrapper names a versioned compiler, and asking the installed toolchain
# which major that is keeps this in step with the image on a baseline move
# instead of pinning a number that has to be remembered here too. Asked of the
# bare clang, which Alpine provides beside the versioned names. -dumpfullversion
# rather than the banner: what a --version banner puts where depends on who
# patched it, and a word from it once became the compiler's name here.
llvm_major=$(clang -dumpfullversion | cut -d. -f1)
for compiler in clang clang++; do
	cat >"/usr/local/bin/$triple-$compiler" <<WRAPPER
#!/bin/sh
exec ${compiler}-${llvm_major} --target=$triple --sysroot=$sysroot --gcc-toolchain=$sysroot/usr $baseline -fuse-ld=lld "\$@"
WRAPPER
	chmod +x "/usr/local/bin/$triple-$compiler"
done
cat >/usr/local/bin/"$triple-pkg-config" <<WRAPPER
#!/bin/sh
unset PKG_CONFIG_PATH
export PKG_CONFIG_LIBDIR=$sysroot/usr/lib/pkgconfig:$sysroot/usr/share/pkgconfig
export PKG_CONFIG_SYSROOT_DIR=$sysroot
exec /usr/bin/pkg-config "\$@"
WRAPPER
chmod +x "/usr/local/bin/$triple-pkg-config"

printf 'int main(void) {return 0;}\n' | "$triple-clang" -x c - -o /tmp/target-check
llvm-readelf -h /tmp/target-check
printf '#include <string>\nint main() { return std::string{}.size(); }\n' |
	"$triple-clang++" -x c++ - -o /tmp/target-check-cxx
rustc --target "$triple" -C "linker=$triple-clang" -o /tmp/target-check-rust /tmp/target-check.rs
"$triple-pkg-config" --exists gtk+-3.0 nss libva
rm /tmp/target-check /tmp/target-check-cxx /tmp/target-check-rust /tmp/target-check.rs
