"""Narrow changes to the checksum-pinned Alpine/Chromium and CEF recipes."""

import re

TOOLCHAIN = "build/toolchain/linux/unbundle/BUILD.gn"


def adapt(recipe):
    funcs = recipe[recipe.index("\n_prepare()") : recipe.index("\nbuild()")]
    funcs = re.sub(r"^.*(?:google[_-]|mold|qt6).*\n", "", funcs, flags=re.MULTILINE)
    funcs = funcs.replace(
        "env -u CARGO_PROFILE_RELEASE_PANIC python3 ./tools/rust/build_crubit.py --skip-checkout",
        'bash "$repo/ci/cef/crubit.sh"',
    )
    # Keep Chromium's per-target optimization levels and our host/cross drivers.
    funcs = funcs.replace(" -O2 ", " ")
    funcs = re.sub(r"^\s*export (?:CC|CXX)=.*$", "", funcs, flags=re.MULTILINE)
    funcs = (
        funcs[: funcs.index('\tcase "$CARCH" in\n\triscv64)')]
        + funcs[funcs.index('\tcase "$CARCH" in\n\tarmv7)') :]
    )
    funcs = funcs.replace(
        'host_toolchain=\\"//build/toolchain/linux/unbundle:default\\"',
        'host_toolchain=\\"//build/toolchain/linux/unbundle:$UF_HOST_TOOLCHAIN\\"',
    )
    funcs = funcs.replace("chrome_pgo_phase=0", "$UF_GN_ARGS")
    funcs = funcs.replace("use_thin_lto=false", "thin_lto_enable_cache=false")
    # Match CEF's Linux defaults in cef/tools/gn_args.py. Blink is part of
    # dlopen'ed libcef.so even with is_component_build=false.
    funcs = funcs.replace(
        "use_vaapi=$vaapi",
        """use_vaapi=true
        use_v4l2_codec=true
        use_dawn=true
        enable_vulkan=true
        enable_cef=true
        blink_heap_inside_shared_library=true
        cef_use_gtk=false
        enable_widevine=true
        enable_background_mode=false
        enable_downgrade_processing=false
        enable_resource_allowlist_generation=false
        enable_linux_installer=false
        use_qt5=false
        use_qt6=false
        use_allocator_shim=false
        use_partition_alloc_as_malloc=false
        enable_backup_ref_ptr_support=false
        use_lld=true
        is_component_build=false
        dcheck_always_on=false
        optimize_for_size=false
        thin_lto_enable_optimizations=true""",
    )
    for marker in (
        "$UF_GN_ARGS",
        "$UF_HOST_TOOLCHAIN",
        "use_vaapi=true",
        "blink_heap_inside_shared_library=true",
        "thin_lto_enable_cache=false",
    ):
        if funcs.count(marker) != 1:
            raise ValueError(f"Unexpected Alpine recipe for {marker}")
    return funcs


def patch_tree(src, cross):
    # The unbundled GN toolchain normally assumes host and target are identical.
    path = src / TOOLCHAIN
    default, host = path.read_text().split('gcc_toolchain("host") {')
    if default.count("ld = cxx") != 1 or host.count("current_cpu = current_cpu") != 1:
        raise ValueError("Unexpected Linux toolchain layout")
    default = default.replace("ld = cxx", 'ld = "/repo/ci/cef/link.sh"')
    host = host.replace("current_cpu = current_cpu", "current_cpu = host_cpu")
    host = host.replace("current_os = current_os", "current_os = host_os")
    text = default + 'gcc_toolchain("host") {' + host
    if cross:
        # mksnapshot must be executable on x64, with the simulator for target_cpu.
        # Upstream has no x64 -> POWER entry in its automatic selection.
        text += '\ngcc_toolchain("snapshot") {' + host.replace(
            "current_cpu = host_cpu",
            'current_cpu = host_cpu\n    v8_current_cpu = target_cpu\n    v8_target_is_simulator = true\n    pkg_config = "pkg-config"',
        )
    path.write_text(text)

    path = src / "cef/BUILD.gn"
    text = path.read_text()
    anchor = '  shared_library("libcef") {'
    if text.count(anchor) != 1:
        raise ValueError("CEF target mismatch")
    # Target has its own ldflags assignment, so append a config instead.
    path.write_text(
        text.replace(
            anchor,
            """  config("uf_link") {
    ldflags = [ "-Wl,--build-id=sha1" ]
    if (getenv("UF_PHASE") != "generate") {
      ldflags += [ "-fthinlto-distributor=/repo/ci/cef/dtlto.py" ]
    }
    if (getenv("UF_PHASE") == "use") {
      ldflags += [ "-Wl,--emit-relocs", "-Wl,--no-relax" ]
      if (current_cpu == "arm64") {
        # AArch64 musl skips DT_INIT/DT_FINI. Make BOLT use the arrays.
        ldflags += [ "-Wl,-init=,-fini=" ]
      }
    }
  }

  shared_library("libcef") {
    configs -= [ "//build/config/compiler:thinlto_optimize_default" ]
    configs += [ "//build/config/compiler:thinlto_optimize_max", ":uf_link" ]""",
        )
    )
