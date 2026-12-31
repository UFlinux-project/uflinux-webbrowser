#!/usr/bin/env bash
# Unprivileged offline profile workload. Never touch a desktop user's profile.
set -euo pipefail
bin=$(realpath "$1")
stage=$(mktemp -d)
export HOME=$stage XDG_DATA_HOME=$stage/data XDG_CACHE_HOME=$stage/cache XDG_CONFIG_HOME=$stage/config
export LANGUAGE=en GTK_A11Y=none GDK_BACKEND=x11
export UFLINUX_WEBBROWSER_STARTUP_STATS=1
export UFLINUX_WEBBROWSER_FRAME_STATS=1
export UFLINUX_CEF_RESOURCES=/build/sdk/Release
export LD_LIBRARY_PATH=$UFLINUX_CEF_RESOURCES
export LLVM_PROFILE_FILE='/build/raw/%m-%p.profraw'
unset WAYLAND_DISPLAY
cd "$stage"
mkdir www
cp /repo/ci/cef/scroll.html www/
ffmpeg -v error -f lavfi -i testsrc2=size=640x360:rate=30:duration=3 -c:v libvpx -threads 2 www/movie.webm
cat >www/page.html <<'HTML'
<!doctype html><meta charset=utf-8><title>starting</title>
<style>main{display:grid;grid-template-columns:repeat(5,1fr);gap:10px}
article{border-radius:8px;box-shadow:0 2px 6px #0003;padding:1em}
article:nth-child(even){background:linear-gradient(45deg,#ccd,#eef)}</style>
<video src="movie.webm" autoplay muted loop></video><main></main>
<script>
const grid = document.querySelector('main');
for(let i=0;i<800;i++){
  const a=document.createElement('article');
  a.textContent='Article '+i+' '+Math.sqrt(i).toFixed(2);
  grid.appendChild(a);
}
Promise.all([WebAssembly.instantiate(new Uint8Array([0,97,115,109,1,0,0,0])),
             document.querySelector('video').play()]).then(()=>{
  document.title='training-ready-'+(location.search.slice(1)||'first');
  let i=0;function frame(){
    grid.style.gap=(5+i%10)+'px';
    window.scrollBy(0,20);
    if (++i<120) requestAnimationFrame(frame);
  } requestAnimationFrame(frame);
});
</script>
HTML
python3 -u -m http.server 0 --bind 127.0.0.1 --directory www >http.log 2>&1 &
server=$!
cleanup() {
    if [[ -n ${pid:-} ]]; then kill "$pid" 2>/dev/null || true; fi
    kill "$server" 2>/dev/null || true
}
trap cleanup EXIT
for _ in {1..100}; do if grep -q 'port ' http.log; then break; fi; sleep .1; done
base="http://127.0.0.1:$(awk '/^Serving HTTP/ {print $6;exit}' http.log)"
wait_window() {
    local window
    for _ in {1..600}; do
        # Bare Xvfb has no window manager to direct keyboard input.
        if window=$(xdotool search --onlyvisible --limit 1 --name "$1") &&
            xdotool windowfocus "$window"; then return; fi
        kill -0 "$pid"
        sleep .1
    done
    echo "Timed out waiting for $1" >&2
    cat http.log
    return 1
}
start() {
    "$bin" "$@" &
    pid=$!
}
stop() {
    gapplication action org.uflinux.WebBrowser quit
    wait "$pid"
    unset pid
}
action() {
    gdbus call --session --dest org.uflinux.WebBrowser \
        --object-path /org/uflinux/WebBrowser/window/1 \
        --method org.gtk.Actions.Activate "$1" '[]' '{}' >/dev/null
}
for _ in {1..5}; do
    start
    wait_window 'New Tab'
    action location
    xdotool type --delay 15 'browser training'
    action escape
    action new
    action close
    sleep .3
    stop
done
for _ in {1..3}; do
    start "$base/page.html"
    wait_window training-ready-first
    sleep 3
    action location
    xdotool type --delay 10 "$base/scroll.html?training"
    xdotool key Return
    wait_window 'Scroll benchmark complete'
    for cmd in history escape downloads escape; do action "$cmd"; sleep .6; done
    "$bin" "$base/page.html?second" "$base/page.html?third"
    wait_window training-ready-third
    action prev-tab
    wait_window training-ready-second
    "$bin" --new-window
    sleep 2
    stop
done
grep -q 'GET /movie.webm' http.log
grep -q 'GET /scroll.html' http.log
grep -q 'GET /page.html?third' http.log
echo 'PASS offline profile workload'
