# CI and releases

| Target | Build runner | Public release optimizations | Runtime check |
| --- | --- | --- | --- |
| x86_64 | x86_64 | PGO | Native Alpine container |
| aarch64 | ARM64 | ThinLTO | Native Alpine container |
| ppc64le | x86_64 with an Alpine PPC64LE sysroot | ThinLTO | Alpine pSeries guest with QEMU POWER8 |
| riscv64 | x86_64 with an Alpine RISC-V sysroot | ThinLTO | Alpine under QEMU user mode |

Pushes to `main` update the nightly draft. Pull requests produce CI artifacts.
Dispatch `build` with `optimize` enabled to test the release optimizations in a
draft. Dispatch can narrow the architecture set for draft runs.

Public version tags require a successful build, package installation and smoke test
for all four targets. `config/arches.json` decides per architecture whether the job
compiles an instrumented Firefox, runs Mozilla's profileserver and recompiles with the
resulting profile; today that is x86_64 alone and the other three ship a ThinLTO build.
BOLT is a separate step on top of an optimized tree - it wants a toolchain built from
source for the architecture and a training run of the finished binary - and it is off
for every architecture: against Alpine 3.25's LLVM 23 the instrumented `libxul.so` died
five seconds into its training window with `Failed to analyze 28221 relocations`, and
the aarch64 optimized tree it was trained from did not start at all, inside musl's
`do_init_fini`, on what reads as an unrelocated constructor address. Until that yields
a browser that runs both stay off, and the aarch64 profile is exercised by a draft
dispatch with `optimize` enabled rather than by a release that has to publish. A tree
that BOLT will not rewrite is linked without the flags BOLT needs (`UFLINUX_BOLT`, see
the recipe), so an optimized build ships with the ordinary relocation handling of any
Alpine package. Packaging strips the optimized binaries. The release job uploads audited
and signed assets to a draft before making it public.

A compile job has 260 minutes before it writes a checkpoint. A single
continuation job can restore it at the same path. Each compile job has a
345-minute limit, including image setup and artifact transfer. Source archives
and builder images can be cached. Checkpoints, profile data and APKs move
between jobs as workflow artifacts.

## POWER8

The build downloads the little-endian system-NSS patch series from the
[Firefox PPC64 release](https://github.com/runlevel5/firefox-ppc64/releases)
that matches the pinned Firefox ESR. The lock file records the SHA-512 of the
manifest and each patch. A local follow-up uses the host compiler for the
x86-64 Widevine helper when the upstream source still needs that change.

The `refresh-sources` workflow discovers the matching series for a new ESR,
updates the source lock and APKBUILD together, and checks patch application
before opening an upgrade PR. If the matching series has yet to be released,
the workflow reports it and keeps the existing pins. For a local upgrade,
run `python3 scripts/refresh-firefox-sources.py VERSION`.

The PPC64 test boots an Alpine pSeries guest with a POWER8 CPU. It runs the
installed codec probe and opens a local JavaScript and WebAssembly page.
For the same test on a physical POWER8 machine, install the browser and its
matching codec-filter and uBlock APKs alongside Python 3 and DejaVu fonts.
Run `ci/browser-smoke.sh` as an ordinary user. Success prints
`UFLINUX_BROWSER_SMOKE_PASSED`.

## Local build

```sh
./ci/container.sh build x86_64
./ci/container.sh run x86_64 --env PHASE_ARGS='-d -F -s /distfiles' \
  --env APKS_OUTPUT=/artifacts/apks.tar -- /work/ci/abuild-phase.sh fetch unpack prepare build rootpkg
```

Set `CROSS_ARCH=ppc64le` or `CROSS_ARCH=riscv64` when building the x86_64
container image to include the target sysroot. The CI phase driver
`ci/run-phase.sh` sets the target environment, and compile jobs upload the
prepared source and object directory for the packaging job.
