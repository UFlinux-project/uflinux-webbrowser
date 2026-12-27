#!/bin/bash
# Run in a Wayland session with the selected SDK on LD_LIBRARY_PATH.
set -euo pipefail
binary=$(realpath "${1:?pass the built browser-engine smoke example}")
mode=${2:-sdr}
case "$mode" in
  sdr|sdr4k)
    size=1920x1080
    if [[ "$mode" == sdr4k ]]; then size=3840x2160; fi
    flags=(-pix_fmt yuv420p -profile:v 0 -colorspace bt709 -color_trc bt709 -color_primaries bt709);;
  hdr) size=3840x2160; flags=(-pix_fmt yuv420p10le -profile:v 2 -colorspace bt2020nc -color_trc smpte2084 -color_primaries bt2020);;
  *) exit 2;;
esac
testdir=$(mktemp -d)
trap 'if [[ -n ${server:-} ]]; then kill "$server" || true; fi; rm -rf "$testdir"' EXIT
cp "$(dirname "$0")/video.html" "$testdir/"
cd "$testdir"
ffmpeg -v error -f lavfi -i "testsrc2=size=$size:rate=60:duration=10" -an \
    -c:v libvpx-vp9 -b:v 0 -crf 33 -deadline realtime -cpu-used 8 -threads 8 \
    -row-mt 1 -tile-columns 2 "${flags[@]}" "$mode.webm"
if [[ "$mode" == hdr ]]; then
    # Some libvpx builds retain the matrix only. Write the WebM Colour
    # elements after encoding, and verify them before measuring playback.
    mv hdr.webm raw.webm
    ffmpeg -v error -i raw.webm -c:v copy -colorspace bt2020nc \
        -color_trc smpte2084 -color_primaries bt2020 hdr.webm
    stream=$(ffprobe -v error -select_streams v:0 -show_entries \
        stream=pix_fmt,color_transfer,color_primaries,color_space -of compact hdr.webm)
    for field in pix_fmt=yuv420p10le color_transfer=smpte2084 color_primaries=bt2020 color_space=bt2020nc; do
        [[ "$stream" == *"$field"* ]] || { echo "Missing $field" >&2; exit 1; }
    done
fi
python3 -u - <<'PY' &
import http.server, pathlib
server = http.server.ThreadingHTTPServer(('127.0.0.1',0),http.server.SimpleHTTPRequestHandler)
pathlib.Path('port').write_text(str(server.server_port))
server.serve_forever()
PY
server=$!
for i in {1..100}; do test -s port && break; sleep .05; done
export UFLINUX_WEBBROWSER_FRAME_STATS=${UFLINUX_WEBBROWSER_FRAME_STATS:-1}
result=0
for window in windowed fullscreen; do
    echo "$window $mode"
    "$binary" "http://127.0.0.1:$(cat port)/video.html?$mode" "$window" || result=1
done
exit "$result"
