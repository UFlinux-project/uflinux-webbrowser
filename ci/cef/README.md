# Building the optimized browser

Use **Actions → Complete build → Run workflow** and select one target or `all`. Start with a single target when checking a change to the build. The workflow produces disposable test packages. It has read access to repository contents and Actions artifacts and has no publishing step.

To sign a successful four-target build, dispatch on main with its run ID in `sign_run`. This uses the protected `apk-signing` environment and produces `release-assets` containing all four APKs, detached signatures and SHA256SUMS. Signing validates the source revision, package identities and distribution key. Publication is separate.

## Job sequence

[build.yml](../../.github/workflows/build.yml) schedules one independent chain per target. The two native builds use standard GitHub-hosted Ubuntu x64 and ARM64 runners. The POWER and RISC-V builds use Ubuntu x64 and a separate Alpine target root, target-specific Clang and pkg-config wrappers, host generators and an x64 V8 snapshot toolchain. All stages run inside Alpine 3.25 containers with identical absolute paths.

[The scheduler](pipeline.py) selects the next operation from the completed checkpoint. Each architecture has up to 42 jobs. Once the package passes, the remaining jobs are skipped. The shared steps are defined once in `build.yml`. To change the job chains, edit [the generator](../../scripts/build_workflow.py) and run `python3 -m scripts.build_workflow` from the repository root. The fast checks verify the generated section.

1. Prepare the Chromium and CEF sources. Verify pinned downloads, apply the musl and browser patches and build host Crubit tools. On native builds a separate job builds LLVM BOLT and its instrumentation runtime.
2. On native targets, compile and link a CEF PGO training library using Chromium's phase 1 settings. Build a browser harness against its headers and train under a disposable X display, session bus and home directory. The workload covers repeated starts, tab actions, page loads, local video, JavaScript and scrolling. It requires a first web paint and nonempty counters in CEF code.
3. Build the final CEF library. The native builds use their own phase 2 profile. POWER and RISC-V go directly to this build without PGO. All four use Chromium's official release configurations, Clang, LLD, whole-program vtables and the maximum Chromium ThinLTO configuration for libcef. The build audits Ninja commands and generated VA-API and V4L2 flags.
4. For native builds, collect BOLT data from the linked image with hardware branch sampling when available. If the runner cannot sample, two jobs instrument and exercise a copy of the binary. The rewrite job checks the original image hash, uses the profile to reorder functions and blocks, and checks for nonempty profile coverage. CEF uses BOLT's lite mode to reduce peak memory. The original symbols and relocation sections stay available through the rewrite.
5. Compile the Rust browser with the final CEF headers. Native jobs repeat the generation, training, profile-use build and BOLT stages for the application. Neither component uses another architecture's profile. All Rust release builds use fat LTO, one codegen unit and optimization level 3.
6. Strip the staged binaries and package them without rebuilding. Verify the signed APKv3 identity, install into a fresh root with target scripts disabled, compare the installed binaries to the staged files, and check ELF architecture, ABI, interpreter and transitive shared libraries. Native builds also run workspace, installed browser and frame pacing tests. POWER and RISC-V need runtime checks on real machines.

RISC-V retains hardware Vulkan through ANGLE and Dawn. Its build omits SwiftShader because the bundled LLVM 10 lacks a RISC-V ELF JITLink backend. The command audit checks both Vulkan backends and rejects the unsupported SwiftShader compiler on this target.

The POWER build adapts the [Debian Chromium POWER port](https://snapshot.debian.org/package/chromium/156.0.8078.159-1/) for musl. The RISC-V build uses [Chromium sandbox change 4935120, revision 17](https://chromium-review.googlesource.com/c/chromium/src/+/4935120/17). Both downloads are pinned by SHA-256. CI checks the generated seccomp BPF flag on every architecture. Verify sandbox startup and policy enforcement on POWER and RISC-V hardware before deployment.

## Time, storage and recovery

Each stage reclaims disk, allocates swap and limits the worker pool to three. The job timeout is 345 minutes. Ninja frontend work and ThinLTO backend work can repeat across jobs. A 260-minute budget from runner setup leaves time for checkpoint uploads. The linker wrapper defers libcef after its inputs are built. LLD then emits LLVM's distributed ThinLTO job list to [a local worker pool](dtlto.py). Subsequent jobs regenerate the index and match native objects by toolchain, flags, index and bitcode content. The final link requires every object to match.

Large source and object transfers consume Actions storage and build time. Source is saved once per architecture, followed by compressed changes to Ninja outputs and the backend object cache. Each layer has a SHA-256 digest. The state file is uploaded only after the referenced layer succeeds. The workflow requests 14 days of retention for intermediate layers and state, and seven days for diagnostics. A full checkout, object tree and one link or BOLT rewrite still have to fit a runner. Splitting compilation cannot guarantee that these operations will fit.

- The default reuses optimized SDKs and BOLT tools for up to 30 days from successful manual runs on the default branch. The SDK key includes the target, installed host and sysroot packages, LLVM and Rust versions, recipe, patches, build scripts and training workload. The restored SDK must pass manifest, binary, build option and optimization checks. Rust source changes always receive fresh Rust builds and native profiles.
- Choose `rebuild_sdk` to skip SDK reuse. A valid BOLT tool build can still be reused.
- An optimization, verification or resource failure prevents that architecture's package upload. Inspect the `diagnostics-*` artifacts for the stage, toolchain, resource data and relevant command, profile or linker logs.
- To continue, dispatch the same branch at the same commit, select the affected architecture and enter the failed run's numeric ID in `resume_run`. The latest completed checkpoint takes precedence over cache lookup. All referenced artifacts and the original toolchain must still be available. A checkpoint cannot resume an operation that needs more memory than the runner provides. A change to sources or toolchain requires a fresh run.

## Local checks

Run `python3 -m unittest discover -s ci/cef` for the scheduler, cache, artifact handoff, ABI and distributor tests. The fast CI job also runs [a real four-target LLVM link](test-thinlto.sh) using tiny objects and an archive. That script expects the disposable container paths used by CI. It never executes a foreign image.

For performance comparisons use the [Wayland measurement harness](perf/README.md) with the matching SDK and browser for each build. Compare process launch to first presentation separately from first web paint, scrolling and memory use. Hardware acceleration needs a compatible driver and device.
