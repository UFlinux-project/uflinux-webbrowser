#!/usr/bin/env bash
set -euo pipefail

arch=$1
archive=$2
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/apks"
tar -xf "$archive" -C "$work/apks"
# Every glob names the architecture the package carries, because the artifact tar
# holds one copy per architecture side by side - ci/abuild-phase.sh splices the
# repository directory name into the file name for exactly that reason - and a
# wildcard would let the check pass on whichever copy find happens to return first.
# -ublock is the exception, and an exception by recipe rather than by accident:
# subpackages= declares it :noarch, abuild writes noarch packages under noarch/, and
# ci/collect-apks.py asserts the same split. Writing "noarch" out instead of leaving
# the arch off is what makes this check notice if it ever stops being noarch.
app=$(find "$work/apks" -name "uflinux-webbrowser-[0-9]*.$arch.apk")
probe=$(find "$work/apks" -name "uflinux-webbrowser-codec-filter-*.$arch.apk")
blocker=$(find "$work/apks" -name 'uflinux-webbrowser-ublock-*.noarch.apk')
# And say which one is missing. `test -f "$app"' on an empty result fails silently
# under set -e, so the job log shows a nonzero exit and no file name; two matches
# fail as "too many arguments", which is no more informative.
for want in "main package:$arch:$app" "codec filter:$arch:$probe" "uBlock Origin:noarch:$blocker"; do
	label=${want%%:*}
	rest=${want#*:}
	wantarch=${rest%%:*}
	path=${rest#*:}
	if [ -z "$path" ]; then
		echo "smoke: no $label package ($wantarch) in $archive" >&2
		exit 1
	fi
	if [ ! -f "$path" ]; then
		echo "smoke: $label package is not a readable file: $path" >&2
		exit 1
	fi
done

case "$arch" in
	x86_64) machine='Advanced Micro Devices X86-64' ;;
	aarch64) machine='AArch64' ;;
	ppc64le) machine='PowerPC64' ;;
	riscv64) machine='RISC-V' ;;
	*) exit 2 ;;
esac
for file in firefox libxul.so; do
	tar --ignore-zeros -xOzf "$app" "usr/lib/uflinux-webbrowser/$file" >"$work/$file"
done
tar --ignore-zeros -xOzf "$probe" usr/lib/uflinux-webbrowser/bin/uflinux-codec-probe >"$work/probe"
for file in firefox libxul.so probe; do
	readelf -h "$work/$file" | grep -F "$machine"
	readelf -h "$work/$file" | grep -F 'little endian'
done
readelf -l "$work/firefox" | grep -F /lib/ld-musl-
case "$arch" in
	ppc64le) readelf -h "$work/firefox" | grep -E 'Flags:[[:space:]]+0x2' ;;
	riscv64) readelf -h "$work/firefox" | grep -F 'double-float ABI' ;;
esac

# The runtime needs UFLinux's FFmpeg packages and its APKv3 reader.
setup='cp /uflinux-key /etc/apk/keys/uflinux-2026.ec384.pub
printf "%s\n" "v3 https://repo.uflinux.org/apk/v3.25/uflinux" >> /etc/apk/repositories
/uflinux-apk add --no-cache --allow-untrusted python3 font-dejavu /apks/*.apk
adduser -D smoke
cp /smoke-test /usr/local/bin/browser-smoke
chmod 755 /usr/local/bin/browser-smoke'
# Use only the runtime APKs. Optional debug files are audited by collect.
mkdir "$work/runtime"
cp "$app" "$probe" "$blocker" "$work/runtime/"
apk_arch=$arch
if [[ $arch == ppc64le ]]; then apk_arch=$(uname -m); fi
apk_binary=$(PYTHONPATH="$PWD/scripts" python3 -c 'import sys; from apk3 import binary; print(binary(sys.argv[1]))' "$apk_arch")
mounts=(-v "$work/runtime:/apks:ro" -v "$PWD/ci/browser-smoke.sh:/smoke-test:ro"
	-v "$apk_binary:/uflinux-apk:ro" -v "$PWD/keys/uflinux-2026.ec384.pub:/uflinux-key:ro")
if [[ $arch == ppc64le ]]; then
	sudo apt-get update
	sudo apt-get install -y --no-install-recommends qemu-system-ppc cpio
	# Install the target root using the native apk. The guest starts directly
	# from this initramfs and needs no disk, network access, or binfmt setup.
	docker run --rm "${mounts[@]}" -v "$work:/output" alpine:3.25 sh -eu -c '
		root=/guest
		mkdir -p "$root/etc/apk"
		mkdir -p "$root/etc/apk/keys"
		cp /usr/share/apk/keys/ppc64le/*.pub "$root/etc/apk/keys/"
		cp /etc/apk/repositories "$root/etc/apk/"
		apk add --no-cache tar
		apk --root "$root" --arch ppc64le --no-cache fetch -o /tmp linux-lts
		apk --root "$root" verify /tmp/linux-lts-*.apk
		tar --ignore-zeros -xOzf /tmp/linux-lts-*.apk boot/vmlinuz-lts >/output/kernel
		cp /uflinux-key "$root/etc/apk/keys/uflinux-2026.ec384.pub"
		printf "%s\n" "v3 https://repo.uflinux.org/apk/v3.25/uflinux" >> "$root/etc/apk/repositories"
		/uflinux-apk --root "$root" --arch ppc64le --initdb --no-scripts add --no-cache \
			--allow-untrusted alpine-baselayout busybox python3 font-dejavu /apks/*.apk
		printf "root:x:0:0:root:/root:/bin/sh\nsmoke:x:1000:1000:smoke:/home/smoke:/bin/sh\n" >"$root/etc/passwd"
		printf "root:x:0:\nsmoke:x:1000:\n" >"$root/etc/group"
		printf "root:!:18100:0:99999:7:::\nsmoke:!:18100:0:99999:7:::\n" >"$root/etc/shadow"
		mkdir -p "$root/dev" "$root/proc" "$root/sys" "$root/tmp" "$root/home/smoke" "$root/usr/local/bin"
		mknod "$root/dev/console" c 5 1
		chmod 1777 "$root/tmp"
		chown 1000:1000 "$root/home/smoke"
		cp /smoke-test "$root/usr/local/bin/browser-smoke"
		chmod 755 "$root/usr/local/bin/browser-smoke"
		cat >"$root/init" <<'"'"'INIT'"'"'
#!/bin/busybox sh
/bin/busybox --install -s /bin
mount -t proc proc /proc
mount -t sysfs sys /sys
mount -t devtmpfs dev /dev
ip link set lo up
if ! grep -qi POWER8 /proc/cpuinfo; then poweroff -f; fi
su -s /bin/sh smoke -c /usr/local/bin/browser-smoke
poweroff -f
INIT
		chmod 755 "$root/init"
		(cd "$root"; find . -print0 | cpio -o -0 -H newc | gzip -1) >/output/initramfs
	'
	timeout 22m qemu-system-ppc64 -machine pseries,accel=tcg -cpu power8 -smp 2 \
		-m 4096 -nographic -no-reboot -kernel "$work/kernel" -initrd "$work/initramfs" \
		-append 'console=hvc0 rdinit=/init' | tee "$work/guest.log"
	grep -q '^UFLINUX_BROWSER_SMOKE_PASSED' "$work/guest.log"
else
	case "$arch" in
		x86_64) platform=amd64 ;;
		aarch64) platform=arm64 ;;
		riscv64)
			platform=riscv64
			# User-mode QEMU cannot run the browser's seccomp sandbox.
			setup+=$'\nexport MOZ_DISABLE_CONTENT_SANDBOX=1 MOZ_DISABLE_GPU_SANDBOX=1 MOZ_DISABLE_SOCKET_PROCESS_SANDBOX=1'
			;;
	esac
	if [[ $arch != x86_64 ]]; then
		# Docker selects and unpacks the foreign image happily; it is the kernel
		# that then refuses to exec its binaries. A host qemu registration only
		# reaches a container's mount namespace if it was made with the
		# fix-binary flag, which the runner's own registrations are not, so they
		# are installed from the image that exists to install them. Where they
		# already exist, this rewrites the same entries.
		docker run --privileged --rm tonistiigi/binfmt --install "$platform" >/dev/null
	fi
	docker run --rm --platform "linux/$platform" "${mounts[@]}" alpine:3.25 \
		sh -eu -c "$setup
		su -s /bin/sh smoke -c /usr/local/bin/browser-smoke"
fi
