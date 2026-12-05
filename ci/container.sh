#!/usr/bin/env bash
#
# container.sh — run the build inside a pinned Alpine environment.
#
# The .apk has to be built against the distro's libc, toolchain and library
# sonames, so it is built inside a container rather than on the runner's Ubuntu.
# Set CROSS_ARCH to add an Alpine target sysroot to the host builder.
#
# Usage:
#   container.sh build ARCH              build/refresh the image for ARCH
#   container.sh run ARCH [-- env=V]... -- CMD...
#                                        run CMD with the repo at /work,
#                                        $DISTDIR at /distfiles and /artifacts
#                                        for output
#   container.sh save ARCH FILE          write the image to FILE as an OCI
#                                        archive, so CI can cache it
#   container.sh load ARCH FILE          load the image back from such a file
#   container.sh name ARCH               print the image tag
#   container.sh shell ARCH              interactive shell (local development)
#
# Env:
#   OCI           container CLI (default: podman, then docker)
#   BASE_IMAGE    base image (default: alpine:<locked release>, from
#                 config/sources.lock.json; if that tag is not published yet the
#                 pinned minirootfs is imported under the same name)
#   ARTIFACTS     host directory mounted at /artifacts (default: ./artifacts)
#   DISTDIR       host directory mounted at /distfiles (default: ./distfiles)
#   EXTRA_MOUNTS  colon-separated host:dest pairs mounted read-only, e.g.
#                 "$PWD/bolt:/bolt:$PWD/profiles:/profiles"
#   CONTAINER_UID / CONTAINER_GID
#                 identity to run as (default: the caller's own uid/gid)
#
# The container runs as the caller's uid/gid rather than a fixed one, because
# everything the build writes goes into bind mounts of the caller's own
# directories. A fixed uid only works on the machine the image was written on:
# GitHub's runners check a repository out as uid 1001, so a container pinned to
# 1000 comes in with no write access to /work and abuild cannot even create its
# src directory. Running as the caller makes the permission story a no-op - the
# files the container creates are exactly the ones the caller already owns.
#
# The cost is that the image's own $HOME (/home/builder, owned by uid 1000) is
# then not writable, so callers must point HOME at a bind-mounted directory;
# ci/abuild-phase.sh does that and bootstraps the abuild config it needs.  The
# same uid has no passwd entry either, so ci/container.sh writes one for it and
# mounts it over /etc/passwd and /etc/group: see identity_overlay.
#
# The image tag embeds the sha256 of ci/Containerfile, so editing the Containerfile
# invalidates the cache on its own and CI can key actions/cache on the same string.

set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
containerfile=$root/ci/Containerfile

die() {
	echo "container.sh: $*" >&2
	exit 1
}

oci=${OCI:-}
if [ -z "$oci" ]; then
	for candidate in podman docker; do
		if command -v "$candidate" >/dev/null 2>&1; then
			oci=$candidate
			break
		fi
	done
fi
[ -n "$oci" ] || die "no container CLI found (set OCI=...)"

# The image's LLVM major comes from the recipe, so the line that names it is part
# of what the tag is a hash of: moving _llvmver has to invalidate the cached
# image, and nothing else in the recipe may.
image_tag() {
	local arch=$1 sum
	sum=$(cat "$containerfile" "$root/ci/cross-toolchain.sh" 		<(sed -n 's/^_llvmver=/llvmver=/p' "$root/aports/uflinux-webbrowser/APKBUILD") |
		sha256sum | cut -c1-16)
	printf 'uflinux-webbrowser-builder:%s-%s' "$arch${CROSS_ARCH:+-$CROSS_ARCH}${WITH_BOLT_TOOLS:+-bolt}" "$sum"
}

# The major Firefox's recipe pins, which is the major the image installs.
llvm_version() {
	local version
	version=$(sed -n 's/^_llvmver=\([0-9][0-9]*\)$/\1/p' "$root/aports/uflinux-webbrowser/APKBUILD")
	[ -n "$version" ] || die "no _llvmver in $root/aports/uflinux-webbrowser/APKBUILD"
	printf '%s\n' "$version"
}

# The base tracks the locked Alpine release, so the container's libc and the
# root filesystem the .apk ships beside are the same patch level, and the tag is
# not a floating "latest of this minor" that moves under a built package.
base_image=${BASE_IMAGE:-alpine:$(jq -er '.aports.alpine_release' "$root/config/sources.lock.json")}

[ -f "$containerfile" ] || die "missing $containerfile"

# podman and docker disagree on the flags that matter here: podman selects the
# target architecture with --arch and can only verify an image with "exists",
# docker wants --platform and has neither. Keep the differences in one place.
#
# SYS_PTRACE is for the BOLT phase, which runs the instrumented browser under gdb
# to find out where it died when it dies: gdb needs to ptrace the process it starts,
# and neither runtime's default capability set has it.
if [ "$oci" = podman ]; then
	arch_flag=--arch
	exists_cmd=(image exists)
	save_flags=(--format oci-archive)
	run_ns=(--userns=keep-id --security-opt label=disable --cap-add=SYS_PTRACE)
else
	arch_flag=--platform
	exists_cmd=(inspect -f '{{.Id}}')
	save_flags=()
	run_ns=(--security-opt label=disable --cap-add=SYS_PTRACE)
fi
podman_arch() {
	case "$1" in
		x86_64) printf 'amd64\n' ;;
		aarch64) printf 'arm64\n' ;;
		*) printf '%s\n' "$1" ;;
	esac
}
# Full "--arch=VALUE" / "--platform=VALUE" argument for the chosen CLI.
arch_arg() {
	if [ "$oci" = podman ]; then
		printf -- '%s=%s\n' "$arch_flag" "$1"
	else
		printf -- '%s=linux/%s\n' "$arch_flag" "$(podman_arch "$1")"
	fi
}
image_present() {
	"$oci" "${exists_cmd[@]}" "$1" >/dev/null 2>&1
}

# The base has to exist before anything is built on top of it. The official tag
# is the normal case, but Alpine's Docker Hub publication trails a release by a
# few days; when the tag is missing, the same base is imported from the
# minirootfs the lock pins by hash, which is the tarball that tag is built from.
# Without the fallback a fresh baseline cannot build until a registry catches up,
# and the failure reads as a broken Containerfile.
ensure_base() {
	local arch=$1 url sha tmp goarch
	if base_present_for_arch "$arch"; then
		return 0
	elif "$oci" pull "$(arch_arg "$arch")" "$base_image" >/dev/null 2>&1; then
		return 0
	fi
	url=$(jq -er --arg a "$arch" '.rootfs[$a].url' "$root/config/sources.lock.json") ||
		die "no base image '$base_image' and no rootfs for $arch in the lock"
	sha=$(jq -er --arg a "$arch" '.rootfs[$a].sha256' "$root/config/sources.lock.json")
	echo "container.sh: $base_image is not published yet, importing $url"
	tmp=$(mktemp)
	curl -fsSL --retry 3 -o "$tmp" "$url" || die "could not download $url"
	printf '%s  %s\n' "$sha" "$tmp" | sha256sum -c --quiet ||
		die "$url does not match the lock"
	goarch=$(podman_arch "$arch")
	if [ "$oci" = podman ]; then
		"$oci" import --os linux --arch "$goarch" "$tmp" "$base_image" >/dev/null
	else
		"$oci" import --platform "linux/$goarch" "$tmp" "$base_image" >/dev/null
	fi
	rm -f "$tmp"
}

# A cached or pulled base is only usable for the architecture being built: an
# x86_64 runner cross building ppc64le must not reuse the amd64 tag it happens
# to have. "image inspect" asks both CLIs the same question.
base_present_for_arch() {
	local got
	image_present "$base_image" || return 1
	got=$("$oci" image inspect --format '{{.Architecture}}' "$base_image" 2>/dev/null) ||
		return 1
	[ "$got" = "$(podman_arch "$1")" ]
}

# The image knows one build user, `builder` at uid 1000, but the container runs as
# whoever called it, and on GitHub's runners that is uid 1001, which the image has
# never heard of. Tools notice that nobody knows them: a dbus-daemon asked to start
# a session bus for an unknown uid refuses outright ("Could not get password
# database information for UID of current process", then a memory-allocation error
# that is not what happened), which is how a PGO training run dies before the
# program under training is even launched. So the identity is written out here: the
# image's own entries, with its `builder` replaced by one for the calling uid whose
# home is the directory the caller actually gets, mounted over /etc/passwd and
# /etc/group. The image is only asked for its files once and the result cached
# under the artifacts mount, which every job of a run shares.
identity_overlay() { # $1: tag, $2: arch, $3: dir, $4: uid, $5: gid
	local tag=$1 arch=$2 dir=$3 uid=$4 gid=$5
	[ -f "$dir/passwd" ] && [ -f "$dir/group" ] && return 0
	mkdir -p "$dir" || return 1
	"$oci" run --rm --user 0:0 "$(arch_arg "$arch")" "$tag" cat /etc/passwd \
		>"$dir/passwd.tmp" || die "could not read $tag:/etc/passwd"
	"$oci" run --rm --user 0:0 "$(arch_arg "$arch")" "$tag" cat /etc/group \
		>"$dir/group.tmp" || die "could not read $tag:/etc/group"
	# The image's builder is kept out of the way rather than duplicated, so that
	# the one name the build might ask for by name is the caller too.
	awk -F: -v uid="$uid" '$1 != "builder" && $3 != uid' \
		"$dir/passwd.tmp" >"$dir/passwd.base"
	awk -F: -v gid="$gid" '$1 != "builder" && $3 != gid' \
		"$dir/group.tmp" >"$dir/group.base"
	{
		cat "$dir/passwd.base"
		printf 'builder:x:%s:%s::/artifacts/home:/bin/sh\n' "$uid" "$gid"
	} >"$dir/passwd"
	{
		cat "$dir/group.base"
		printf 'builder:x:%s:\n' "$gid"
	} >"$dir/group"
	rm -f "$dir/passwd.tmp" "$dir/group.tmp" "$dir/passwd.base" "$dir/group.base"
}

cmd=${1:-}
arch=${2:-}

case $cmd in
name)
	[ -n "$arch" ] || die "name needs an arch"
	image_tag "$arch"
	;;
build)
	[ -n "$arch" ] || die "build needs an arch"
	tag=$(image_tag "$arch")
	ensure_base "$arch"
	echo "container.sh: building $tag (base $base_image, arch $arch)"
	exec "$oci" build \
		"$(arch_arg "$arch")" \
		--build-arg "BASE_IMAGE=$base_image" \
		--build-arg "CROSS_ARCH=${CROSS_ARCH:-}" \
		--build-arg "WITH_BOLT_TOOLS=${WITH_BOLT_TOOLS:-}" \
		--build-arg "LLVM_VERSION=$(llvm_version)" \
		--file "$containerfile" \
		--tag "$tag" \
		"$root/ci"
	;;
save)
	[ -n "$arch" ] || die "save needs an arch"
	[ -n "${3:-}" ] || die "save needs an output file"
	tag=$(image_tag "$arch")
	image_present "$tag" || die "image $tag not built"
	echo "container.sh: writing $tag -> $3"
	exec "$oci" save ${save_flags[@]+"${save_flags[@]}"} -o "$3" "$tag"
	;;
load)
	[ -n "$arch" ] || die "load needs an arch"
	[ -n "${3:-}" ] || die "load needs an input file"
	[ -f "$3" ] || die "no image archive at $3"
	tag=$(image_tag "$arch")
	echo "container.sh: loading $3 -> $tag"
	exec "$oci" load -i "$3"
	;;
run | shell)
	[ -n "$arch" ] || die "$cmd needs an arch"
	tag=$(image_tag "$arch")
	shift 2
	envargs=()
	while [ "$#" -gt 0 ] && [ "$1" != "--" ]; do
		case $1 in
		-e | --env)
			[ $# -ge 2 ] || die "$cmd: $1 needs a value"
			envargs+=(-e "$2")
			shift 2
			;;
		env=*)
			envargs+=(-e "${1#env=}")
			shift
			;;
		*) break ;;
		esac
	done
	if [ "$cmd" = shell ]; then
		set -- bash
	elif [ "${1:-}" = "--" ]; then
		shift
		[ "$#" -gt 0 ] || die "run needs a command after --"
	fi
	if ! image_present "$tag"; then
		echo "container.sh: $tag missing, building it now"
		"$root/ci/container.sh" build "$arch" >/dev/null
	fi
	mounts=()
	add_mounts() { # $1: var content, $2: mount suffix
		local -a pairs
		[ -n "$1" ] || return 0
		IFS=: read -r -a pairs <<<"$1"
		[ $((${#pairs[@]} % 2)) -eq 0 ] ||
			die "$3 must be host:dest pairs"
		for ((i = 0; i < ${#pairs[@]}; i += 2)); do
			mounts+=(-v "${pairs[i]}:${pairs[i + 1]}$2")
		done
	}
	add_mounts "${EXTRA_MOUNTS:-}" :ro EXTRA_MOUNTS
	add_mounts "${EXTRA_MOUNTS_RW:-}" "" EXTRA_MOUNTS_RW
	# $HOME inside the image belongs to the image's `builder` user, so it is not
	# writable for an arbitrary uid. Use a directory under the artifacts mount
	# instead: it is bind-mounted, caller-owned, and survives the container, so
	# abuild's config, keys and $REPODEST are all reusable between jobs.
	host_artifacts=${ARTIFACTS:-$root/artifacts}
	mkdir -p "$host_artifacts/home"
	uid=${CONTAINER_UID:-$(id -u)}
	gid=${CONTAINER_GID:-$(id -g)}
	identity=$host_artifacts/identity/$uid-$gid
	identity_overlay "$tag" "$arch" "$identity" "$uid" "$gid"
	# The repository's address *inside* the container. Both the recipe
	# ($_repo in the APKBUILD) and ci/abuild-phase.sh reach it through
	# REPO_ROOT, so the mount point is written here once rather than assumed in
	# three places that would each silently keep working at /work and break
	# together anywhere else.
	repo_mount=/work
	exec "$oci" run --rm \
		"$(arch_arg "$arch")" \
		${run_ns[@]+"${run_ns[@]}"} \
		--user "$uid:$gid" \
		--workdir "$repo_mount" \
		-v "$root:$repo_mount" \
		-v "${DISTDIR:-$root/distfiles}:/distfiles" \
		-v "$host_artifacts:/artifacts" \
		-v "$identity/passwd:/etc/passwd:ro" \
		-v "$identity/group:/etc/group:ro" \
		-e DISTDIR=/distfiles \
		-e ARTIFACTDIR=/artifacts \
		-e REPO_ROOT="$repo_mount" \
		-e HOME=/artifacts/home \
		-e ABUILD_USERDIR=/artifacts/home/.abuild \
		${envargs[@]+"${envargs[@]}"} \
		${mounts[@]+"${mounts[@]}"} \
		"$tag" "$@"
	;;
-h | --help | '')
	awk 'NR > 2 { if (!/^#/) exit; sub(/^# ?/, ""); print }' "$0"
	;;
*)
	die "unknown command '$cmd' (try --help)"
	;;
esac
