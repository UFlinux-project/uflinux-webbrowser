#!/bin/sh
# Run one resumable slice of the uflinux-webbrowser build inside the builder
# container, as an unprivileged user.
#
# Invoked by ci/container.sh, which mounts the repository at /work and the
# shared distfiles at /distfiles. Everything written under /artifacts survives
# the container and is picked up again by the surrounding CI job.
#
# Usage: abuild-phase.sh <abuild-phase>...
#
# abuild has no "install" phase: `fetch` downloads, `prepare` unpacks and
# patches, `build` compiles and installs into $pkgdir, and `rootpkg` re-runs
# `package` as root and writes the .apk files. Splitting a long build across
# several CI jobs therefore means repeating `build` with the object directory
# restored from the previous job, which is what the stage tarballs are for.
#
# Environment:
#   APORT             aport directory (default /work/aports/uflinux-webbrowser)
#   PHASE_ARGS        extra abuild options, e.g. "-d -F -s /distfiles"
#                     (-s matters: abuild's SRCDEST otherwise defaults to the
#                     aport and every job would re-download the tarballs)
#   RESTORE_STAGE     zstd tarball to unpack into the aport before building
#   STAGE_OUTPUT      file to write the aport object tree to after building
#   BUILD_DEADLINE    unix time to stop by; the phase is cut short, staged, and
#                     the run still counts as clean (default: no deadline)
#   APKS_OUTPUT       tar to collect finished .apk files into
#   UFLINUX_APORT_*   profile / BOLT contract, see the APKBUILD header
#
# PACKAGER_PRIVKEY must not be set in the environment: this script writes its own
# throwaway key into $ABUILD_USERDIR (see below), and abuild sources the config
# file that points at it. The release signature is applied afterwards, by
# scripts/sign-apk.sh, which passes its key explicitly with -k/-p.

set -eu
set -f

aport=${APORT:-/work/aports/uflinux-webbrowser}
artifactdir=${ARTIFACTDIR:-/artifacts}
# The repository, found through this script's own location rather than through a
# path spelled in two places: ci/container.sh mounts it at /work, and REPO_ROOT
# lets a caller put it somewhere else. Deriving it from $0 means the hook below
# cannot end up looking for its own scripts inside the Firefox tree it just
# unpacked, which is what reading a variable abuild may or may not own invites.
repo=${REPO_ROOT:-$(cd -- "$(dirname -- "$0")/.." && pwd)}
statusfile="$artifactdir/phase-status"
[ -d "$aport" ] || {
	echo "abuild-phase: no aport at $aport" >&2
	exit 1
}
[ $# -ge 1 ] || {
	echo "usage: abuild-phase.sh <abuild-phase>..." >&2
	exit 2
}

if [ -n "${PACKAGER_PRIVKEY:-}" ]; then
	echo "abuild-phase: unset PACKAGER_PRIVKEY; the builder image provides one." >&2
	exit 1
fi

# HOME has to be writable: abuild keeps $HOME/.abuild (config, packager key) and
# writes finished apks into $REPODEST, which defaults to $HOME/packages.
# ci/container.sh points HOME at a directory under the artifacts mount for that
# reason; the fallback here covers a caller that runs this script some other way.
export HOME="${HOME:-/home/builder}"
export ABUILD_USERDIR="${ABUILD_USERDIR:-$HOME/.abuild}"
export ARTIFACTDIR="$artifactdir"

# Where finished packages go has to be said out loud, not inherited.  abuild 3.18,
# new in Alpine 3.25, reads its default from /etc/abuild.conf, and that default is
# conditional: packages go under $XDG_DATA_HOME/abuild unless $HOME/packages happens
# to exist, in which case they go there.  Whether the artifacts directory of a fresh
# job contains one particular subdirectory is not a fact about where this build's
# packages belong, and on 3.25 it decided they belonged outside the artifacts mount,
# where the container's writable layer lost them: abuild created four APKs, reported
# success, and the caller found an empty directory and uploaded nothing.
export REPODEST="${REPODEST:-$HOME/packages}"
mkdir -p "$REPODEST"

# The builder image ships a maintainer string and a throwaway signing key in
# /home/builder/.abuild. Once HOME moves, that file is out of reach, and abuild
# needs both: it refuses to build without PACKAGER, and it unconditionally runs
# `abuild-sign` on control.tar.gz. Recreate them on demand, which also makes the
# script usable with a bare Alpine container.
#
# The key is throwaway for the same reason as the image's: the signature that
# matters is the EC P-384 one applied afterwards by scripts/sign-apk.sh.
if [ ! -f "$ABUILD_USERDIR/abuild.conf" ]; then
	mkdir -p "$ABUILD_USERDIR"
	printf '%s\n' \
		'PACKAGER="UFLinux <packager@uflinux.org>"' \
		'USE_SYSTEM_APK=1' \
		>"$ABUILD_USERDIR/abuild.conf"
	# -a appends PACKAGER_PRIVKEY to the config just written, -n skips the
	# passphrase prompt, -q keeps the noise down.
	abuild-keygen -a -n -q || {
		echo "abuild-phase: could not create a packager key in $ABUILD_USERDIR" >&2
		exit 1
	}
	echo "abuild-phase: bootstrapped abuild config in $ABUILD_USERDIR"
fi

complete=1
stopped_at=""
deadline=${BUILD_DEADLINE:-0}

remaining_seconds() {
	[ "${deadline:-0}" -gt 0 ] || return 0
	now=$(date +%s)
	[ "$now" -lt "$deadline" ] || return 1
	secs=$((deadline - now))
	# Below a minute there is nothing worth starting.
	[ "$secs" -gt 60 ] || return 1
	echo "$secs"
}

# PHASE_ARGS is an option list, so it is word-split on purpose; `set -f` above
# keeps abuild's own arguments from being globbed.
# shellcheck disable=SC2086
for phase in "$@"; do
	secs=$(remaining_seconds) || {
		complete=0
		stopped_at=$phase
		echo "abuild-phase: deadline reached before $phase"
		break
	}
	echo "abuild-phase: running '$phase' in $aport${secs:+ for at most ${secs}s}"
	if [ -n "${RESTORE_STAGE:-}" ] && [ -f "$RESTORE_STAGE" ]; then
		echo "abuild-phase: restoring $RESTORE_STAGE"
		tar -C "$aport" --no-same-owner --zstd -xf "$RESTORE_STAGE"
		RESTORE_STAGE=
	fi
	rc=0
	# abuild finds the recipe in the current directory, not in $APORT.
	if [ -n "${secs:-}" ]; then
		(cd "$aport" && exec timeout --kill-after=60 "${secs}s" \
			abuild ${PHASE_ARGS:-} "$phase") &
		phase_pid=$!
		wait "$phase_pid" || rc=$?
		# Stop remaining compiler children before taking the snapshot.
		kill -KILL -- "-$phase_pid" 2>/dev/null || :
		if [ "$rc" -eq 137 ] && [ "$(date +%s)" -ge "$deadline" ]; then
			rc=124
		fi
	else
		(cd "$aport" && abuild ${PHASE_ARGS:-} "$phase") || rc=$?
	fi
	if [ "$rc" -ne 0 ] && { [ "$phase" != build ] || [ -z "$secs" ] || [ "$rc" -ne 124 ]; }; then
		echo "abuild-phase: $phase failed (exit $rc)" >&2
		exit "$rc"
	fi
	if [ "$rc" -ne 0 ]; then
		complete=0
		stopped_at=$phase
		echo "abuild-phase: deadline reached during $phase"
	fi

	# Once the tree is unpacked and patched, it can answer the one question this
	# recipe cannot answer about itself: whether every name in vendor-prefs.js and
	# policies.json still exists in this Firefox. Both files are pure defaults, so
	# a name upstream stopped knowing is not an error at runtime, it is a silent
	# nothing - the way a version bump quietly re-enables something. $srcdir is
	# already here and python3 is already installed for the build, so this costs
	# one walk of the pref lists.
	#
	# `set -f` is on for the phases, so each tree is looked for with a glob inside a
	# region that lifts it.
	if [ "$phase" = prepare ] && [ "$rc" -eq 0 ]; then
		# Which of the unpacked directories is the browser. `-name 'firefox-*'
		# -print -quit` was the first answer and it is wrong: the theme unpacks
		# beside the source as firefox-gnome-theme-<version>, matches the same
		# name, and find reports entries in directory order rather than sorted,
		# so the same recipe passed on one architecture and failed on another.
		# The marker file is what makes a Firefox tree, so that is the question
		# each candidate is asked. Globbed rather than found, and this is the one
		# place the `set -f` above is lifted: a for-loop over find's output
		# breaks on a space in a path, and a srcdir path has no business
		# containing one but that is a rule about someone else's tooling.
		src=
		set +f
		for candidate in "$aport"/src/*; do
			if [ -f "$candidate/modules/libpref/init/StaticPrefList.yaml" ]; then
				src=$candidate
				break
			fi
		done
		set -f
		if [ -n "$src" ]; then
			"$repo/scripts/check-prefs.sh" "$src" || {
				echo "abuild-phase: vendored prefs or policies name things this Firefox does not define" >&2
				exit 1
			}
		else
			echo "abuild-phase: no unpacked tree after prepare, prefs not checked" >&2
		fi

		# The theme gets the same treatment one tree over: it is pinned by a
		# version number that has to agree with the Firefox above, and the way it
		# disagrees is silence. Found by its own marker rather than by name for the
		# same reason as the browser tree: the theme unpacks as
		# firefox-gnome-theme-<version>, which is a firefox-* name too.
		theme=
		set +f
		for candidate in "$aport"/src/*; do
			if [ -f "$candidate/theme/gnome-theme.css" ]; then
				theme=$candidate
				break
			fi
		done
		set -f
		if [ -n "$theme" ] && [ -n "$src" ]; then
			"$repo/scripts/check-theme.sh" "$src" "$theme" || {
				echo "abuild-phase: the pinned theme does not match this Firefox" >&2
				exit 1
			}
		elif [ -z "$theme" ]; then
			echo "abuild-phase: no unpacked theme tree, the theme was not checked" >&2
		fi
	fi

	[ "$rc" -eq 0 ] || break
done

if [ -n "${STAGE_OUTPUT:-}" ]; then
	tar -C "$aport" --exclude='./pkg' --exclude='*/.mozbuild/logs' \
		--use-compress-program='zstd -T2 -3' -cf "$STAGE_OUTPUT.partial" src
	mv "$STAGE_OUTPUT.partial" "$STAGE_OUTPUT"
fi

# abuild writes apks into $REPODEST/<repo>/<arch>/, with $REPODEST set above. The
# file name itself has no arch in it, so collect them under a fixed tar with the
# arch from the directory spliced into the name: the release job unpacks every
# arch's packages side by side, and without that they would overwrite one another.
if [ -n "${APKS_OUTPUT:-}" ]; then
	apkstage="$artifactdir/apks-stage"
	rm -rf "$apkstage"
	mkdir -p "$apkstage"
	# busybox find has no -printf, and the paths look like
	# ./x86_64/uflinux-webbrowser-153.8.0-r1.apk once $repo is stripped.
	find "$REPODEST" -name '*.apk' |
		while read -r apk; do
			apkarch=$(basename "$(dirname "$apk")")
			cp -f "$apk" "$apkstage/$(basename "$apk" .apk).$apkarch.apk"
		done
	if [ -n "$(ls -A "$apkstage")" ]; then
		(cd "$apkstage" && tar --create --file="$APKS_OUTPUT" .)
	elif [ "$complete" = 1 ]; then
		# abuild exits 0 even when it wrote nothing at all, and a missing
		# artifact is a thin thing to debug: say where it was told to put them.
		echo "abuild-phase: abuild succeeded but left no apks under $REPODEST" >&2
		find "$REPODEST" >&2 | sed 's/^/  /' >&2
		rm -rf "$apkstage"
		exit 1
	else
		echo "abuild-phase: stopped before an apk was created, nothing to collect"
	fi
	rm -rf "$apkstage"
fi

{
	echo "complete=$complete"
	[ -z "$stopped_at" ] || echo "stopped_at=$stopped_at"
} >"$statusfile"
echo "abuild-phase: done (complete=$complete)"
