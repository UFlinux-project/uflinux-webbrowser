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
# An assembler that runs here, for the assembly files that refuse the integrated
# one. Firefox passes -fno-integrated-as for its PowerPC XPCOM glue, which is
# written in the bare-register syntax LLVM's assembler rejects (it wants %r0),
# and the only assembler the driver would otherwise find is the sysroot's, next
# to the crt files it is told to use: a target binary, so clang dies trying to
# exec a ppc64le program on the runner. Alpine's binutils-$arch is that same
# assembler built to run on this machine, and -B, which is searched for tools
# before the GCC toolchain, is what puts it in front of the sysroot's copy.
apk add --no-cache "binutils-$arch"
asdir="/usr/local/cross-as/$arch"
mkdir -p "$asdir"
ln -sf "/usr/bin/$triple-as" "$asdir/as"
# The wrapper names a versioned compiler, so it needs the major the image was
# built with; the caller passes it, from the recipe's _llvmver, because neither
# asking clang (whose banner and dump flags vary by who patched it) nor a number
# written here keeps the recipe, the image and these wrappers in step.
llvm_major=${LLVM_VERSION:?LLVM_VERSION must name the LLVM major of this image}
command -v "clang-${llvm_major}" >/dev/null ||
	{ echo "cross-toolchain.sh: clang-${llvm_major} is not installed" >&2; exit 1; }
for compiler in clang clang++; do
	cat >"/usr/local/bin/$triple-$compiler" <<WRAPPER
#!/bin/sh
exec ${compiler}-${llvm_major} --target=$triple --sysroot=$sysroot --gcc-toolchain=$sysroot/usr -B$asdir $baseline -fuse-ld=lld "\$@"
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
