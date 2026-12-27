#!/usr/bin/env bash
# One disposable Alpine container per hosted job. /build never moves.
set -euo pipefail
: "${repo:?}"
export PATH="/usr/lib/llvm23/bin:$PATH"
cd /build
case "$1" in
    setup)
        bash "$repo/ci/cef/deps.sh"
        {
            echo "$ARCH"
            clang-23 --version
            ld.lld --version
            rustc -vV
            apk info -v | LC_ALL=C sort
            if [[ -d /opt/sysroot ]]; then
                apk --root /opt/sysroot info -v | LC_ALL=C sort
            fi
        } >/control/diagnostics/toolchain
        ;;
    restore)
        tar --zstd -xf /control/layer.tar.zst
        if [[ -f uf-fragment ]]; then
            cat uf-fragment >>src/out/bld/.ninja_log
            rm uf-fragment
        fi
        ;;
    save)
        # Preserve nanosecond mtimes for Ninja. Each repeated compile/backend
        # adds only modified files. Both output trees are append-only until link.
        args=(--format=posix --use-compress-program='zstd -T2 -3' -cf /control/layer.tar.zst)
        case "$2" in
            source)
                tar "${args[@]}" --exclude=./apk --exclude=./crubit.tar.gz \
                    --exclude='./crubit-*/target' --exclude=./src/tools/crates/gnrt/target \
                    --exclude=./src/out .
                ;;
            shard)
                python3 "$repo/ci/cef/shards.py" collect "$SHARD"
                tar "${args[@]}" --no-recursion --null -T /tmp/changed
                ;;
            objects|backend)
                if [[ $2 == objects ]]; then dir=src/out; else dir=backend; fi
                find "$dir" -cnewer /tmp/before -print0 >/tmp/changed
                test -s /tmp/changed
                tar "${args[@]}" --no-recursion --null -T /tmp/changed
                ;;
            *) shift 2; tar "${args[@]}" "$@" ;;
        esac
        ;;
    run)
        touch /tmp/before
        stage=$2
        component=${stage%%-*}
        step=${stage#*-}
        if [[ $step =~ ^(backend|link|instrument|rewrite)$ && $JOBS -gt 3 ]]; then
            export JOBS=3
        fi
        case "$stage" in
            tools) bash "$repo/ci/cef/bolt-tools.sh" ;;
            prepare) STEP=prepare bash "$repo/ci/cef/engine.sh" ;;
            *-shared|*-shard|*-compile|*-backend|*-link)
                UF_PHASE="$component" STEP="$step" bash "$repo/ci/cef/engine.sh" ;;
            rust-generate|rust-use|rust-harness|rust-plain)
                bash "$repo/ci/cef/rust.sh" "$step" ;;
            cef-*|rust-*) bash "$repo/ci/cef/profile.sh" "$component" "$step" ;;
            package) bash "$repo/ci/cef/package.sh" ;;
            *) exit 2 ;;
        esac
        ;;
    *) exit 2 ;;
esac
