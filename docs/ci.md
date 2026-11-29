# CI pipeline

`.github/workflows/build.yml` builds the aport for **x86_64**, **aarch64** and
**ppc64le** with Clang + ThinLTO, and publishes zstd-compressed `.apk`s with an
EC P-384 signature on the release. `riscv64` is configured but disabled — see
below.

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
| `resume-1..6` | x86_64 | the ppc64le chain: one job per phase group, each resuming from the previous objdir |
| `package` | per arch | runs `rootpkg` for the split subpackages and collects the `.apk`s |
| `collect` | x86_64 | audits every apk with `verify-package.sh`, signs in-package, `zstd -19 --long=27`; runs in the Alpine image via `ci/collect.sh`, since `abuild-sign` and `apk` are not packaged for Ubuntu |
| `sign` | x86_64 | detached `.sig` per `.apk.zst` + `SHA256SUMS` |
| `release` | x86_64 | `gh release create` / `gh release upload` |

## Splitting around the 6-hour limit

GitHub's limit is per job, and a `ppc64le` Firefox under qemu-user emulation
does not fit in one job. GitHub also has no native `riscv64` or `ppc64le`
runner, so those arches build inside the Alpine image under binfmt emulation,
which costs roughly an order of magnitude in wall-clock time.

`scripts/ci-matrix.py` decides the split, per arch, from a measured cost model
and a 240-minute safety window:

```console
$ ./scripts/ci-matrix.py stages x86_64     # jobs needed to reach a finished build
1
$ ./scripts/ci-matrix.py stages ppc64le
6
$ ./scripts/ci-matrix.py json ppc64le
{"enabled": true, "runner": "ubuntu-26.04", "stages": 6, "last_build_job": "resume-6", ...}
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
| ppc64le | yes | no | no |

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

## riscv64

Configured in `config/arches.json` with `"enabled": false`. Two blockers, both
upstream of this repo:

1. Alpine does not ship a `riscv64` community Firefox, so there is no reference
   build to compare against, and
2. qemu-user emulation of a 6-hour workload does not fit the pipeline even when
   split into six jobs, and BOLT has no RISC-V backend at all.

Enabling it is a one-line config change plus a larger `stage_minutes` budget;
`ci-matrix.py` picks the arch up automatically and `check-workflow` then requires
a seventh `resume-7` job.

## Running a build locally

```console
$ ./ci/container.sh build x86_64
$ ./ci/container.sh run x86_64 --env PHASE_ARGS='-d -F -s /distfiles' \
    -- /work/ci/abuild-phase.sh fetch unpack prepare build rootpkg
```

`./ci/container.sh shell x86_64` drops into the same container with the repo at
`/work` for manual `abuild` runs.
