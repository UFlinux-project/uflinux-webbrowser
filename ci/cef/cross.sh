#!/bin/sh
# Install an Alpine target sysroot without running target package scripts.
set -eu
export PATH="/usr/lib/llvm23/bin:$PATH"
arch=$1
shift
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
	libadwaita-dev libdrm-dev gettext-dev vulkan-headers "$@"
# apk info -v rust prints the same description even for different versions.
host_rust=$(apk query --installed --fields version rust)
target_rust=$(apk --root "$sysroot" query --installed --fields version rust)
if [ -z "$host_rust" ] || [ "$host_rust" != "$target_rust" ]; then
	echo "Mismatched Rust packages (host $host_rust, $arch $target_rust)" >&2
	exit 1
fi
rustlib=$(rustc --print sysroot)/lib/rustlib
ln -sfn "$sysroot/usr/lib/rustlib/$triple" "$rustlib/$triple"
rustc --target "$triple" --print target-libdir
cat >/tmp/target-check.rs <<'RUST'
fn main() {}
RUST

for tool in ar ranlib nm objcopy objdump readelf strip; do
	ln -sf "$(command -v "llvm-$tool")" "/usr/local/bin/$triple-$tool"
done
apk add --no-cache "binutils-$arch"
asdir="/usr/local/cross-as/$arch"
mkdir -p "$asdir"
ln -sf "/usr/bin/$triple-as" "$asdir/as"
llvm_major=${LLVM_VERSION:?LLVM_VERSION must name the LLVM major of this image}
rt="usr/lib/llvm$llvm_major/lib/clang/$llvm_major/lib/linux"
for file in "$sysroot/$rt"/*-"${triple%%-*}".*; do
	test -f "$file"
	ln -sf "$file" "/$rt/"
done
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
"$triple-pkg-config" --exists gtk4 libadwaita-1 nss libva
rm /tmp/target-check /tmp/target-check-cxx /tmp/target-check-rust /tmp/target-check.rs
