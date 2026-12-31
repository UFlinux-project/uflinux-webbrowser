#!/usr/bin/env bash
# Run in /build. Restored source, GN outputs and the backend cache use stable paths.
set -eo pipefail
: "${repo:?}"
source "$repo/ci/cef/env.sh"

if [[ $STEP == prepare ]]; then
    bash "$repo/ci/cef/fetch.sh"
    # shellcheck source=/dev/null
    source alpine-functions.sh
    _prepare
    # GN checks the Rust triple even on the native host-tools toolchain.
    if [[ $ARCH != "$host" ]]; then
        rustc -vV | sed -n 's/^host: //p' >>"$builddir/build/rust/known-target-triples.txt"
    fi
    exit 0
fi
# shellcheck source=/dev/null
source alpine-functions.sh
target_env
export UF_HOST_TOOLCHAIN=default
export UF_GN_ARGS="target_cpu=\"$GN_CPU\""
if [[ $ARCH != "$host" ]]; then
    UF_HOST_TOOLCHAIN=host
    UF_GN_ARGS+=' target_sysroot="/opt/sysroot" v8_snapshot_toolchain="//build/toolchain/linux/unbundle:snapshot"'
    UF_GN_ARGS+=" pkg_config=\"$PKG_CONFIG\" host_pkg_config=\"pkg-config\""
fi
if [[ $ARCH == riscv64 ]]; then
    # SwiftShader's bundled LLVM 10 lacks the ELF JITLink backend needed
    # by its RISC-V Reactor. Keep hardware Vulkan, ANGLE and Dawn enabled.
    UF_GN_ARGS+=' enable_swiftshader=false enable_swiftshader_vulkan=false'
    UF_GN_ARGS+=' angle_enable_swiftshader=false dawn_use_swiftshader=false'
fi
out="$builddir/out/bld"
mkdir -p "$out"
case "$UF_PHASE" in
    generate) UF_GN_ARGS+=' chrome_pgo_phase=1 use_thin_lto=false' ;;
    plain) UF_GN_ARGS+=' chrome_pgo_phase=0 use_thin_lto=true' ;;
    use)
        if [[ ! -s $builddir/out/cef.profdata ]]; then
            cp /build/cef.profdata "$builddir/out/"
        fi
        test -s "$builddir/out/cef.profdata"
        if [[ -f /build/cef.profdata ]]; then
            cmp /build/cef.profdata "$builddir/out/cef.profdata"
        fi
        # Quotation marks are GN syntax, passed verbatim via the environment.
        # shellcheck disable=SC2089
        UF_GN_ARGS+=' chrome_pgo_phase=2 pgo_data_path="//out/cef.profdata" use_thin_lto=true'
        ;;
    *) exit 2 ;;
esac
if [[ $STEP == shared && ! -e $out/build.ninja ]]; then
    _configure
fi
cd "$builddir"
cp "$out/args.gn" /control/diagnostics/
grep -Eq '^blink_heap_inside_shared_library = true$' "$out/args.gn" || {
    echo "libcef requires blink_heap_inside_shared_library=true" >&2
    exit 1
}
grep -Eq '^use_vaapi = true$' "$out/args.gn"
grep -Eq '^use_v4l2_codec = true$' "$out/args.gn"
# Validate actual target commands, including the profile path and VA-API sources.
if [[ $STEP == shared && ! -e $out/validated ]]; then
    ninja -C "$out" -t commands libcef | python3 "$repo/ci/cef/check-commands.py"
    ninja -C "$out" -t graph chrome_sandbox libcef | (
        cd /build
        python3 "$repo/ci/cef/shards.py" plan "$WORKERS"
    )
    bash "$repo/ci/cef/check-buildflags.sh" "$out"
    touch "$out/validated"
elif [[ $STEP == link ]]; then
    bash "$repo/ci/cef/check-buildflags.sh" "$out"
fi
# The linker wrapper and DTLTO distributor stop at explicit stage boundaries.
# A normal Ninja failure never produces a completion marker.
seconds=$((DEADLINE - $(date +%s)))
(( seconds > 60 )) || { echo "Insufficient time after artifact restore" >&2; exit 1; }
log=/control/diagnostics/ninja.log
status=0
targets=(-f uf-main.ninja chrome_sandbox libcef)
case "$STEP" in
    shared) targets=(-f uf-shared.ninja uf-work) ;;
    shard) targets=(-f "uf-$SHARD.ninja" uf-work) ;;
esac
if [[ $STEP == backend || $STEP == link ]]; then
    (cd "$out" && timeout -k 90 "$seconds" "$repo/ci/cef/link.sh" --resume) >"$log" 2>&1 || status=$?
else
    timeout -k 90 "$seconds" ninja -C "$out" -j "$JOBS" "${targets[@]}" >"$log" 2>&1 || status=$?
fi
if [[ $status == 124 && $STEP =~ ^(shared|shard|compile)$ ]]; then
    echo "Time budget reached. Saving the completed Ninja outputs."
    touch /control/repeat
    exit 0
fi
if [[ $STEP == shared || $STEP == shard ]]; then
    (( status == 0 )) || { tail -c 3000 "$log"; exit "$status"; }
    tail -c 500 "$log"
    exit 0
fi
if [[ $STEP == compile ]]; then
    test -f /control/compiled || { tail -c 3000 "$log"; exit 1; }
    if [[ $ARCH == ppc64le ]]; then
        # A compiled but disconnected backend would silently leave Skia scalar.
        vsx=obj/skia/skia_opts_vsx/SkOpts_vsx.o
        dispatch=obj/skia/skia_core_and_effects/SkOpts.o
        for obj in "$vsx" "$dispatch"; do
            grep -Fq "$obj" "$out/uf-link.rsp" || { echo "Missing libcef input $obj" >&2; exit 1; }
        done
        llvm-nm -C --defined-only "$out/$vsx" | grep -F ' T SkOpts::Init_vsx()'
        llvm-nm -C --undefined-only "$out/$dispatch" | grep -F ' U SkOpts::Init_vsx()'
    fi
    echo "All libcef inputs built. Deferring the link to the next job."
    exit 0
fi
if [[ $STEP == backend ]]; then
    case "$(cat /control/backend-state 2>/dev/null)" in
        pending) echo "Saving partial ThinLTO outputs."; touch /control/repeat ;;
        complete) echo "All ThinLTO objects ready for linking." ;;
        *) tail -c 3000 "$log"; exit 1 ;;
    esac
    exit 0
fi
tail -c 3000 "$log"
(( status == 0 )) || exit "$status"
if [[ $UF_PHASE != generate ]]; then
    jq -e '.restored > 0 and .compiled == 0 and .pending == 0' /control/diagnostics/dtlto.json
fi
sdk=/build/sdk
mkdir -p "$sdk/Release/locales"
cp -R cef/include "$sdk/"
# Advertise the hook only on SDKs built from the patched renderer.
grep -aq 'uflinux_media_v1' "$out/libcef.so"
echo '#define CEF_UFLINUX_NATIVE_MEDIA 1' >"$sdk/include/uflinux_media_v1.h"
cp -R "$out"/gen/cef/include/. "$sdk/include/"
for name in dom_key_data.inc dom_code_data.inc; do
    cp "ui/events/keycodes/dom/$name" "$sdk/include/base/internal/cef_$name"
done
cp net/base/net_error_list.h "$sdk/include/base/internal/cef_net_error_list.h"
cp cef/LICENSE.txt "$out/gen/components/resources/about_credits.html" "$sdk/"
cp "$out"/{libcef.so,chrome_sandbox,resources.pak,chrome_100_percent.pak,chrome_200_percent.pak,v8_context_snapshot.bin} "$sdk/Release/"
if [[ $UF_PHASE == use ]]; then
    bash "$repo/ci/cef/check-bolt.sh" "$sdk/Release/libcef.so" /control/diagnostics/sections
fi
cp "$out"/locales/*.pak "$sdk/Release/locales/"
for file in icudtl.dat snapshot_blob.bin libEGL.so libGLESv2.so libvulkan.so.1 libvk_swiftshader.so vk_swiftshader_icd.json; do
    if test -e "$out/$file"; then cp -L "$out/$file" "$sdk/Release/"; fi
done
readelf -d "$sdk/Release/libcef.so" > /control/diagnostics/dependencies
grep 'libavcodec.so' /control/diagnostics/dependencies
cp "$out/args.gn" "$sdk/"
cp /control/diagnostics/link-command "$sdk/"
if [[ $UF_PHASE != generate ]]; then cp /control/diagnostics/dtlto.json "$sdk/"; fi
