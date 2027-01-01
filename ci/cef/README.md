# Building the optimized browser

Use **Actions → Complete build → Run workflow** on main. Choose a value for `arch`.

| Selection | What runs |
| --- | --- |
| `preview` | Two parallel native jobs build Rust and the codec probe with prebuilt CEF on x86_64 and aarch64. |
| `native` | The optimized source pipeline runs on x86_64 and aarch64. |
| `all` | The optimized source pipeline runs on all four architectures. |
| Individual architecture | Only that architecture runs the source pipeline. |

## Temporary preview

The [preview runner](../preview/runner.sh) verifies SHA-256 pins for the [CEF automated builds](https://cef-builds.spotifycdn.com/index.html) for Chromium 160.0.8195.19. Alpine's Chromium executable cannot supply the CEF API. The preview compiles the existing Rust/GTK frontend with its release settings on Fedora 45. It skips Chromium compilation, PGO, BOLT and the SDK cache. Leave `resume_run` empty. The APK version contains `_pre1` so the final build at the same version supersedes it.

The APK keeps glibc, its loader, GTK, graphics and audio libraries under `/usr/lib/uflinux-webbrowser/runtime`. It installs no system loader or global shared library providers. The bundled library inventory and license files are in `runtime/licenses`. Locale names select the existing gettext catalogs with neutral UTF-8 date and numeric formatting. Rebuild to pick up runtime updates. Update both SDK digests and the pinned version together for new CEF builds. Stock CEF lacks the distribution's custom media policy, deferred paint and frame demand APIs. This is a testing channel.

Alpine packages and installs each APK under a disposable signature. CI checks the private ELF dependencies and runs the same desktop tests used for the native source builds, with stock media expectations. Hardware graphics and audio still need device tests.

## Chromium sandbox in CI

Docker's default seccomp rules block Chromium's namespace sandbox. The native preview and source runners [verify a pinned Moby profile](browser_sandbox.py) and allow four exact combinations of `clone` and `unshare` flags for Chromium's user, PID and network namespaces. This keeps the browser sandbox enabled. The profile applies to desktop tests, training and the first native resume job, where the runner discovers the stage from a checkpoint.

Before a native build starts, and again before source jobs that launch Chromium, a non-root Alpine process checks that it can create nested user namespaces. If this fails, inspect the runner's namespace policy before rebuilding. The APK contains no CI sandbox overrides.

Chromium passes open LLVM profile files to sandboxed children. Alpine's musl probes writable streams with `TIOCGWINSZ` in `fdopen()`. The [musl patch](../../patches/chromium-cef-musl.patch) denies that probe with `ENOTTY` in the shared and renderer ioctl filters and in the baseline filter during profiling. Training rejects a seccomp crash even if Chromium restarts the child and completes the workload.

## Signing and release

Dispatch again on main with the same selection (`preview`, `native` or `all`) and the successful build ID in `sign_run`. The protected `apk-signing` job verifies the source revision, exact package set, versions and architectures. It produces `release-assets` with the signed APKs, detached signatures and SHA256SUMS. A single-architecture build cannot be signed.

Select `publish_release` on that signing dispatch to create a GitHub Release from those assets. Preview releases are marked as prereleases. Only this optional job can write releases. The distribution still uses its current pins until the apps repository imports the published tag with `python3 scripts/webbrowser-release.py update --release TAG --native-pair` for a pair or without `--native-pair` for all four targets.

## Source build job sequence

[build.yml](../../.github/workflows/build.yml) schedules one independent chain per target. The two native builds use standard GitHub-hosted Ubuntu x64 and ARM64 runners. The POWER and RISC-V builds use Ubuntu x64 and a separate Alpine target root, target-specific Clang and pkg-config wrappers, host generators and an x64 V8 snapshot toolchain. All stages run inside Alpine 3.25 containers with identical absolute paths.

Before the first round, [one job per selected target](snapshot.sh) installs the Alpine dependencies and exports a compressed filesystem. It includes the host compilers, the package database and, for cross builds, the target sysroot and compiler wrappers. Every worker downloads the same artifact by ID, checks its SHA-256 before import and verifies the compiler and package inventory against the checkpoint. Repository updates during a long compile cannot change the tools between rounds. Fresh builds resolve packages again, so package updates still invalidate SDK reuse.

[The scheduler](pipeline.py) selects the next operation from the completed checkpoint. Fast checks start alongside the manual build. Each target advances independently through up to 32 rounds on x86_64 and AArch64 or 18 on POWER and RISC-V. A round can run multiple jobs. Once a package passes, the remaining rounds are skipped. The shared steps are defined once in `build.yml`. To change the job chains, edit [the generator](../../scripts/build_workflow.py) and run `python3 -m scripts.build_workflow` from the repository root. The fast checks verify the generated section.

1. Prepare the Chromium and CEF sources. Verify pinned downloads, apply the musl and browser patches and build host Crubit tools. On native builds a concurrent job restores or builds LLVM BOLT and its instrumentation runtime.
2. On native targets, compile and link a CEF PGO training library using Chromium's phase 1 settings. Build a browser harness against its headers and train under a disposable X display, session bus and home directory. The workload requires a first web paint, local video playback, completed scrolling and distinct page titles after switching tabs. [Profile merging](merge-profile.sh) uses one thread to limit peak memory and checks for executed functions in the intended component. It retains cold functions for the optimizer.
3. Build the final CEF library. The native builds use their own phase 2 profile. POWER and RISC-V go directly to this build without PGO. All four use Chromium's official release configurations, Clang, LLD, whole-program vtables and the maximum Chromium ThinLTO configuration for libcef. The build audits Ninja commands and generated VA-API and V4L2 flags.
4. For native builds, collect BOLT data from the linked image with hardware branch sampling when available. If the probe fails or a successful workload yields no usable branch records, the job instruments a copy of the binary. A separate job trains that copy. Browser failures stop the build. The rewrite job checks the original image hash, uses the profile to reorder functions and blocks, and checks for nonempty profile coverage. CEF uses BOLT's lite mode to reduce peak memory. The original symbols and relocation sections stay available through the rewrite.
5. Compile the Rust browser with the final CEF headers. Native jobs repeat the generation, training, profile-use build and BOLT stages for the application. Neither component uses another architecture's profile. All Rust release builds use fat LTO, one codegen unit and optimization level 3.
6. In the final Rust job, strip the staged binaries and package them without rebuilding. Verify the signed APKv3 identity, install into a fresh root with target scripts disabled, compare the installed binaries to the staged files, and check ELF architecture, ABI, interpreter and transitive shared libraries. Native builds also run workspace, installed browser and frame pacing tests. POWER and RISC-V need runtime checks on real machines.

On x86_64 and AArch64 the CEF instrumentation fallback selects up to 60,000 executed functions ranked by their maximum PGO block count. BOLT filters these names before disassembly and uses at most two threads. The smaller Rust executable still gets full instrumentation. For older CEF link checkpoints the scheduler recovers the training profile only when the harness, toolchain, architecture and originating workflow match. The rewrite consumes BOLT data collected on the actual linked image.

AArch64 musl skips the legacy ELF `DT_INIT` and `DT_FINI` hooks. BOLT can select those hooks and produce an instrumented image that runs successfully but never writes data. The final AArch64 CEF and Rust links use `-Wl,-init=,-fini=` so BOLT can use the constructor and destructor arrays for the library and the entry point and destructor array for the executable. CI checks the dynamic tags before instrumentation.

On both native targets, [the training link](pgo-link.sh) rebuilds three objects with their original Ninja commands in the disposable phase 1 tree. CEF drains profiling replies before it tears down the UI. Each child writes to its own profile. The merge reports empty or truncated child files and requires a complete child profile if any children wrote files. Browser profiles and all other LLVM errors still go through strict validation. Phase 2 starts from the original source layer.

Each fresh native BOLT tools build [tests the complete profile cycle](test-profiles.sh) on a small shared library and a Rust executable. It generates and consumes LLVM profiles, instruments the linked images, checks the original hashes, rewrites both binaries and runs them again.

RISC-V retains hardware Vulkan through ANGLE and Dawn. Its build omits SwiftShader because the bundled LLVM 10 lacks a RISC-V ELF JITLink backend. The command audit checks both Vulkan backends and rejects the unsupported SwiftShader compiler on this target.

On RISC-V, [the cpuinfo build fix](riscv-cpuinfo.sh) adds the Linux cache discovery source to Chromium's GN target. Older checkpoints have a frozen link graph. For those, the linker job recompiles the existing cpuinfo initialization module with the cache implementation included, using its original Ninja command. It checks both required symbols before running ThinLTO.

On POWER, [the XNNPACK build fix](power_xnnpack.py) adds the portable operators, configurations and scalar kernels from Chromium's baseline source sets. It excludes RISC-V vector targets. For a frozen graph missing these groups, the final job builds only the additional bitcode using the core library's C and C++ flags. The distributor requires a complete worker cache for the original inputs and verifies all modules, including these additions, before linking.

The [POWER libvpx build fix](power_vpx.py) aligns the VP9 and DSP dispatch headers with Chromium's configured `HAVE_VSX=0`. It selects the existing C routines for this library. A frozen build recompiles the members of the libvpx thin archive with the saved Ninja commands. Both paths verify the archive's internal references before linking. This change leaves Skia's VSX code and the POWER8 compiler baseline intact.

The POWER build adapts the [Debian Chromium POWER port](https://snapshot.debian.org/package/chromium/156.0.8078.159-1/) for musl. The RISC-V build uses [Chromium sandbox change 4935120, revision 17](https://chromium-review.googlesource.com/c/chromium/src/+/4935120/17). Both downloads are pinned by SHA-256. CI checks the generated seccomp BPF flag on every architecture. Verify sandbox startup and policy enforcement on POWER and RISC-V hardware before deployment.

On ppc64le, [the POWER build](power.py) adapts Debian's `skia-vsx-instructions.patch` to Chromium 160. Skia keeps the scalar raster pipeline available and selects VSX when runtime optimizations are enabled. Clang's POWER wrappers accelerate bitmap filtering, blitting and pixel conversion. The VSX target and distributed ThinLTO backends use the POWER8 baseline. The x86_64 snapshot tools retain their native Skia paths.

CI checks the VSX compile flags, both Skia objects in the libcef link inputs and the call to `SkOpts::Init_vsx()`. The [ThinLTO smoke test](test-thinlto.sh) also checks for a POWER8 vector multiply in a linked test library. On POWER hardware, compare image scaling, transparent images and text rendering against the previous build before assessing performance.

## Parallel compilation

During source preparation, [a loader test](test-libc.sh) opens a small library on the Alpine host with CEF's export list and checks that its private `close` wrapper closes a real descriptor. The browser loads CEF after musl, so `RTLD_NEXT` can miss libc. The [Chromium patch](../../patches/chromium-cef-musl.patch) resolves `close`, `getaddrinfo`, `localtime` and `localtime_r` in the global scope and skips the wrapper if a standalone executable exports it.

Before each Chromium compile phase, CI [checks the target compiler commands](check-commands.py) and [links a small shared library](check-buildflags.sh) with Blink's generated headers. The browser loads `libcef.so` at runtime. Even with `is_component_build=false`, every architecture needs `blink_heap_inside_shared_library=true` to avoid executable-only thread-local storage relocations. CEF's V8 patch supplies `V8_TLS_USED_IN_LIBRARY`. CI also checks the generated VA-API, V4L2 and seccomp flags at this point.

For each Chromium build, [the graph planner](shards.py) reads the Samurai dependency graph for `chrome_sandbox` and `libcef`. A shared job prepares GN files, generated headers and the tools needed to produce them. Four runners then build disjoint sets of independent C and C++ objects. The planner removes the GN regeneration rules from the working graph so a restored build cannot overwrite the compiler rules that keep dependency files. Each runner exports its completed objects, depfiles and matching Ninja log records. The next job restores all four sets, checks the complete graph and builds any remaining inputs. The linker wrapper saves the exact libcef arguments and response file in the object checkpoint. Backend and link jobs replay this invocation directly, so they cannot schedule another frontend build.

For a ThinLTO build, four runners independently regenerate the LLVM index from the same frontend outputs. [The distributor](dtlto.py) assigns each module to one runner by its stable input name and runs a local compiler pool there. The backend invokes Clang directly, so it repeats the cross compiler's POWER8 ELFv2 or RV64GC LP64D settings. The final runner requires a complete cache of nonempty objects. It compares each key against the final LLD invocation's toolchain, flags, index and bitcode. Clang rebuilds any mismatches using that invocation's live inputs. A second pass strictly verifies every key before supplying LLD with the objects. The `recompiled` field in `dtlto.json` counts these repairs.

Up to 16 compilation jobs may run concurrently across the four targets, subject to runner availability. This shortens the serial dependency chain for long builds. Each worker restores its own inputs, so aggregate runner time and download traffic can increase.

## Time, storage and recovery

[Runner setup](runner.sh) reclaims disk, allocates swap and limits local compilation to four processes, subject to available cores and memory. ThinLTO, linking and BOLT instrumentation and rewriting use at most three. The job timeout is 345 minutes. A 285-minute budget from runner setup leaves time to save Ninja and ThinLTO checkpoints. When workers reach the time budget, only the unfinished shards request another job. Each restores its own partial outputs along with the common inputs.

Large source and object transfers consume Actions storage and build time. Source is saved once per architecture, followed by compressed changes to Ninja outputs and the backend object cache. Each layer has a SHA-256 digest. Each worker uploads its state only after its layer succeeds. The next round requires a complete set of states from the same architecture, revision, toolchain and inputs. The workflow requests 14 days of retention for toolchain snapshots, intermediate layers and state, and seven days for diagnostics. A full checkout, object tree and one link or BOLT rewrite still have to fit a runner. Splitting compilation cannot guarantee that these operations will fit.

- The default reuses optimized SDKs and BOLT tools for up to 30 days from successful manual runs on the default branch. The SDK key includes the target, installed host and sysroot packages, LLVM and Rust versions, recipe, patches, build scripts and training workload. The restored SDK must pass manifest, binary, build option and optimization checks. Rust source changes always receive fresh Rust builds and native profiles.
- Choose `rebuild_sdk` to skip SDK reuse. A valid BOLT tool build can still be reused.
- An optimization, verification or resource failure prevents that architecture's package upload. Inspect the `diagnostics-*` artifacts for the stage, toolchain, resource data and relevant command, profile or linker logs.
- To continue, dispatch the same branch at the same commit, select the affected architecture and enter the failed run's numeric ID in `resume_run`. The latest complete round takes precedence over cache lookup. If any worker failed before saving its checkpoint, recovery skips the incomplete round. A resume uses the original toolchain artifact. If that snapshot or another required layer has expired, start a fresh run with `resume_run` empty. A checkpoint cannot resume an operation that needs more memory than the runner provides.
- When architectures have different checkpoints, `resume_run` also accepts a JSON object with a numeric run ID for each selected target. For example, select `native` and enter `{"x86_64":123,"aarch64":456}` to recover both in one run.
- Across commits on the same branch, `check_resume_update` compares both Git trees with a limited list of allowed changes. The scheduler verifies the old fingerprint against the restored toolchain. Native training changes require a completed `generate-compile` checkpoint and replay the training link and harness. A final link requires all four completed backend workers. The scheduler can also restore a completed native link for BOLT or a completed cross link for Rust and packaging. It checks a restored cross SDK against its original manifest and rejects changes to that target's link repair. New checkpoints and SDKs carry the current fingerprint. Other source or toolchain changes require a fresh build.
- The PGO, sampling and instrumented training jobs limit the offline workload and profile processing to one hour. If a browser hangs, inspect `workload.log` in the job diagnostics.

## Local checks

Run `python3 -m unittest discover -s ci/cef` for the scheduler, cache, artifact handoff, ABI and distributor tests. The fast CI job also [combines four independent Ninja builds](test-shards.sh), checks that an implicit header change triggers recompilation and [links four targets with real LLVM](test-thinlto.sh) using thread-local storage, native objects and bitcode in both `.a` and `.rlib` archives. It verifies that the x86_64 and AArch64 links retain text relocations for BOLT. Run the scripts only in a fresh disposable container with the repository mounted at `/repo`. They never execute a foreign image.

For performance comparisons use the [Wayland measurement harness](perf/README.md) with the matching SDK and browser for each build. Compare process launch to first presentation separately from first web paint, scrolling and memory use. Hardware acceleration needs a compatible driver and device.
