#!/usr/bin/env bash
# All profiles belong to one component on one architecture at a fixed path.
set -euo pipefail
component=$1
phase=$2
export PATH="/build/tools/bin:/usr/lib/llvm23/bin:$PATH"
case "$component" in
    cef) binary=/build/sdk/Release/libcef.so ;;
    rust) binary=/build/program/webbrowser ;;
    *) exit 2 ;;
esac
test "$(llvm-config --version | cut -d. -f1)" = 23
test "$(rustc -vV | sed -n 's/^LLVM version: \([0-9]*\).*/\1/p')" = 23
log=/control/diagnostics
profile=/build/$component
exe=/build/program/webbrowser
train() {
    adduser -D trainer
    install -d -o trainer -m700 /build/raw
    install -m4755 /build/sdk/Release/chrome_sandbox /build/program/chrome-sandbox
    chmod 1777 /tmp
    su trainer -s /bin/sh -c "dbus-run-session -- xvfb-run -a -s '-screen 0 1440x900x24' $1 bash /repo/ci/cef/train.sh $exe" \
        >"$log/workload.log" 2>&1 || { tail -80 "$log/workload.log"; return 1; }
    # Chromium can restart a crashed child and still finish the workload.
    if grep -Fm1 '**CRASHING**:seccomp-bpf failure' "$log/workload.log" >&2; then
        echo "Sandbox violation during $component training" >&2
        return 1
    fi
    grep -q 'PASS offline profile workload' "$log/workload.log"
    grep -q 'uflinux-startup web-paint' "$log/workload.log"
}
case "$phase" in
    pgo)
        train ""
        shopt -s nullglob
        bash /repo/ci/cef/merge-profile.sh "$component" "$profile.profdata" /build/raw/*.profraw |
            tee "$log/summary"
        ;;
    sample)
        # Hardware PMUs are often absent on hosted VMs. Check access as the
        # training user, never disable sandboxing or request privileged Docker.
        adduser -D probe
        if ! su probe -s /bin/sh -c 'perf record -o /tmp/probe -e cycles:u -j any,u -- true' >"$log/perf-probe" 2>&1; then
            touch /control/instrument
            exit 0
        fi
        train "perf record -e cycles:u -j any,u -o /build/raw/perf.data --"
        # A successful PMU probe does not guarantee branch samples for this
        # particular image. Only fall back after the workload itself passed.
        if ! perf2bolt "$binary" -p /build/raw/perf.data -o "$profile.fdata" >"$log/perf2bolt" 2>&1 ||
            ! awk 'NF >= 8 && $1 ~ /^[01]$/ && $NF ~ /^[1-9][0-9]*$/ {ok=1; exit}
                  END {exit !ok}' "$profile.fdata"; then
            tail -40 "$log/perf2bolt"
            echo "No usable branch samples for $component. Switching to instrumentation."
            touch /control/instrument
            exit 0
        fi
        sha256sum "$binary" >"$profile.sha256"
        ;;
    instrument)
        bash /repo/ci/cef/check-bolt.sh "$binary" "$log/sections"
        mkdir -p instrumented
        sha256sum "$binary" >instrumented/original.sha256
        selection=()
        threads=$JOBS
        if [[ $component == cef ]]; then
            # Building CFGs for all of Chromium exhausts the runner before
            # BOLT can emit the image. Select hot functions before disassembly.
            # LLVM IR PGO prefixes local names with the source path and ';'.
            # BOLT gives the first local definition the suffix /1.
            names=/tmp/cef-bolt-functions
            llvm-profdata show --topn=60000 /build/cef.profdata |
                awk -F', max count = ' 'NF == 2 && $2 > 0 {
                    sub(/^  /, "", $1)
                    sub(/^.*;/, "", $1)
                    print $1
                    print $1 "/1"
                }' >"$names"
            test -s "$names"
            selection=("--funcs-file-no-regex=$names")
            if ((threads > 2)); then threads=2; fi
        fi
        llvm-bolt "$binary" --instrument --thread-count="$threads" --sequential-disassembly \
            "${selection[@]}" \
            --runtime-instrumentation-lib=/build/tools/lib/libbolt_rt_instr.a \
            --instrumentation-binpath="$binary" --instrumentation-file=/build/raw/data.fdata \
            --instrumentation-file-append-pid --instrumentation-no-counters-clear \
            -o instrumented/image 2>&1 | tee "$log/instrument.log"
        test -s instrumented/image
        grep -Eq 'Number of function descriptors: [1-9][0-9]*' "$log/instrument.log"
        ;;
    train)
        sha256sum -c instrumented/original.sha256
        cp instrumented/original.sha256 "$profile.sha256"
        install -m755 instrumented/image "$binary"
        train ""
        shopt -s nullglob
        shards=(/build/raw/data.fdata.*)
        (( ${#shards[@]} > 0 )) || { echo "No BOLT profiles for $component" >&2; exit 1; }
        merge-fdata "${shards[@]}" >"$profile.fdata"
        test -s "$profile.fdata"
        ;;
    rewrite)
        sha256sum -c "$profile.sha256"
        flags=()
        # Keep A53 erratum veneers on general-purpose ARM packages.
        if [[ $component == cef ]]; then flags+=(--lite); fi
        llvm-bolt "$binary" --data="$profile.fdata" --thread-count="$JOBS" \
            --sequential-disassembly --no-huge-pages --reorder-blocks=ext-tsp \
            --reorder-functions=cdsort --split-functions --split-all-cold --dyno-stats \
            "${flags[@]}" -o "$binary.bolt" 2>&1 | tee "$log/bolt.log"
        grep -Eq '[1-9][0-9]* out of [0-9]+ functions.*non-empty execution profile' "$log/bolt.log"
        test -s "$binary.bolt"
        if cmp -s "$binary" "$binary.bolt"; then exit 1; fi
        chmod 755 "$binary.bolt"
        mv "$binary.bolt" "$binary"
        if [[ $component == cef ]]; then dest=sdk; else dest=program; fi
        cp "$log/bolt.log" "$dest/$component-bolt.log"
        ;;
    *) exit 2 ;;
esac
