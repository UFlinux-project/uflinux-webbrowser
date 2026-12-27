#!/bin/bash
# Run only under a private bus and virtual Wayland output.
set -euo pipefail
cd "$(dirname "$0")"
ROOT="$(realpath ../../..)"
export ROOT
export SDK="${SDK:-$ROOT/.scratch/preview/lib}"
export BROWSER="${BROWSER:-$SDK/webbrowser}"
test -x "$BROWSER" && test -f "$SDK/libcef.so" || exit 1
scratch=$(mktemp -d /tmp/uf-browser-review.XXXXXX)
cleanup_review_home() {
  # Give the private session portals time to exit and detach their mounts.
  for _ in {1..40}; do
    if ! mountpoint -q "$scratch/doc" && ! mountpoint -q "$scratch/gvfs"; then
      python3 -c 'import shutil,sys; shutil.rmtree(sys.argv[1])' "$scratch"
      return
    fi
    sleep .1
  done
  echo "Temporary mounts still active in $scratch" >&2
}
trap cleanup_review_home EXIT
export HOME=$scratch XDG_RUNTIME_DIR=$scratch GDK_BACKEND=wayland GTK_A11Y=none LANGUAGE=en
export XDG_DATA_HOME=$HOME/data XDG_CONFIG_HOME=$HOME/config XDG_CACHE_HOME=$HOME/cache
export UFLINUX_CEF_RESOURCES=$SDK
unset DBUS_SESSION_BUS_ADDRESS DISPLAY WAYLAND_DISPLAY LD_LIBRARY_PATH UFLINUX_WEBBROWSER_FRAME_PACING UFLINUX_WEBBROWSER_DMABUF UFLINUX_WEBBROWSER_FRAME_STATS
ulimit -c 0
export RATE=${RATE:-120} SCALE=${SCALE:-1.5}
# Evaluate this script only on the private bus.
# shellcheck disable=SC2016
dbus-run-session -- bash -euc '
  mutter --headless --wayland --no-x11 --virtual-monitor="3840x2160@$RATE" --wayland-display=wayland-review >"$HOME/mutter.log" 2>&1 &
  pid=$!
  trap "kill $pid || true" EXIT
  export WAYLAND_DISPLAY=wayland-review
  for i in {1..100}; do test -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" && break; sleep .1; done
  test -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" || { cat "$HOME/mutter.log"; exit 1; }
  sleep .3
  gdctl set --logical-monitor --primary --scale "$SCALE" --monitor Meta-0
  gdctl show >&2
  python3 -u measure.py "$@"
' review "$@"
