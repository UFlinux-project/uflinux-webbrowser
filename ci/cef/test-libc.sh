#!/usr/bin/env bash
# Exercise late loading on the Alpine host before compiling Chromium.
set -euo pipefail
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
"$BUILD_CXX" -std=c++23 -O2 -fPIC -shared -fuse-ld=lld -nostdlib++ -Wl,-z,defs \
    -Isrc -Wl,--version-script=src/cef/libcef_dll/libcef.lst -x c++ - -o "$tmp/probe.so" <<'CPP'
#include <unistd.h>
#include "base/posix/cef_libc_symbol.h"

extern "C" int close(int fd) {
  auto* real_close = base::ResolveLibcSymbol("close", &::close);
  return real_close ? real_close(fd) : -2;
}
extern "C" int cef_test_close(int fd) { return close(fd); }
CPP
python3 - "$tmp/probe.so" <<'PY'
import ctypes
import errno
import os
import sys

lib = ctypes.CDLL(sys.argv[1], mode=os.RTLD_LOCAL | os.RTLD_NOW)
fd = os.open(os.devnull, os.O_RDONLY)
if lib.cef_test_close(fd) != 0:
    sys.exit("libcef wrapper failed to resolve libc close")
try:
    os.fstat(fd)
except OSError as error:
    if error.errno != errno.EBADF:
        raise
else:
    sys.exit("libcef wrapper did not close the descriptor")
PY
