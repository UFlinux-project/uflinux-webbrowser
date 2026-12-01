#!/bin/sh
# Check the pinned GNOME theme against the Firefox this recipe builds, the way
# scripts/check-prefs.sh checks the preferences.
#
#   usage: check-theme.sh <unpacked-firefox-tree> <unpacked-theme-tree>
#
# Both arguments are the unpacked directories in $srcdir; ci/abuild-phase.sh runs
# this after prepare(), where they exist and where a failure still costs a prepare
# job rather than a two-hour build.
#
# A theme and a browser that drift apart do not complain. Chrome CSS rules whose
# selectors no longer match simply do not apply, so the shipped symptom is a urlbar
# that looks unstyled rather than an error, and the first guess is that the theme is
# broken. Everything here is aimed at that silence.
set -eu

fail=0
bad() {
	printf '  FAIL  %s\n' "$*" >&2
	fail=1
}
ok() { printf '  ok    %s\n' "$*"; }
note() { printf '  note  %s\n' "$*"; }

firefox=${1:-}
theme=${2:-}
if [ ! -d "$firefox" ] || [ ! -d "$theme" ]; then
	echo "usage: check-theme.sh <unpacked-firefox-tree> <unpacked-theme-tree>" >&2
	exit 2
fi

here=$(cd -- "$(dirname -- "$0")" && pwd)
vendor=$here/../aports/uflinux-webbrowser/vendor-prefs.js

# 1. The theme's version has to be the browser's major.
#
# Upstream versions the theme after the Firefox it supports and keeps older releases
# as tags for exactly this; the newest tag is written against the newest markup. The
# theme carries no machine-readable version of its own (its README describes support
# in prose), so the tag it was fetched as, which is the directory name GitHub gave the
# archive, is all there is to compare.
version_file=$firefox/browser/config/version.txt
if [ ! -f "$version_file" ]; then
	echo "check-theme: $version_file is missing, so this is not a Firefox tree" >&2
	exit 2
fi
firefox_major=$(cut -d. -f1 <"$version_file")
theme_name=$(basename "$theme")
theme_major=${theme_name##*firefox-gnome-theme-}
if [ "$theme_major" = "$theme_name" ]; then
	bad "$theme is not a firefox-gnome-theme-<version> tree, so its version cannot be checked"
elif [ "$theme_major" != "$firefox_major" ]; then
	bad "theme $theme_name is for Firefox $theme_major, this build is Firefox $(cat "$version_file").
        Upstream's tags are named after the Firefox each one supports: use v$firefox_major.
        Chrome CSS that no longer matches does not fail, it stops applying, which is why
        the browser reads as unstyled rather than as broken."
else
	ok "theme $theme_name matches the Firefox major it is painted against ($firefox_major)"
fi

# 2 + 3, in python: both are about the shape of a file, and doing them with grep
# against a comment grammar is how a check starts passing for the wrong reason.
python3 - "$theme" "$vendor" <<'PY' || fail=1
import os
import re
import sys

theme, vendor = sys.argv[1], sys.argv[2]


def statements(path):
    """The file with comments removed, one line per remaining statement."""
    text = open(path, encoding="utf-8").read()
    text = re.sub(r"/\*.*?\*/", "", text, flags=re.S)
    return [line.strip() for line in text.splitlines() if line.strip()]


failed = False

# The APKBUILD appends an @import of its own file to the theme's entry points, which
# is legal only while nothing but @import statements precedes it: CSS ignores an
# @import that follows a rule. Upstream's files are import-only today; this makes
# that a fact the build knows rather than an assumption it inherits.
for entry in ("userChrome.css", "userContent.css"):
    path = os.path.join(theme, entry)
    if not os.path.isfile(path):
        print(f"  FAIL  {entry} is missing, so the launcher's @import resolves to nothing")
        failed = True
        continue
    rest = [line for line in statements(path) if not line.startswith("@import")]
    if rest:
        print(f"  FAIL  {entry} holds more than comments and @imports ({rest[0][:60]}...), "
              "so an appended @import would be ignored and our chrome rules never load")
        failed = True
    else:
        print(f"  ok    {entry} holds only comments and @imports, so appending one is legal")

# Every pref the theme declares a requirement in configuration/user.js has to be a
# default we ship. This is the check that would have caught the black icons: the
# theme's user.js lists what it needs to work at all, we deliberately do not package
# that file (a user.js becomes profile state, and a pref already set in a profile
# outranks a later package's default), and nothing but this comparison notices when
# upstream adds a sixth requirement.
userjs = os.path.join(theme, "configuration", "user.js")
if not os.path.isfile(userjs):
    print("  note  configuration/user.js is gone from the theme; the requirements it "
          "carried are ours to keep current by hand now")
elif not os.path.isfile(vendor):
    print(f"  FAIL  {vendor} is missing, so the theme's requirements cannot be compared")
    failed = True
else:
    required = dict(re.findall(r'user_pref\("([^"]+)",\s*(.+?)\);',
                               open(userjs, encoding="utf-8").read()))
    shipped = dict(re.findall(r'(?<!\w)pref\("([^"]+)",\s*(.+?)\);',
                              open(vendor, encoding="utf-8").read()))
    for name, value in sorted(required.items()):
        want, have = value.strip(), shipped.get(name)
        if have is None:
            print(f"  FAIL  the theme requires {name} and vendor-prefs.js does not set it")
            failed = True
        elif have.strip() != want:
            print(f"  FAIL  the theme requires {name} = {want}, vendor-prefs.js sets {have.strip()}")
            failed = True
        else:
            print(f"  ok    the theme's requirement {name} = {want} ships as a default")

sys.exit(1 if failed else 0)
PY

# 4. A theme that stopped using SVG context properties would make one of our vendor
#    prefs a comment rather than a requirement. Reported, not failed: nothing breaks
#    when the theme stops needing it, but the comment that explains the pref does.
if grep -rq "context-properties" "$theme/theme" 2>/dev/null; then
	count=$(grep -rc "context-properties" "$theme/theme" 2>/dev/null |
		awk -F: '{s += $NF} END {print s}')
	ok "the theme reads SVG context properties in $count place(s), as the vendor pref expects"
else
	note "the theme no longer uses context-properties; svg.context-properties.content.enabled
        in vendor-prefs.js may no longer be the reason the icons paint"
fi

if [ "$fail" -ne 0 ]; then
	echo "check-theme: the theme and this Firefox do not agree" >&2
	exit 1
fi
echo "check-theme: ${theme_name:-the theme} is consistent with Firefox $firefox_major"
