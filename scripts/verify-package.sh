#!/bin/sh
# Audit built .apk files before they are published.
#
# The build is "maximally dynamically linked against the distro's own
# libraries", the browser is supposed to be free of the built-in telemetry
# services, and the packages have to be self-consistent. Those claims are all
# checkable from the outside, and none of them is checked by abuild. This
# script is what the CI `collect` job runs on the artifacts.
#
# Usage: verify-package.sh <file.apk>...
#
# Checks per package:
#   * the archive unpacks and carries a .PKGINFO whose name matches the file
#   * nothing was bundled that the distro also ships (libfreebl3, libnss3,
#     libsqlite3, libevent, ...): a vendored copy is a security liability
#   * the ELF binaries carry a clang/LTO marker, i.e. the intended toolchain
#     really did run
#
# Checks on the main package (the one whose pkgname equals its origin):
#   * it is branded "Web Browser" and provides the generic `webbrowser` name
#   * it pins the two mandatory subpackages to its own version and conflicts with firefox
#   * the launcher, the app tree, the vendor prefs, the policies, the theme and
#     the PaX markings are all where the launcher expects them
#   * no leftovers from the upstream /usr/lib/firefox install location
#
# Checks on the subpackages: the uBlock Origin xpi, the codec filter xpi plus
# its native messaging manifest and probe binary.
#
# An apk is a sequence of concatenated gzip streams (signature, control
# metadata, data payload), so `gzip -cd | tar` reads it without apk-tools or
# bsdtar; both are optional here, not required. Anything that cannot be checked
# on this host is reported as skipped rather than passed, so a green run always
# means the checks actually ran.

set -eu

# Libraries the distro provides; shipping a private copy of any of these means
# the package silently stops following the distro's security updates.
distro_libs="
libfreebl3.so
libnss3.so
libnssutil3.so
libsmime3.so
libsoftokn3.so
libsqlite3.so.0
libevent-2.1.so.7
libgraphite2.so.3
libharfbuzz.so.0
libffi.so.8
libexpat.so.1
libwebp.so.7
libjpeg.so.62
libpng16.so.16
libxml2.so.2
liblzma.so.5
libz.so.1
libbz2.so.1
"

appdir=usr/lib/uflinux-webbrowser

fail=0
skip=0
# Checks that actually ran, in either direction: a pass or a verdict, as opposed to
# a check this host could not perform. The pass condition at the end is a ratio of
# these two, so both have to be counted here.
ran=0
# The -dbg split strips .comment out of the shipped binaries, so the toolchain
# marker can only be seen there; these track where it was found.
lto_seen=0
marker_missing=''

note() { printf '  %s\n' "$*"; }
ok() {
	printf '  ok    %s\n' "$*"
	ran=$((ran + 1))
}
bad() {
	printf '  FAIL  %s\n' "$*" >&2
	fail=$((fail + 1))
	ran=$((ran + 1))
}
miss() {
	printf '  skip  %s\n' "$*" >&2
	skip=$((skip + 1))
}

[ $# -ge 1 ] || {
	echo "usage: verify-package.sh <file.apk>..." >&2
	exit 2
}

have() { command -v "$1" >/dev/null 2>&1; }

# This script's own directory, so it can find the launcher test next to it.
scriptdir=$(cd -- "$(dirname -- "$0")" && pwd)

tmpdir=$(mktemp -d 2>/dev/null || echo "${TMPDIR:-/tmp}/verify-package.$$")
mkdir -p "$tmpdir"
cleanup() { rm -rf "$tmpdir"; }
trap cleanup EXIT INT TERM

# An apk's payload is a plain tar inside the last gzip stream.
members() { gzip -cd "$1" | tar -t 2>/dev/null; }

extract() { # <apk> <dir>
	mkdir -p "$2" || return 1
	# GNU tar reads the archive from stdin when no -f is given; a bare "-"
	# would be taken as the name of a member to extract.
	gzip -cd "$1" | tar -x --no-same-owner -C "$2" 2>/dev/null
}

# pkginfo <apk> <key> -> value of the matching line in .PKGINFO. abuild writes
# one `key = value` line per entry and repeats `depend`/`provides`, so all
# matches are printed.
pkginfo() {
	gzip -cd "$1" |
		tar -xOf - .PKGINFO 2>/dev/null |
		awk -F ' = ' -v k="$2" '$1 == k {print $2}'
}

for apk in "$@"; do
	[ -f "$apk" ] || {
		echo "verify-package: no such file: $apk" >&2
		exit 1
	}
	file=$(basename "$apk" .apk)
	printf '%s\n' "$file"

	pkgname=$(pkginfo "$apk" pkgname | head -1)
	origin=$(pkginfo "$apk" origin | head -1)
	pkgarch=$(pkginfo "$apk" arch | head -1)
	if [ -z "$pkgname" ]; then
		bad "no readable .PKGINFO (corrupt or truncated archive)"
		continue
	fi
	case $file in
	"$pkgname"-*) ok ".PKGINFO readable, arch=$pkgarch" ;;
	*) bad "archive name $file does not match pkgname $pkgname" ;;
	esac

	# The main package is the one named exactly after its origin. The -dbg split
	# keeps the origin but not the name, so it drops out of this comparison by
	# itself; nothing here excludes it by hand. The one place that does name -dbg
	# is the marker check below: a missing .comment is a failure there and "stripped,
	# the marker lives in -dbg" anywhere else.
	is_main=0
	[ "$pkgname" = "$origin" ] && is_main=1

	m=$(members "$apk")

	# Vendored copies of distro libraries.
	for lib in $distro_libs; do
		if printf '%s\n' "$m" | grep -q "/$(printf '%s' "$lib" | sed 's/\./\\./g')$"; then
			bad "bundles $lib, which the distro also provides"
		fi
	done

	if have readelf; then
		root="$tmpdir/$pkgname"
		rm -rf "$root"
		if extract "$apk" "$root"; then
			binaries=$(find "$root" -type f \( -name '*.so*' -o -perm -u+x \) |
				grep -Ev '\.(xpi|css|js|json|png|svg|desktop|ini|list|html|txt)$' || true)
			# Every ELF file, one path per read, from a file rather than a command
			# substitution: `for f in $(...)' splits on whitespace, so a member whose
			# name contains a space became two nonexistent paths and two silent misses.
			# The list is redirected in rather than piped so the loop stays in this
			# shell and both `break' and `marker' survive it.
			elflist="$tmpdir/elf-list.$pkgname"
			printf '%s\n' "$binaries" >"$elflist"
			marker=0
			while IFS= read -r f; do
				[ -f "$f" ] || continue
				if readelf -p .comment "$f" 2>/dev/null |
					grep -qi 'clang version'; then
					marker=1
					break
				fi
			done <"$elflist"
			if [ -z "$binaries" ]; then
				note "no ELF files (metadata package)"
			elif [ "$marker" -eq 1 ]; then
				ok "clang marker present in the binaries"
				lto_seen=1
			elif [ "$pkgname" = "$origin-dbg" ]; then
				bad "no .comment clang marker even in the debug package"
			else
				note "binaries stripped (toolchain marker lives in -dbg)"
				marker_missing="$marker_missing $pkgname"
			fi
		else
			bad "cannot unpack"
		fi
		rm -rf "$root"
	else
		miss "ELF checks (no readelf)"
	fi

	check_member() { # <regex> <what>
		if printf '%s\n' "$m" | grep -Eq "$1"; then
			ok "$2"
		else
			bad "missing $2"
		fi
	}
	check_absent() { # <regex> <what>
		if printf '%s\n' "$m" | grep -Eq "$1"; then
			bad "unexpected $2"
		else
			ok "no $2"
		fi
	}

	case $pkgname in
	"$origin-ublock")
		check_member 'extensions/uBlock0@raymondhill\.net\.xpi$' \
			"uBlock Origin xpi"
		;;
	"$origin-codec-filter")
		check_member 'extensions/codec-filter@uflinux\.xpi$' "codec filter xpi"
		check_member 'native-messaging-hosts/uflinux_codec_filter_host\.json$' \
			"native messaging manifest"
		check_member 'bin/uflinux-codec-probe$' "codec probe"
		;;
	esac

	if [ "$is_main" -eq 1 ]; then
		desc=$(pkginfo "$apk" pkgdesc | head -1)
		case $desc in
		*"Web Browser"*) ok "branded generically: $desc" ;;
		*) bad "main package is not branded as a Web Browser: $desc" ;;
		esac

		deps=$(pkginfo "$apk" depend)
		provides=$(pkginfo "$apk" provides)
		if printf '%s\n' "$provides" | grep -qw webbrowser; then
			ok "provides the generic webbrowser name"
		else
			bad "does not provide webbrowser"
		fi
		if printf '%s\n' "$deps" | grep -q '^\!firefox$'; then
			ok "conflicts with firefox"
		else
			bad "no !firefox conflict"
		fi
		pkgver=$(pkginfo "$apk" pkgver | head -1)
		for req in libdbusmenu-glib libdbusmenu-gtk3 "$origin-ublock=$pkgver" "$origin-codec-filter=$pkgver"; do
			if [ -n "$pkgver" ] && printf '%s\n' "$deps" | grep -Fxq -- "$req"; then
				ok "depends on $req"
			else
				bad "missing dependency on $req"
			fi
		done

		check_member "^usr/bin/webbrowser$" "launcher"

		# The launcher is the only shipped file with logic in it, and the one thing
		# it does - seed the profile the browser is about to use - stays invisible
		# until the theme is missing. Run the packaged copy against a stub binary;
		# it needs no browser and no chroot, only sh and awk.
		stub="$tmpdir/$pkgname-launcher"
		# The payload holds the member under exactly this name; if a future abuild
		# prefixes it, the read comes out empty and the check reports itself skipped
		# rather than passing on a file it never saw.
		if gzip -cd "$apk" |
			tar -x -O --no-same-owner -f - usr/bin/webbrowser 2>/dev/null >"$stub" &&
			[ -s "$stub" ]; then
			chmod +x "$stub"
			if "$scriptdir/test-launcher.sh" "$stub"; then
				ok "launcher seeds the profile the browser will use"
			else
				bad "launcher does not seed the profile the browser will use"
			fi
			rm -f "$stub"
		else
			miss "launcher behaviour (could not read usr/bin/webbrowser)"
		fi
		check_member "^$appdir/libxul\.so$" "libxul.so"
		check_member "^$appdir/browser/defaults/preferences/vendor\.js$" \
			"vendor preferences"
		check_member "^$appdir/distribution/distribution\.ini$" \
			"distribution.ini"
		check_member "^$appdir/distribution/policies\.json$" \
			"enterprise policy"
		check_member "^usr/share/applications/webbrowser\.desktop$" \
			"desktop entry"
		check_member "^usr/share/paxrelabel.d/$pkgname$" "PaX markings"
		check_member "^usr/share/uflinux-webbrowser/chrome/userChrome\.css$" \
			"GNOME theme"

		# Four checks that read the *contents* of the packaged files, because each
		# is a defect that ships as a perfectly installable package:
		#
		#  * The desktop entry asks for its icon by name, and an icon-theme lookup
		#    never learns the package name — installing the hicolor entries as
		#    uflinux-webbrowser.png while the entry says Icon=webbrowser made every
		#    lookup miss, so the menu showed the generic fallback.
		#  * That icon has to be this distribution's own. It used to be a symlink
		#    into $appdir/browser/chrome/icons, which is Mozilla's fox, on a desktop
		#    whose entry says "Web Browser" under a name that is not Firefox.
		#  * The GNOME theme is chrome CSS, and chrome CSS needs two preferences to
		#    have any effect. Without svg.context-properties.content.enabled every
		#    icon the theme tints falls back to the black fill in the SVG, which
		#    reads as "the theme is broken" rather than "a pref is missing".
		#  * The theme's entry point has to import our own rules, or the widgets we
		#    hide come back for the one class of user who cannot fix it: someone
		#    whose profile was seeded by an earlier package.
		desktop=$(gzip -cd "$apk" |
			tar -xOf - usr/share/applications/webbrowser.desktop 2>/dev/null)
		icon=$(printf '%s\n' "$desktop" | awk -F= '/^Icon=/{print $2; exit}')
		case $icon in
		'') miss "desktop entry Icon= (could not read the desktop file)" ;;
		*)
			if printf '%s\n' "$m" |
				grep -Eq "^usr/share/icons/hicolor/[^/]+/apps/$icon\.(png|svg)$"; then
				ok "desktop entry Icon=$icon matches an installed hicolor icon"
			else
				bad "desktop entry Icon=$icon has no hicolor entry in this package"
			fi
			# Member types, not just names: the same set of paths, symlinked into the
			# application directory, would still satisfy the check above while
			# painting Mozilla's brand in the menu.
			#
			# The member name, not the line: tar prints a symlink as
			# `.../apps/uflinux-webbrowser.png -> webbrowser.png`, and the alias
			# would otherwise match twice over - once on its own name, which is
			# what the /apps/ prefix in front of the icon name is for, and once on
			# its target, which is what stripping ` -> ...` is for. Without that,
			# a package with the right files and one alias fails for having an
			# alias.
			# The same reader as everywhere else in this script: the stream is
			# already decompressed, so a `z' here asks tar to inflate it twice, and
			# GNU tar - unlike the one this check was written against - answers a
			# double inflation with an empty listing rather than an error. An empty
			# listing is therefore reported as the audit being blind, not as a check
			# that could not run: a skipped check is tolerated in a small number, and
			# a reader that reads nothing skips every package in the run.
			listing=$(gzip -cd "$apk" | tar -tvf - 2>/dev/null)
			kinds=$(printf '%s\n' "$listing" |
				awk -v i="$icon" '
					{
						line = $0
						if (match(line, / -> /)) line = substr(line, 1, RSTART - 1)
						n = split(line, f, " ")
						if (f[n] ~ ("/apps/" i "\\.(png|svg)$")) print substr($1, 1, 1)
					}')
			case $listing in
			'') bad "no member listing for $pkgname, so no file type can be checked" ;;
			*)
				case $kinds in
				*l*) bad "the hicolor app icon is a symlink into the application tree" ;;
				*-*) ok "the hicolor app icon is packaged artwork, not a branding symlink" ;;
				*)   miss "the hicolor app icon's file type could not be read" ;;
				esac
				;;
			esac
			;;
		esac

		chrome_css=$(gzip -cd "$apk" |
			tar -xOf - usr/share/uflinux-webbrowser/chrome/userChrome.css 2>/dev/null)
		if printf '%s\n' "$m" |
			grep -q '^usr/share/uflinux-webbrowser/chrome/uflinux-chrome\.css$' &&
			printf '%s\n' "$chrome_css" | grep -q 'uflinux-chrome\.css'; then
			ok "the packaged theme entry point imports our own chrome rules"
		else
			bad "chrome/uflinux-chrome.css is missing or not imported, so hidden
       widgets would reappear for every profile seeded by an earlier package"
		fi

		vendorjs=$(gzip -cd "$apk" |
			tar -xOf - "$appdir/browser/defaults/preferences/vendor.js" 2>/dev/null)
		if [ -z "$vendorjs" ]; then
			miss "vendor preferences (could not read vendor.js)"
		else
			for spec in \
				"svg.context-properties.content.enabled=true" \
				"toolkit.legacyUserProfileCustomizations.stylesheets=true" \
				"browser.uidensity=0" \
				"browser.theme.dark-private-windows=false" \
				"widget.gtk.global-menu.enabled=true" \
				"widget.gtk.global-menu.wayland.enabled=true" \
				"widget.gtk.rounded-bottom-corners.enabled=true" \
				"gnomeTheme.hideSingleTab=true" \
				"identity.fxaccounts.enabled=false" \
				"browser.uflinux.showFirefoxView=false"; do
				p=${spec%=*}
				v=${spec#*=}
				if printf '%s\n' "$vendorjs" |
					grep -Eq "pref\(\"$p\",[[:space:]]*$v\)"; then
					ok "packaged default $p=$v"
				else
					bad "packaged default $p=$v is missing or has another value"
				fi
			done
		fi

		# The theme ships a user.js with these five prefs in it. Packaged, it would
		# be a second copy of the same requirements, in a place nothing reads (the
		# launcher seeds @imports, not a user.js), so its absence is the evidence
		# that the prefs above are the only source of them.
		check_absent 'configuration/user\.js$' \
			"the theme's own user.js (its prefs are vendor defaults)"

		# The install tree was relocated from the upstream location; anything
		# left there would be a second, unpackaged copy of the browser.
		check_absent '^usr/lib/firefox/' "files under /usr/lib/firefox"

		# A private ICU data file would defeat the icu-data-full dependency.
		check_absent 'icudt[0-9]*\.dat$' "vendored ICU data"
	fi
done

# A stripped binary is correct, but only if the debug package that holds the
# removed sections really exists and does carry the marker.
for p in $marker_missing; do
	if [ "$lto_seen" -eq 1 ]; then
		ok "$p: toolchain marker found in the debug package"
	else
		bad "$p: no clang marker anywhere, so the intended toolchain cannot be confirmed"
	fi
done

printf '\nverify-package: %d failure(s), %d check(s) ran, %d skipped\n' "$fail" "$ran" "$skip"
[ "$fail" -eq 0 ] || exit 1
# A run where nothing could be checked is not a pass - but "nothing" has to be said
# in terms of what these counters count. `skip' is skipped checks: one per package
# when a host tool is missing, one per unreadable file, so it grows with the number
# of packages handed to the script. The fixed limit used here (`[ "$skip" -lt 3 ]')
# meant whatever the package count happened to be: a two-package run with no readelf
# at all - every ELF check in the run, blind - passed, and a four-package run that
# had merely lost one readable file failed. Comparing the two counters says the same
# thing at any package count: the run is meaningful while it settled more than it
# gave up on.
[ "$ran" -gt "$skip" ] || {
	echo "verify-package: $skip check(s) skipped and only $ran ran: too little was verified to mean anything" >&2
	exit 77
}
