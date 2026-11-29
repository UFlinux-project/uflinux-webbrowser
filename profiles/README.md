# `profiles/` — committed PGO + BOLT training profiles

One archive per BOLT arch:

```
profiles/webbrowser-x86_64.tar.gz
profiles/webbrowser-aarch64.tar.gz
```

Each contains the *output of one training run*, not anything compiled:

| File | Produced by | Used by |
| --- | --- | --- |
| `merged.profdata` | `./mach python build/pgo/profileserver.py` (clang `-fprofile-generate`) | `--with-pgo-profile-path` on the final ThinLTO build |
| `jarlog` | same profileserver run (`JARLOG_FILE`) | `--with-pgo-jarlog`, order of startup JS in the omni jar |
| `firefox.fdata` | `merge-fdata firefox.fdata.*` after the instrumented training pages | `llvm-bolt firefox --data=…` |
| `libxul.so.fdata` | same, for `libxul.so` (most of the hot code lives here) | `llvm-bolt libxul.so --data=…` |
| `MANIFEST` | `scripts/pack-profiles.sh` | staleness check, see below |

## Why the profiles are committed at all

Training is expensive: the instrumented build, the profileserver pass and the
BOLT training runs roughly double the wall time of the optimised build. A
GitHub Actions job dies at 6 h, and the release pipeline (`.github/workflows/
build.yml`) has to fit the whole x86_64/aarch64 chain — instrumented build is
skipped, ThinLTO link, BOLT apply, `abuild package`, sign — inside that
budget. So the release build **replays** these profiles instead of
regenerating them:

```
UFLINUX_APORT_PROFILE_REPLAY=1
UFLINUX_APORT_PROFILES=<dir unpacked from profiles/webbrowser-$CARCH.tar.gz>
UFLINUX_APORT_BOLT_DIR=<dir containing llvm-bolt + merge-fdata>   # build-bolt job
```

With `UFLINUX_APORT_PROFILE_REPLAY=1` the APKBUILD goes straight to
`--enable-profile-use=cross` + `llvm-bolt --data=…`, and never runs
`scripts/train.sh`.

## How they are regenerated

`.github/workflows/refresh-profiles.yml` (manual dispatch + weekly, x86_64 and
aarch64 only — BOLT has no other backend in the pinned LLVM 22.1.3 and cannot
be trained under qemu-user):

1. build with `--enable-profile-generate=cross`, `mach package`
2. `llvm-bolt --instrument` over `dist/firefox/firefox` and `libxul.so`
3. `scripts/train.sh --objdir … --pkg-dist … --out … --with-bolt`
   (profileserver + the local fixtures in `scripts/train-pages/`)
4. `scripts/pack-profiles.sh <arch> <out>` → overwrite this directory
5. open a PR with the changed archives

Nothing on the release path runs steps 1–4.

## The staleness rule (exit 3)

`MANIFEST` records `firefox_version`, `patchset_sha256`, `llvm_version`,
`bolt_version` and `created`. `patchset_sha256` is reproducible: sha256 over
the concatenation of `aports/uflinux-webbrowser/patches/*.patch` in sorted
order followed by `aports/uflinux-webbrowser/mozconfig.in`.

`scripts/unpack-profile.sh <arch> <dest>` unpacks an archive and compares the
manifest against the *current* tree. If the Firefox version in
`config/sources.lock.json` or the patch-set hash differs, it **exits 3** and
the build must fail: a profile trained on different code is not merely less
useful, it silently mis-optimises (and BOLT can rewrite a function whose
layout no longer matches the profile). Exit 4 means the archive is missing or
has no manifest.

## Placeholder archives

The two committed archives are **placeholders**: valid gzip tarballs containing
only a `PLACEHOLDER` text file and no profiles. They exist so a fresh clone's
APKBUILD unpack step does not fail before the first `refresh-profiles.yml`
run has produced real data. `unpack-profile.sh` reports exit 4 (no `MANIFEST`)
on them, which the recipe treats as "no profile available" rather than stale.
The first real refresh PR replaces both blobs.

## Adding a new arch

1. Give the arch a non-null `bolt_target` and `"bolt": true` in
   `config/arches.json` (and make sure it runs on a **native** runner —
   `scripts/build-bolt.sh` exits 2 otherwise).
2. Add the arch to the `refresh-profiles.yml` matrix.
3. Run the workflow once; it drops `profiles/webbrowser-<arch>.tar.gz`.
4. Delete that arch's placeholder if it had one.

Upstream BOLT supports only the X86 and AArch64 backends in the pinned build,
which is why `ppc64le` stays ThinLTO-only and `riscv64` is disabled.
