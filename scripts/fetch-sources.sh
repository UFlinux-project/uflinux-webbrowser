#!/bin/sh
# Download and verify every upstream input pinned in config/sources.lock.json.
#
# abuild downloads `source=` entries itself, but it cannot verify them against a
# lock file, and the CI `sources` job wants one place that answers "do all the
# pinned tarballs still match their recorded sha512?". This script is that place,
# and it doubles as the local prep step for an offline build.
#
# Usage:
#   fetch-sources.sh             download into $DISTDIR (default: ./distfiles) if needed
#   fetch-sources.sh --verify    only verify what is already on disk
#   fetch-sources.sh --write     print "<sha512> <name>" for each local file, for
#                                pasting back into the lock file when bumping a pin
#
# Exit status is non-zero if any file is missing or its hash does not match.

set -eu

# shellcheck disable=SC1007  # CPATH= is a per-command empty assignment, not an assignment
scriptdir=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
lockfile="$scriptdir/config/sources.lock.json"
distdir=${DISTDIR:-$scriptdir/distfiles}

verify_only=0
write_mode=0
for arg in "$@"; do
	case $arg in
	--verify) verify_only=1 ;;
	--write) write_mode=1 ;;
	-h | --help)
		sed -n '3,17p' "$0" | sed 's/^# \{0,1\}//'
		exit 0
		;;
	*)
		echo "fetch-sources: unknown argument: $arg" >&2
		exit 2
		;;
	esac
done

[ -f "$lockfile" ] || {
	echo "fetch-sources: missing $lockfile" >&2
	exit 1
}

hashtool=""
if command -v sha512sum >/dev/null 2>&1; then
	hashtool=sha512sum
elif command -v shasum >/dev/null 2>&1; then
	hashtool="shasum -a 512"
else
	echo "fetch-sources: need sha512sum or shasum" >&2
	exit 1
fi

hash_of() {
	# shellcheck disable=SC2086
	$hashtool "$1" | cut -d' ' -f1
}

# Flatten the lock file into "<name>\t<url>\t<sha512>" lines. Entries without a
# url (aports is a git commit, not a tarball) are skipped.
list=$(mktemp)
trap 'rm -f "$list"' EXIT INT TERM
python3 - "$lockfile" >"$list" <<'PY'
import json, sys
with open(sys.argv[1]) as f:
    lock = json.load(f)
for key, entry in lock.items():
    if key.startswith("$") or not isinstance(entry, dict):
        continue
    if not all(k in entry for k in ("url", "sha512", "name")):
        continue
    print("%s\t%s\t%s" % (entry["name"], entry["url"], entry["sha512"]))
PY

if [ ! -s "$list" ]; then
	echo "fetch-sources: no downloadable entries in $lockfile" >&2
	exit 1
fi

mkdir -p "$distdir"

status=0
# Read from a file, not a pipe, so that $status survives the loop.
while IFS="$(printf '\t')" read -r name url want; do
	[ -n "$name" ] || continue
	target="$distdir/$name"

	if [ "$write_mode" = 1 ]; then
		if [ -f "$target" ]; then
			printf '%s %s\n' "$(hash_of "$target")" "$name"
		else
			printf 'fetch-sources: %s not present\n' "$name" >&2
			status=1
		fi
		continue
	fi

	if [ ! -f "$target" ]; then
		if [ "$verify_only" = 1 ]; then
			printf 'MISSING  %s\n' "$name" >&2
			status=1
			continue
		fi
		printf 'fetching %s\n' "$url"
		# -f fails on 404, -L follows the GitHub archive redirects.
		if ! curl -fL --retry 3 --retry-delay 5 -o "$target.part" "$url"; then
			rm -f "$target.part"
			printf 'FAILED   %s\n' "$name" >&2
			status=1
			continue
		fi
		mv "$target.part" "$target"
	fi

	got=$(hash_of "$target")
	if [ "$got" = "$want" ]; then
		printf 'ok       %s\n' "$name"
	else
		printf 'BADHASH  %s\n         want %s\n         got  %s\n' "$name" "$want" "$got" >&2
		status=1
	fi
done <"$list"

if [ "$write_mode" = 1 ]; then
	exit "$status"
fi

if [ "$status" = 0 ]; then
	echo "all pinned sources present and verified in $distdir"
else
	echo "fetch-sources: verification failed" >&2
fi
exit "$status"
