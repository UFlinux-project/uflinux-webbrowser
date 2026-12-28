# Building the optimized browser

Use **Actions → Complete build → Run workflow** and select one target or `all`. Start with a single target when checking a change to the build. The workflow produces disposable test packages. It has read access to repository contents and Actions artifacts and has no publishing step.

To sign a successful four-target build, dispatch on main with its run ID in `sign_run`. This uses the protected `apk-signing` environment and produces `release-assets` containing all four APKs, detached signatures and SHA256SUMS. Signing validates the source revision, package identities and distribution key. Publication is separate.

## Job sequence

[build.yml](../../.github/workflows/build.yml) schedules one independent chain per target. The two native builds use standard GitHub-hosted Ubuntu x64 and ARM64 runners. The POWER and RISC-V builds use Ubuntu x64 and a separate Alpine target root, target-specific Clang and pkg-config wrappers, host generators and an x64 V8 snapshot toolchain. All stages run inside Alpine 3.25 containers with identical absolute paths.

[The scheduler](pipeline.py) selects the next operation from the completed checkpoint. Fast checks start alongside the manual build. Each target advances independently through up to 32 rounds on x86_64 and AArch64 or 18 on POWER and RISC-V. A round can run multiple jobs. Once a package passes, the remaining rounds are skipped. The shared steps are defined once in `build.yml`. To change the job chains, edit [the generator](../../scripts/build_workflow.py) and run `python3 -m scripts.build_workflow` from the repository root. The fast checks verify the generated section.

1. Prepare the Chromium and CEF sources. Verify pinned downloads, apply the musl and browser patches and build host Crubit tools. On native builds a concurrent job restores or builds LLVM BOLT and its instrumentation runtime.
2. On native targets, compile and link a CEF PGO training library using Chromium's phase 1 settings. Build a browser harness against its headers and train under a disposable X display, session bus and home directory. The workload covers repeated starts, tab actions, page loads, local video, JavaScript and scrolling. It requires a first web paint and nonempty counters in CEF code.
3. Build the final CEF library. The native builds use their own phase 2 profile. POWER and RISC-V go directly to this build without PGO. All four use Chromium's official release configurations, Clang, LLD, whole-program vtables and the maximum Chromium ThinLTO configuration for libcef. The build audits Ninja commands and generated VA-API and V4L2 flags.
4. For native builds, collect BOLT data from the linked image with hardware branch sampling when available. If the runner cannot sample, the probe job instruments a copy of the binary. A separate job trains that copy. The rewrite job checks the original image hash, uses the profile to reorder functions and blocks, and checks for nonempty profile coverage. CEF uses BOLT's lite mode to reduce peak memory. The original symbols and relocation sections stay available through the rewrite.
5. Compile the Rust browser with the final CEF headers. Native jobs repeat the generation, training, profile-use build and BOLT stages for the application. Neither component uses another architecture's profile. All Rust release builds use fat LTO, one codegen unit and optimization level 3.
6. In the final Rust job, strip the staged binaries and package them without rebuilding. Verify the signed APKv3 identity, install into a fresh root with target scripts disabled, compare the installed binaries to the staged files, and check ELF architecture, ABI, interpreter and transitive shared libraries. Native builds also run workspace, installed browser and frame pacing tests. POWER and RISC-V need runtime checks on real machines.

RISC-V retains hardware Vulkan through ANGLE and Dawn. Its build omits SwiftShader because the bundled LLVM 10 lacks a RISC-V ELF JITLink backend. The command audit checks both Vulkan backends and rejects the unsupported SwiftShader compiler on this target.

The POWER build adapts the [Debian Chromium POWER port](https://snapshot.debian.org/package/chromium/156.0.8078.159-1/) for musl. The RISC-V build uses [Chromium sandbox change 4935120, revision 17](https://chromium-review.googlesource.com/c/chromium/src/+/4935120/17). Both downloads are pinned by SHA-256. CI checks the generated seccomp BPF flag on every architecture. Verify sandbox startup and policy enforcement on POWER and RISC-V hardware before deployment.

## Parallel compilation

For each Chromium build, [the graph planner](shards.py) reads the Samurai dependency graph for `chrome_sandbox` and `libcef`. A shared job prepares GN files, generated headers and the tools needed to produce them. Four runners then build disjoint sets of independent C and C++ objects. The planner removes the GN regeneration rules from the working graph so a restored build cannot overwrite the compiler rules that keep dependency files. Each runner exports its completed objects, depfiles and matching Ninja log records. The next job restores all four sets, checks the complete graph and builds any remaining inputs. The linker wrapper saves the exact libcef arguments and response file in the object checkpoint. Backend and link jobs replay this invocation directly, so they cannot schedule another frontend build.

For a ThinLTO build, four runners independently regenerate the LLVM index from the same frontend outputs. [The distributor](dtlto.py) assigns each module to one runner by its stable input name and runs a local compiler pool there. The final link regenerates the index and requires every backend object to match the toolchain, flags, index and bitcode content. It fails on a cache miss.

Up to 16 compilation jobs may run concurrently across the four targets, subject to runner availability. This shortens the serial dependency chain for long builds. Each worker restores its own inputs, so aggregate runner time and download traffic can increase.

## Time, storage and recovery

[Runner setup](runner.sh) reclaims disk, allocates swap and limits local compilation to four processes, subject to available cores and memory. ThinLTO, linking and BOLT instrumentation and rewriting use at most three. The job timeout is 345 minutes. A 285-minute budget from runner setup leaves time to save Ninja and ThinLTO checkpoints. When workers reach the time budget, only the unfinished shards request another job. Each restores its own partial outputs along with the common inputs.

Large source and object transfers consume Actions storage and build time. Source is saved once per architecture, followed by compressed changes to Ninja outputs and the backend object cache. Each layer has a SHA-256 digest. Each worker uploads its state only after its layer succeeds. The next round requires a complete set of states from the same architecture, revision, toolchain and inputs. The workflow requests 14 days of retention for intermediate layers and state, and seven days for diagnostics. A full checkout, object tree and one link or BOLT rewrite still have to fit a runner. Splitting compilation cannot guarantee that these operations will fit.

- The default reuses optimized SDKs and BOLT tools for up to 30 days from successful manual runs on the default branch. The SDK key includes the target, installed host and sysroot packages, LLVM and Rust versions, recipe, patches, build scripts and training workload. The restored SDK must pass manifest, binary, build option and optimization checks. Rust source changes always receive fresh Rust builds and native profiles.
- Choose `rebuild_sdk` to skip SDK reuse. A valid BOLT tool build can still be reused.
- An optimization, verification or resource failure prevents that architecture's package upload. Inspect the `diagnostics-*` artifacts for the stage, toolchain, resource data and relevant command, profile or linker logs.
- To continue, dispatch the same branch at the same commit, select the affected architecture and enter the failed run's numeric ID in `resume_run`. The latest complete round takes precedence over cache lookup. If any worker failed before saving its checkpoint, recovery skips the incomplete round. All referenced artifacts and the original toolchain must still be available. A checkpoint cannot resume an operation that needs more memory than the runner provides. A change to sources or toolchain requires a fresh run.

## Local checks

Run `python3 -m unittest discover -s ci/cef` for the scheduler, cache, artifact handoff, ABI and distributor tests. The fast CI job also [combines four independent Ninja builds](test-shards.sh), checks that an implicit header change triggers recompilation and [links four targets with real LLVM](test-thinlto.sh) using tiny objects and an archive. Run the scripts only in a fresh disposable container with the repository mounted at `/repo`. They never execute a foreign image.

For performance comparisons use the [Wayland measurement harness](perf/README.md) with the matching SDK and browser for each build. Compare process launch to first presentation separately from first web paint, scrolling and memory use. Hardware acceleration needs a compatible driver and device.
