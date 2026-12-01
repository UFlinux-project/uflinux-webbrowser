#!/bin/sh
# Assert that the sha512sums block in the APKBUILD still matches
# config/sources.lock.json.
#
# abuild verifies distfiles against the APKBUILD, and scripts/fetch-sources.sh
# verifies them against the lock file. Both are useful, but only if they cannot
# drift: a bump that updates one of the two and not the other either fails late
# (in the build job, after the container has been pulled) or, worse, silently
# builds a different tarball than the one CI just audited.
#
# Usage: check-apkbuild-sums.sh [--write]
# Exit status is non-zero on any mismatch or missing entry.
#
# --write rewrites the digests of the *local* entries (patches, prefs, the
# launcher) in place, which is what `abuild checksum` does; the pinned tarballs
# are never rewritten from here, because their sums come from the lock file and
# the lock file is what a human bumps. Useful after editing a patch, on a machine
# with no Alpine.

set -eu

scriptdir=$(cd -- "$(dirname -- "$0")/.." && pwd)
lockfile=$scriptdir/config/sources.lock.json
apkbld=$scriptdir/aports/uflinux-webbrowser/APKBUILD

[ -f "$apkbld" ] || {
	echo "check-apkbuild-sums: no APKBUILD at $apkbld" >&2
	exit 1
}

python3 - "$lockfile" "$apkbld" "${1:-}" <<'PY'
import json, re, subprocess, sys

lock_path, apk_path = sys.argv[1], sys.argv[2]
write_mode = len(sys.argv) > 3 and sys.argv[3] == "--write"
lock = json.load(open(lock_path))
text = open(apk_path).read()

# abuild writes the block as sha512sums=" ... " terminated by a quote on its own
# line; some recipes use a brace-delimited list. Accept both.
m = re.search(r'^sha512sums=([\'"])(.*?)^[ \t]*\1$', text, re.M | re.S)
if not m:
    m = re.search(r'^sha512sums=(\{)(.*?)^\}$', text, re.M | re.S)
    closer = '}'
if not m:
    sys.exit("check-apkbuild-sums: APKBUILD has no sha512sums block")
recorded = {}
for line in m.group(2).splitlines():
    line = line.strip()
    if not line or line.startswith("#"):
        continue
    digest, _, name = line.partition(" ")
    recorded[name.strip().strip('"').strip("'")] = digest.lower()

# The source= block, as a set of distfile names (the left side of `name::url`,
# or the basename for a bare url).
ms = re.search(r'^source=([\'"])(.*?)^[ \t]*\1$', text, re.M | re.S)
if not ms:
    sys.exit("check-apkbuild-sums: APKBUILD has no source block")
sources = set()
for line in ms.group(2).splitlines():
    line = line.strip().strip('"').strip("'")
    if not line or line.startswith("#"):
        continue
    sources.add(line.split("::")[0].split("/")[-1])

bad = 0

# The APKBUILD is shell, and everything above reads it as text, which cannot see
# what the shell would make of it. abuild *sources* the file, so a backtick
# inside source="..." is a command substitution and a stray `$var` is an entry
# whose distfile name changes with the version: the release that carried a
# comment with a backtick in it inside source= died in the build job, after the
# container was pulled, with "name::url: not found" and exit 127. So source it
# the way abuild does, with the variables abuild would already have set, and
# require that the list the shell evaluated is still the list that is written.
probe = subprocess.run(
    ["sh", "-c", '''
        set -e
        CARCH=x86_64
        CHOST=x86_64-alpine-linux-musl
        CBUILD=$CHOST
        CROSS_HOST=
        startdir=$(dirname "$1")
        srcdir=$startdir/src pkgdir=$startdir/pkg subpkgdir=$startdir/pkg
        . "$1"
        printf '%s\\n' $source
    ''', "check", apk_path],
    capture_output=True, text=True)
if probe.returncode != 0:
    sys.exit("check-apkbuild-sums: the APKBUILD does not source cleanly "
             "(abuild would fail the same way):\n" + probe.stderr.strip())
evaluated = {line.split("::")[0].split("/")[-1]
             for line in probe.stdout.split("\n") if line.strip()}
for name in sorted(evaluated ^ sources):
    print(f"source= evaluates differently than it reads: {name}")
    bad += 1

# Entries that are upstream tarballs, i.e. everything with a url+sha512 pair.
# A pinned entry the APKBUILD does not download (the LLVM source, which only CI
# unpacks to build llvm-bolt) is checked against the lock file by
# fetch-sources.sh alone, so it is reported rather than required here.
expected = {}
skipped = []
for key, val in lock.items():
    if not isinstance(val, dict) or "sha512" not in val or "name" not in val:
        continue
    if val["name"] not in sources:
        skipped.append(val["name"])
        continue
    expected[val["name"]] = val["sha512"].lower()

for name, digest in sorted(expected.items()):
    if name not in recorded:
        print(f"missing from APKBUILD sha512sums: {name}")
        bad += 1
    elif recorded[name] != digest:
        print(f"sha512 mismatch for {name}: APKBUILD has {recorded[name][:16]}..., "
              f"lock file has {digest[:16]}...")
        bad += 1

# Anything the APKBUILD lists that the lock file does not know about should be a
# local file (patches, prefs, the launcher). Those sums are just as easy to get
# wrong as a pinned one, and abuild only notices at unpack time, so check them
# against the tree here.
import hashlib, os
aport = os.path.dirname(apk_path)
locals_ = sorted(set(recorded) - set(expected))
changed = {}
for name in locals_:
    for cand in (name, os.path.join("patches", name)):
        path = os.path.join(aport, cand)
        if os.path.isfile(path):
            digest = hashlib.sha512(open(path, "rb").read()).hexdigest()
            if digest != recorded[name]:
                print(f"sha512 mismatch for local file {cand}: APKBUILD has "
                      f"{recorded[name][:16]}..., file has {digest[:16]}...")
                if write_mode:
                    changed[name] = digest
                else:
                    bad += 1
            break
    else:
        print(f"sha512sums lists {name}, but the aport has no such file")
        bad += 1

# A source= entry with no line in sha512sums at all: usually a patch that was
# just added. Only a local file can be summed here - a pinned tarball's digest
# comes from the lock file, which is a human edit - so the local ones are what
# --write appends, which is the half of `abuild checksum` that adding a file
# needs. The rest is still reported.
added = {}
missing_file = []
for name in sorted(sources - set(recorded) - set(expected)):
    for cand in (name, os.path.join("patches", name)):
        path = os.path.join(aport, cand)
        if os.path.isfile(path):
            added[name] = hashlib.sha512(open(path, "rb").read()).hexdigest()
            break
    else:
        missing_file.append(name)

if changed or (added and write_mode):
    # Rewrite only the lines whose file changed, in place, keeping the block's
    # own indentation and line endings: a --write run should produce a diff of
    # exactly the digests that moved.
    start, end = m.span(2)
    out = []
    indent, eol = "\t", "\n"
    for line in text[start:end].splitlines(keepends=True):
        stripped = line.strip()
        if not stripped or stripped.startswith("#"):
            out.append(line)
            continue
        _, _, fname = stripped.partition(" ")
        key = fname.strip().strip('"').strip("'")
        indent = line[:len(line) - len(line.lstrip())]
        eol = "\r\n" if line.endswith("\r\n") else "\n"
        if key in changed:
            out.append(f"{indent}{changed[key]}  {key}{eol}")
        else:
            out.append(line)
    for name, digest in sorted(added.items()):
        out.append(f"{indent}{digest}  {name}{eol}")
    with open(apk_path, "w", newline="") as fh:
        fh.write(text[:start] + "".join(out) + text[end:])
    print(f"check-apkbuild-sums: rewrote {len(changed)} and added {len(added)} "
          f"local digest(s)")

print(f"check-apkbuild-sums: {len(expected)} pinned tarball(s) and "
      f"{len(locals_) + len(added)} local file(s) verified")

# Every entry in source= must have a sum, or abuild warns and the file is
# unverified. A pinned entry missing its line was reported above, and anything
# --write just appended is by definition accounted for.
for name in sorted(sources - set(recorded) - set(expected) - set(added if write_mode else ())):
    if name in missing_file:
        print(f"source= lists {name}, but the aport has no such file")
        bad += 1
    elif not write_mode:
        print(f"source= entry has no sha512sums entry: {name}")
        bad += 1
if skipped:
    print(f"check-apkbuild-sums: not fetched by the APKBUILD: {', '.join(skipped)}")
sys.exit(1 if bad else 0)
PY
