#!/usr/bin/env bash
# Chromium 160's GN list omits the Linux cache probes used by cpuinfo on RV64.
set -euo pipefail
[[ $ARCH == riscv64 ]]
export PATH="/usr/lib/llvm23/bin:$PATH"
cd /build/src
dir=third_party/cpuinfo
source_dir=src/src/riscv/linux
if [[ $1 == prepare ]]; then
    gn=$dir/BUILD.gn
    test -s "$dir/$source_dir/cache.c"
    if ! grep -Fq "\"$source_dir/cache.c\"" "$gn"; then
        sed -i '/"src\/src\/riscv\/linux\/init.c",/i\      "src/src/riscv/linux/cache.c",' "$gn"
    fi
    [[ $(grep -Fc "\"$source_dir/cache.c\"" "$gn") == 1 ]]
    exit 0
fi

[[ $1 == link ]]
cd out/bld
obj=obj/$dir/cpu_and_os_specific
grep -Fq "$obj/init.o" uf-link.rsp
probes=$obj/cache.o
if ! grep -Fq "$probes" uf-link.rsp; then
    # Older checkpoints already have a frozen link graph and one backend
    # object per module. Compile the probes into the existing init module
    # with its exact GN flags. The final index check rebuilds affected keys.
    probes=$obj/init.o
    test -s "$probes"
    command=$(ninja -f uf-main.ninja -t commands "$probes" | tail -n 1)
    [[ $command == *" -flto=thin "* && $command == *" -c ../../$dir/$source_dir/init.c -o $probes" ]]
    echo "Rebuilding $probes with RISC-V cache discovery"
    bash -ec "$command -include ../../$dir/$source_dir/cache.c"
fi
symbols=$(llvm-nm --defined-only "$probes")
for name in parse_cache_from_sysfs get_cache_sharing; do
    grep -Fq " T cpuinfo_riscv_linux_$name" <<<"$symbols"
done
