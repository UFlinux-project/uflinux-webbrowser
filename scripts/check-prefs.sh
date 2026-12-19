#!/bin/sh
# Verify every preference name in vendor-prefs.js and every policy name in
# policies.json against an unpacked Firefox source tree.
#
# Why this exists: both files are pure defaults - a name that upstream does not
# know is not an error at runtime, it is silently nothing. A pref that stopped
# existing turns a "feature is off" default into "feature is on and nobody says
# so", which is exactly how a Firefox bump quietly re-enables sponsored content.
# The only way to notice is to compare the names against the tree that is about
# to be built, so this script does that and nothing else.
#
# Usage:
#   scripts/check-prefs.sh <firefox-source-dir>
#
# The source dir is what abuild unpacks the pinned tarball into (the APKBUILD's
# $srcdir/firefox-<pkgver>), so any of these work:
#   ./scripts/check-prefs.sh /tmp/firefox-153.9.0
#   abuild unpack && ./scripts/check-prefs.sh "$SRCDIR/firefox-$(pkgver)"
#
# Exit status: 0 when every name exists, 1 when any name is unknown, 2 on a usage
# error. Names that are deliberately kept although absent (forward compatibility,
# or parity with the distro's own defaults file) are listed in KNOWN_ABSENT below
# and reported separately instead of failing the run.
set -eu

scriptdir=$(cd -- "$(dirname -- "$0")" && pwd)
root=$(cd -- "$scriptdir/.." && pwd)
aport=$root/aports/uflinux-webbrowser

if [ $# -ne 1 ] || [ ! -d "$1" ]; then
	echo "usage: $0 <firefox-source-dir>" >&2
	exit 2
fi
src=$(cd -- "$1" && pwd)
[ -f "$src/modules/libpref/init/StaticPrefList.yaml" ] || {
	echo "check-prefs: $src has no StaticPrefList.yaml - not a Firefox source tree" >&2
	exit 2
}

exec python3 - "$src" "$aport/vendor-prefs.js" "$aport/policies.json" <<'PY'
import json
import os
import re
import sys

src, pref_file, policy_file = sys.argv[1], sys.argv[2], sys.argv[3]

# Kept although this major does not define them: (name, why). Anything absent and
# unlisted here fails the run - and so does an entry here that the vendor file no
# longer declares, because an excuse for a pref that is not set is how a removed
# default keeps looking deliberate after the reason for it was deleted.
KNOWN_ABSENT = {
    # Mirrored verbatim from the distro's firefox-defaults.js so the two files
    # cannot disagree; the browser ignores an unknown default.
    "browser.tabs.firefox-view": "parity with the distro defaults file",
    "browser.tabs.vertical": "parity with the distro defaults file",
    # Not Firefox's names at all, and that is the point of them: a pref Firefox has
    # never heard of is how a theme option and a distro switch are expressed on the
    # default branch. These are read by chrome CSS (@media -moz-pref), which matches
    # a name Firefox does not define exactly as well as one it does.
    "gnomeTheme.hideSingleTab": "the theme's own option, guarded by @media -moz-pref in its tabsbar.css",
    "browser.uflinux.showFirefoxView": "our own switch, read only by uflinux-chrome.css",
    "browser.uflinux.showSidebarButton": "our own switch, read only by uflinux-chrome.css",
}

# ---------------------------------------------------------------- prefs -----
# Everything the build can compile into the default or static pref branches.
corpus_files = []
for base, dirs, files in os.walk(src):
    dirs[:] = [d for d in dirs if d not in (".git", "third_party", "node_modules")]
    for name in files:
        if name == "StaticPrefList.yaml" or name in (
            "all.js",           # modules/libpref/init
            "firefox.js",       # browser/app/profile
        ):
            corpus_files.append(os.path.join(base, name))

names = set()
static_name = re.compile(r"^-\s+name:\s+(\S+)")
dynamic_pref = re.compile(r"""(?:^|\s)(?:pref|lockPref|user_pref)\(\s*["']([^"']+)["']""")
for path in corpus_files:
    with open(path, encoding="utf-8", errors="replace") as fh:
        for line in fh:
            m = static_name.match(line) or dynamic_pref.search(line)
            if m:
                names.add(m.group(1))

wanted = re.findall(r"""^pref\(\s*["']([^"']+)["']""", open(pref_file, encoding="utf-8").read(), re.M)
duplicate = sorted(n for n in set(wanted) if wanted.count(n) > 1)
if duplicate:
    sys.exit("duplicate vendor preferences: " + ", ".join(duplicate))
missing = sorted(set(wanted) - names)
expected = [n for n in missing if n in KNOWN_ABSENT]
unexpected = [n for n in missing if n not in KNOWN_ABSENT]
# An excuse with nothing to excuse: on the deliberate-absence list, no longer
# declared. Fails the run, so the list cannot accumulate the defaults some earlier
# revision stopped shipping.
stale = sorted(set(KNOWN_ABSENT) - set(wanted))

print("check-prefs: tree %s" % src)
print("check-prefs: %d pref names declared in %d files" % (len(names), len(corpus_files)))
print("check-prefs: %d of %d vendor prefs verified" % (len(wanted) - len(missing), len(set(wanted))))
for name in expected:
    print("  kept-although-absent  %-62s (%s)" % (name, KNOWN_ABSENT[name]))
for name in unexpected:
    print("  MISSING               %s" % name)
for name in stale:
    print("  EXCUSE-UNUSED         %s (on the deliberate-absence list, not declared)" % name)

# ------------------------------------------------------------- policies -----
schema_path = os.path.join(
    src, "browser/components/enterprisepolicies/schemas/policies-schema.json"
)
policy_missing = []
if os.path.exists(schema_path):
    schema = json.load(open(schema_path, encoding="utf-8"))
    declared = set(schema.get("properties", {}))
    # Every key of the policies object, with no exemption for a leading underscore.
    # The engine walks JSON.parse(file).policies and reports any name the schema does
    # not declare as "Unknown policy: <name>" on about:policies' Errors tab, an
    # underscore-prefixed one exactly like any other - policies.json says so itself.
    # Skipping _-prefixed keys here waved through precisely the typo the file warns
    # about (a misspelled _DNSOverHTTPS, say) by calling it a comment. Comments live
    # outside the policies object, where the engine never looks, which is why the
    # file's own "_comment" key is not in this list and needs no exemption.
    used = list(json.load(open(policy_file, encoding="utf-8"))["policies"])
    policy_missing = sorted(k for k in used if k not in declared)
    print("check-prefs: %d of %d policy names verified" % (
        len(used) - len(policy_missing), len(used)))
    for name in policy_missing:
        print("  MISSING               %s" % name)
else:
    print("check-prefs: no policies-schema.json in this tree, policies not checked")

sys.exit(1 if unexpected or policy_missing or stale else 0)
PY
