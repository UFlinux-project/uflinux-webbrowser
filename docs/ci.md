# CI pipeline

`.github/workflows/build.yml` builds the aport for **x86_64** and **aarch64**
with Clang + ThinLTO, and publishes zstd-compressed `.apk`s with an EC P-384
signature on the release. `ppc64le` and `riscv64` are configured but disabled —
see below — so the jobs that exist only to serve an emulated arch (the
`resume-N` chain and `package`) are skipped.

```mermaid
flowchart LR
  checks --> matrix --> sources
  sources --> build-bolt
  sources --> r1[resume-1] --> r2[resume-2] --> r3[resume-3] --> r4[resume-4] --> r5[resume-5] --> r6[resume-6]
  build-bolt --> final
  r6 --> package
  final --> package
  package --> collect --> sign --> release
```

## Jobs

| job | runner | purpose |
|---|---|---|
| `checks` | x86_64 | shellcheck, actionlint, JSON/YAML parse, `node --check` on the extension, `ci-matrix.py check` + `check-workflow` |
| `matrix` | x86_64 | emits the matrix rows and the resume chain from `scripts/ci-matrix.py` |
| `sources` | x86_64 | downloads and verifies every pinned tarball, runs `check-apkbuild-sums.sh`, caches `distfiles/` |
| `build-bolt` | x86_64 | builds `llvm-bolt` + `merge-fdata` from the pinned LLVM source once, per BOLT-capable arch |
| `final` | native | the whole build in one job, for arches that fit the budget (x86_64, aarch64) |
| `resume-1..6` | x86_64 | the emulated-arch chain: one job per phase group, each resuming from the previous objdir. Skipped while every enabled arch is native |
| `package` | per arch | runs `rootpkg` for the split subpackages and collects the `.apk`s |
| `collect` | x86_64 | audits every apk with `verify-package.sh`, signs in-package, `zstd -19 --long=27`; runs in the Alpine image via `ci/collect.sh`, since `abuild-sign` and `apk` are not packaged for Ubuntu |
| `sign` | x86_64 | detached `.sig` per `.apk.zst` + `SHA256SUMS` |
| `release` | x86_64 | `gh release create` / `gh release upload` |

## What a run publishes

A `v*` tag publishes a real release under its own tag, and that is the only thing
the tag is good for: GitHub hides a draft release's assets from anyone without a
token (HTTP 404), so a draft cannot be another repository's download source. A
push or a manual run instead updates the rolling `nightly` draft, so a build can
be looked at before anything depends on it; `workflow_dispatch`'s
`draft_release` input forces a draft even for a tag. The apps repository
(`UFlinux-project/apps`) pins a tag, not `nightly`.

## Splitting around the 6-hour limit

GitHub's limit is per job, and a Firefox under qemu-user emulation does not fit
in one job. GitHub also has no native `riscv64` or `ppc64le` runner, so those
arches build inside the Alpine image under binfmt emulation, which costs roughly
an order of magnitude in wall-clock time. That is the whole reason for the
split; while only native arches are enabled the chain stays dormant and every
`resume-N` job is skipped.

`scripts/ci-matrix.py` decides the split, per arch, from a measured cost model
and a 240-minute safety window. It only speaks about enabled arches, so a
disabled one is simply absent:

```console
$ ./scripts/ci-matrix.py list             # what builds today
x86_64
aarch64
$ ./scripts/ci-matrix.py stages x86_64    # jobs needed to reach a finished build
1
$ ./scripts/ci-matrix.py stages ppc64le
ci-matrix: unknown or disabled arch ppc64le
$ ./scripts/ci-matrix.py check
ci-matrix: x86_64: build-bolt -> final (packaged in final, 1 stage(s), 240 min/stage)
ci-matrix: aarch64: build-bolt -> final (packaged in final, 1 stage(s), 240 min/stage)
ci-matrix: config/arches.json is valid (2 enabled arch(es))
```

`build.yml` cannot compute `needs:` dynamically, so the chain is written out by
hand and `ci-matrix.py check-workflow` fails the build if the workflow and the
matrix ever disagree about how many `resume-N` jobs there are.

Each `resume-N` job runs only if the previous one did not report `complete`, so
an arch that finishes early stops the chain instead of running empty jobs:

```yaml
if: needs.resume-1.outputs.complete != 'true'
```

The objdir moves between jobs as a zstd tarball written with
`--preserve-permissions`, because the PGO/BOLT state markers (`*.profraw`,
`config.status`, `.build-succeeded`) are what tell the next phase where to
continue.

## Caching

| cache | key | why |
|---|---|---|
| builder image | `builder-<arch>-<Containerfile sha>` | 2 GB, content-addressed, restored as an OCI archive via `skopeo`/`docker load` |
| `distfiles/` | `distfiles-<sources.lock.json hash>` | ~1 GB of pinned tarballs |
| `sccache` | `sccache-<arch>-<Containerfile sha>` | Rust and C++ frontend reuse across resume jobs; the ThinLTO backend work is not cacheable |

## Toolchain

Clang with `-flto=thin` throughout, plus PGO and BOLT on the two arches where
they can be trained:

| arch | ThinLTO | PGO | BOLT |
|---|---|---|---|
| x86_64 | yes | replay | yes |
| aarch64 | `-j8` | replay | yes |
| ppc64le (disabled) | yes | no | no |

aarch64 caps ThinLTO at 8 jobs because the 4-core ARM runner OOMs otherwise.
BOLT is not packaged in Alpine (the `bolt` package is the Thunderbolt daemon),
so `scripts/build-bolt.sh` builds `llvm-bolt`, `merge-fdata` and
`libbolt_rt_instr.a` from the pinned `llvm-project-22.1.3.src.tar.xz`. It exits
`2` on an arch whose BOLT backend does not exist, which is how ppc64le falls
back to ThinLTO-only without a special case in the workflow.

PGO and BOLT profiles are **replayed** from `profiles/`, never trained, in a
release build — training does not fit the budget. `scripts/unpack-profile.sh`
refuses a profile whose `firefox_version` or `patchset_sha256` differ from the
current tree (exit 3), so a Firefox bump forces a profile refresh instead of
silently optimising the wrong code. `.github/workflows/refresh-profiles.yml` is
the workflow that does the training and opens the PR.

The two archives currently in `profiles/` are **placeholders** — valid gzip
tarballs with a `PLACEHOLDER` note and no profiles, so that a fresh clone
builds. `unpack-profile.sh` reports exit 4 (no `MANIFEST`) on them and the
recipe falls back to a ThinLTO-only build with no PGO and no BOLT. Run
`refresh-profiles.yml` once and merge its PR before a release that is supposed
to carry the optimisations; the first such run also replaces the blobs with
profiles whose `patchset_sha256` matches the tree.

## Emulated arches: ppc64le and riscv64

Both are configured in `config/arches.json` with `"enabled": false`, so a release
is x86_64 and aarch64 only. The jobs that would serve them stay in the workflow:
an empty matrix means GitHub skips them, which costs nothing, and re-enabling an
arch is one flag rather than a rewrite.

**ppc64le** builds — the chain reached stage 4 of 6 with nothing wrong but
speed — but each stage burns the full 240-minute window, so the arch holds
`collect`, `sign` and `release` hostage for most of a day after the native apks
have been finished for two hours. It is off until that chain runs on a runner
with real ppc64le hardware.

**riscv64** has two blockers, both upstream of this repo:

1. Alpine does not ship a `riscv64` community Firefox, so there is no reference
   build to compare against, and
2. qemu-user emulation of a 6-hour workload does not fit the pipeline even when
   split into six jobs, and BOLT has no RISC-V backend at all.

Enabling either is a one-line config change plus a larger `stage_minutes` budget;
`ci-matrix.py` picks the arch up automatically. `check-workflow` then wants one
job per declared stage, so riscv64 (8 stages) additionally needs `resume-7` and
`resume-8` written out in `build.yml`.

## Running a build locally

```console
$ ./ci/container.sh build x86_64
$ ./ci/container.sh run x86_64 --env PHASE_ARGS='-d -F -s /distfiles' \
    -- /work/ci/abuild-phase.sh fetch unpack prepare build rootpkg
```

`./ci/container.sh shell x86_64` drops into the same container with the repo at
`/work` for manual `abuild` runs.
