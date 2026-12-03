#!/usr/bin/env bash
set -euo pipefail

arch=$1
phase=$2
mode=$3
host=$arch
export OCI=${OCI:-docker}
if [[ $phase == bolt-tools ]]; then export WITH_BOLT_TOOLS=1; fi
args=()
case "$arch" in
	ppc64le|riscv64)
		host=x86_64
		export CROSS_ARCH=$arch
		case "$arch" in
			ppc64le) triple=powerpc64le-alpine-linux-musl ;;
			riscv64) triple=riscv64-alpine-linux-musl ;;
		esac
		target_env_suffix=${triple//-/_}
		args+=(--env "CHOST=$triple" --env CBUILD=x86_64-alpine-linux-musl
			--env CBUILDROOT=/opt/sysroot --env "PKG_CONFIG=$triple-pkg-config"
			--env PKG_CONFIG_LIBDIR=/opt/sysroot/usr/lib/pkgconfig:/opt/sysroot/usr/share/pkgconfig
			--env PKG_CONFIG_x86_64_alpine_linux_musl=/usr/bin/pkg-config
			--env PKG_CONFIG_PATH_x86_64_alpine_linux_musl=
			--env PKG_CONFIG_SYSROOT_DIR_x86_64_alpine_linux_musl=/
			--env PKG_CONFIG_LIBDIR_x86_64_alpine_linux_musl=/usr/lib/pkgconfig:/usr/share/pkgconfig
			--env "BINDGEN_EXTRA_CLANG_ARGS_$target_env_suffix=--target=$triple --sysroot=/opt/sysroot")
		;;
esac

mkdir -p artifacts distfiles
args+=(--env 'PHASE_ARGS=-d -F -s /distfiles'
	--env "UFLINUX_BUILD_MODE=$mode" --env UFLINUX_APORT_PROFILES=/work/inputs/pgo
	--env JOBS=4)

run() {
	ci/container.sh run "$host" "${args[@]}" -- "$@"
}

case "$phase" in
	bolt-tools)
		tar -xf "distfiles/$(jq -r '."llvm-bolt".name' config/sources.lock.json)" -C artifacts
		llvm_src=(artifacts/llvm-project-*.src)
		run /work/scripts/build-bolt.sh "/work/${llvm_src[0]}" /artifacts/bolt
		tar -C artifacts -cf artifacts/bolt.tar bolt
		;;
	compile|resume)
		if [[ $phase == compile ]]; then
			run /work/ci/abuild-phase.sh fetch unpack prepare
		fi
		args+=(--env STAGE_OUTPUT=/artifacts/tree.tar.zst --env "BUILD_DEADLINE=$(date -d '+260 minutes' +%s)")
		if [[ $phase == resume ]]; then
			test -s inputs/checkpoint/tree.tar.zst
			args+=(--env RESTORE_STAGE=/work/inputs/checkpoint/tree.tar.zst)
		fi
		run /work/ci/abuild-phase.sh build
		if grep -qx complete=1 artifacts/phase-status; then
			echo 'complete=true' >>"$GITHUB_OUTPUT"
		elif [[ $phase == resume ]]; then
			echo 'Compilation exceeded both job windows' >&2
			exit 1
		else
			echo 'complete=false' >>"$GITHUB_OUTPUT"
		fi
		;;
	train|bolt|package)
		tar -C aports/uflinux-webbrowser --zstd -xf inputs/tree/tree.tar.zst
		case "$phase" in
			train|bolt)
				if [[ $phase == bolt ]]; then
					tar -C artifacts -xf inputs/bolt/bolt.tar
				fi
				run /work/ci/train-phase.sh "$phase"
				;;
			package)
				if [[ $mode == optimize ]]; then
					tar -C artifacts -xf inputs/optimized/browser.tar
					args+=(--env UFLINUX_STAGED_BROWSER=/artifacts/firefox)
				fi
				args+=(--env APKS_OUTPUT=/artifacts/apks.tar)
				run /work/ci/abuild-phase.sh rootpkg
				;;
		esac
		;;
	*) exit 2 ;;
esac
