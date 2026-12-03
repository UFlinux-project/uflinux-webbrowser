#!/bin/bash
set -euo pipefail
shopt -s nullglob
trees=(/work/aports/uflinux-webbrowser/src/firefox-[0-9]*)
cd "${trees[0]}"
export MOZCONFIG=$PWD/base-mozconfig
export MOZBUILD_STATE_PATH=$PWD/../mozbuild
export MACH_BUILD_PYTHON_NATIVE_PACKAGE_SOURCE=system
obj=$PWD/obj-uflinux
./mach package
browser=$obj/dist/firefox
case "$1" in
	train)
		mkdir -p /artifacts/pgo
		/work/scripts/train.sh --objdir "$obj" --pkg-dist "$browser" --out /artifacts/pgo
		llvm-profdata show /artifacts/pgo/merged.profdata
		;;
	bolt)
		grep -Eq '^MOZ_PROFILE_USE = 1$' "$obj/config/autoconf.mk"
		grep -E '^PROFILE_USE_CFLAGS = .*[-]fprofile-use=/work/inputs/pgo/merged\.profdata' "$obj/config/autoconf.mk"
		patchelf --add-needed libscudo.so "$browser/firefox"
		/work/scripts/train-bolt.sh "$browser" /artifacts/bolt /artifacts /work/scripts/train-pages
		tar -C "$(dirname "$browser")" -cf /artifacts/browser.tar firefox
		;;
esac
