#!/bin/sh
# Check what the launcher does before the browser starts.
#
# The GNOME theme only applies if the launcher seeds the profile the browser is
# about to use, and which profile that is depends on profiles.ini: which of the
# roots holds it, and which of the three formats that file has ever used. None of
# that needs a browser, so this runs the real launcher against a stub that records
# its arguments and a set of synthetic homes, one per shape a real install has.
# It costs a fraction of a second, which is the point: the theme silently stopped
# working once already, because nothing checked where the launcher looked.
#
# Usage: test-launcher.sh <path/to/launcher>     # the launcher as packaged
#
# Exits non-zero when a case seeded the wrong profile, seeded nothing, or pinned
# the browser to a profile it did not seed.

set -eu

launcher=${1:?usage: test-launcher.sh <path/to/launcher>}
[ -f "$launcher" ] || {
	echo "test-launcher: $launcher does not exist" >&2
	exit 2
}

work=$(mktemp -d 2>/dev/null) || work=${TMPDIR:-/tmp}/test-launcher.$$
mkdir -p "$work"
cleanup() { rm -rf "$work"; }
trap 'cleanup' EXIT INT TERM

# The stub stands in for /usr/lib/uflinux-webbrowser/firefox; the theme tree is
# two files, because the launcher only ever writes an @import of them.
mkdir -p "$work/appdir" "$work/theme"
# shellcheck disable=SC2016  # expanded by the stub, not by this shell
printf '%s\n' '#!/bin/sh' 'printf "%s\n" "$@" >"$ARGV_FILE"' >"$work/appdir/firefox"
chmod +x "$work/appdir/firefox"
printf '@import "nothing.css";\n' >"$work/theme/userChrome.css"
printf '@import "nothing.css";\n' >"$work/theme/userContent.css"

fail=0
ok() { printf '  ok    %s\n' "$*"; }
bad() {
	printf '  FAIL  %s\n' "$*"
	fail=$((fail + 1))
}

# run <case> <home> [launcher option...]
run() {
	name=$1
	home=$2
	shift 2
	rm -f "$work/$name.argv"
	mkdir -p "$home"
	env HOME="$home" \
		MOZ_FIREFOX_PROFILE="${MOZ_FIREFOX_PROFILE:-}" \
		UFLINUX_WEBBROWSER_APPDIR="$work/appdir" \
		UFLINUX_WEBBROWSER_THEME_DIR="$work/theme" \
		ARGV_FILE="$work/$name.argv" \
		XDG_CONFIG_HOME="$home/.config" \
		"$launcher" "$@" >/dev/null 2>&1 || true
}

# seeded <profile>: the launcher left a theme import there
seeded() { [ -s "$1/chrome/userChrome.css" ]; }

# pinned <case>: the launcher named the profile in the browser's arguments
pinned() { grep -qx -- '--profile' "$work/$1.argv" 2>/dev/null; }

# ---------------------------------------------------------------------------
# A first launch: no root, no profiles.ini, nothing for the browser to pick but
# the profile we write for it.
home=$work/first/home
run first "$home" --version
if seeded "$home/.mozilla/firefox/default-release"; then
	ok "first launch seeds the profile it registers"
else
	bad "first launch left no theme in the profile it registered"
fi
if pinned first && grep -qx -- '--version' "$work/first.argv"; then
	ok "first launch pins that profile and still passes options through"
else
	bad "first launch did not tell the browser which profile to use"
fi

# ---------------------------------------------------------------------------
# The registry as the browser writes it today: the default profile is named by a
# [Install…] section and its directory carries a random prefix.
home=$work/pointer/home
profile=$home/.mozilla/firefox/ab12cd.default-release
mkdir -p "$profile"
printf '%s\n' '[General]' 'StartWithLastProfile=1' 'Version=2' '' \
	'[Profile0]' 'Name=default-release' 'IsRelative=1' 'Path=ab12cd.default-release' '' \
	'[InstallFE60D78845A61327]' 'Default=ab12cd.default-release' 'Locked=1' \
	>"$home/.mozilla/firefox/profiles.ini"
run pointer "$home" --version
if seeded "$profile" && ! pinned pointer; then
	ok "seeds the profile the [Install…] section points at, unpinned"
else
	bad "did not seed the profile the [Install…] section points at"
fi

# ---------------------------------------------------------------------------
# An older registry: the section marks itself as the default and no [Install…]
# section has ever been written, so the browser would choose for itself.
home=$work/legacy/home
profile=$home/.mozilla/firefox/old.default
mkdir -p "$profile"
printf '%s\n' '[General]' 'StartWithLastProfile=1' 'Version=2' '' \
	'[Profile0]' 'Name=default' 'IsRelative=1' 'Path=old.default' 'Default=1' \
	>"$home/.mozilla/firefox/profiles.ini"
run legacy "$home" --version
if seeded "$profile" && pinned legacy; then
	ok "reads a registry whose section marks itself Default=1, and pins it"
else
	bad "left a registry whose default is marked in its own section unseeded"
fi

# ---------------------------------------------------------------------------
# The same file with the line endings and spacing an editor leaves behind.
home=$work/crlf/home
profile=$home/.mozilla/firefox/spaced
mkdir -p "$profile"
printf '[General]\r\nStartWithLastProfile = 1\r\nVersion=2\r\n\r\n[Profile0]\r\nName = x\r\nIsRelative=1\r\nPath = spaced\r\n' \
	>"$home/.mozilla/firefox/profiles.ini"
run crlf "$home" --version
if seeded "$profile"; then
	ok "reads a profiles.ini with CRLF line endings and spaced keys"
else
	bad "did not read a profiles.ini with CRLF line endings"
fi

# ---------------------------------------------------------------------------
# An explicit profile, given by option or by the variable the desktop entry uses.
home=$work/option/home
run option "$home" --profile "$home/handpicked" --version
if seeded "$home/handpicked"; then
	ok "--profile seeds the profile it names"
else
	bad "--profile did not seed the profile it names"
fi

home=$work/variable/home
MOZ_FIREFOX_PROFILE=$home/byvariable
export MOZ_FIREFOX_PROFILE
run variable "$home" --version
unset MOZ_FIREFOX_PROFILE
if seeded "$home/byvariable"; then
	ok "MOZ_FIREFOX_PROFILE seeds the profile it names"
else
	bad "did not seed the profile MOZ_FIREFOX_PROFILE names"
fi

# ---------------------------------------------------------------------------
# --no-theme has to leave the profile alone, including on a first launch, where
# seeding is what would otherwise create the directory.
home=$work/notheme/home
run notheme "$home" --no-theme
if [ -e "$home/.mozilla/firefox" ]; then
	bad "--no-theme still created the profile root"
else
	ok "--no-theme creates no profile and no registry"
fi

# ---------------------------------------------------------------------------
# A seed the user edited is theirs to keep until they ask for a new one. The
# profile is written out here rather than left to a first launch, so this case
# says something about the seed and nothing about how it was found.
home=$work/edited/home
profile=$home/.mozilla/firefox/default-release
mkdir -p "$profile/chrome"
printf '%s\n' '[General]' 'StartWithLastProfile=1' 'Version=2' '' \
	'[Profile0]' 'Name=default-release' 'IsRelative=1' 'Path=default-release' '' \
	'[InstallFE60D78845A61327]' 'Default=default-release' \
	>"$home/.mozilla/firefox/profiles.ini"
printf '1\n' >"$profile/chrome/.uflinux-theme-seed"
printf '/* mine */\n' >"$profile/chrome/userChrome.css"
run edited "$home" --version
if grep -q 'mine' "$profile/chrome/userChrome.css" 2>/dev/null; then
	ok "leaves an edited theme seed alone on the next launch"
else
	bad "overwrote a theme seed the user had edited"
fi
run edited "$home" --reset-theme --version
if grep -q '@import url' "$profile/chrome/userChrome.css" 2>/dev/null; then
	ok "--reset-theme writes the seed again"
else
	bad "--reset-theme left the edited seed in place"
fi

home=$work/custom
profile="$home/O'Brien příklad"
mkdir -p "$profile/chrome"
for css in userContent.css userChrome.css; do
	printf '%s\n' '/* custom */' >"$profile/chrome/$css"
done
url="https://example.org/O'Brien"
run quotes "$home" --private-window --profile "$profile" "$url"
printf '%s\n' --private-window --profile "$profile" "$url" >"$work/expected"
if cmp -s "$work/expected" "$work/quotes.argv"; then
	ok "preserves quoted URLs, spaces, Unicode and argument order"
else
	bad "changed the browser arguments"
fi
for css in userContent.css userChrome.css; do
	if grep -q custom "$profile/chrome/$css"; then
		ok "preserves existing $css without a seed stamp"
	else
		bad "overwrote $css"
	fi
done

# Upgrade both original imports without touching an opted-out sheet.
home="$work/migration/home"
profile="$home/default"
mkdir -p "$profile/chrome" "$home/.config/uflinux"
printf '1\n' >"$profile/chrome/.uflinux-theme-seed"
printf '/* palette */\n' >"$home/.config/uflinux/browser.css"
cat > "$profile/chrome/userChrome.css" <<EOF
/* Seeded by the webbrowser launcher.
 * Re-seed with --reset-theme, or delete this file to opt out.
 */
@import url("file://$work/theme/userChrome.css");
EOF
run migration "$home" --profile "$profile"
if grep -q 'uflinux-browser.css' "$profile/chrome/userChrome.css" &&
    cmp -s "$profile/chrome/uflinux-browser.css" "$home/.config/uflinux/browser.css" &&
    [ ! -e "$profile/chrome/userContent.css" ]; then
    ok "migrates only intact v1 sheets and resolves the palette"
else
    bad "v1 migration"
fi

printf 'test-launcher: %d failure(s)\n' "$fail"
[ "$fail" -eq 0 ]
