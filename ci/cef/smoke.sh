#!/usr/bin/env bash
# Run as a non-root user on a disposable X display and session bus.
set -euo pipefail
bin=$(realpath "$1")
UF_EXPECT_NATIVE_MEDIA=${UF_EXPECT_NATIVE_MEDIA:-0}
stage=$(mktemp -d)
export HOME="$stage" XDG_DATA_HOME="$stage/data" XDG_CONFIG_HOME="$stage/config" XDG_CACHE_HOME="$stage/cache"
export GDK_BACKEND=x11 GTK_A11Y=none LANGUAGE=en
unset WAYLAND_DISPLAY
cleanup(){
 if [[ -n ${pid:-} ]]; then kill "$pid" 2>/dev/null || true; fi
 if [[ -n ${server:-} ]]; then kill "$server" 2>/dev/null || true; fi
 rm -rf "$stage"
}
trap cleanup EXIT
mkdir "$stage/www" "$XDG_CONFIG_HOME"
if [[ ${UF_PREVIEW:-0} == 1 ]]; then
    for root in "$HOME/.mozilla-webbrowser" "$XDG_CONFIG_HOME/webbrowser"; do
        mkdir -p "$root/profile/chrome"
        echo 1 > "$root/profile/chrome/.uflinux-theme-seed"
        echo '/* Seeded by the webbrowser launcher.' > "$root/profile/chrome/userChrome.css"
        echo preserved > "$root/profile/places.sqlite"
    done
fi
# shellcheck disable=SC2016 # XDG resolves the literal $HOME at runtime.
echo 'XDG_DOWNLOAD_DIR="$HOME/Saved files"' > "$XDG_CONFIG_HOME/user-dirs.dirs"
echo "existing file" > "$stage/original"
mkdir "$stage/Saved files"
cp "$stage/original" "$stage/Saved files/report.txt"
echo "download contents" > "$stage/www/report.txt"
echo "ok" > "$stage/www/filter-test.txt"
db="$XDG_DATA_HOME/uflinux-webbrowser/browser.db"
mkdir -p "$(dirname "$db")"
sqlite3 "$db" <<'SQL'
CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
INSERT INTO settings VALUES('ad-blocking','{"automatic":false,"rules":"/filter-test.txt$xmlhttprequest\n127.0.0.1##.uf-test-placement"}');
SQL
cat > "$stage/www/controls.html" <<'EOF'
<!doctype html><title>controls</title>
<style>body{display:flex;margin:0}a,button{width:160px;height:300px}</style>
<a href="link.html">Background</a>
<a target="_blank" href="link.html">Foreground</a>
<a href="report.txt" download>Download</a>
<button onclick="window.open('').document.title='with-opener'">Popup</button>
<div style="position:absolute;top:10px;left:650px">finderword</div>
<div style="position:absolute;top:220vh">finderword</div>
<script>
const scale = devicePixelRatio;
onresize = () => document.title = devicePixelRatio > scale ? 'zoomed' : 'controls';
onscroll = () => document.title = scrollY > innerHeight ? 'second-match' : 'controls';
</script>
EOF
echo '<!doctype html><title>linked</title>' > "$stage/www/link.html"
ffmpeg -v error -f lavfi -i color=c=green:s=320x180:d=1 -c:v libvpx -threads 1 "$stage/www/test.webm"
cat > "$stage/www/player.html" <<'EOF'
<!doctype html><script>window.nativeMedia = !('__uflinuxCodecFilterMode' in window) && !('__uflinuxCodecAllowList' in window);</script>
EOF
cat > "$stage/www/index.html" <<'EOF'
<!doctype html><meta charset=utf-8><title>starting</title>
<div class=uf-test-placement>test</div><input id=editor autofocus><video muted src=test.webm></video>
<script>
window.onunhandledrejection = e => document.title = 'error-' + e.reason;
const name = location.search.slice(1) || 'main';
const field = document.getElementById('editor');
field.oninput = () => document.title = 'typed-' + field.value;
const player = document.createElement('iframe');
player.onload = async () => {
  document.title = 'wasm-' + name;
  await WebAssembly.instantiate(new Uint8Array([0,97,115,109,1,0,0,0]));
  if (!player.contentWindow.nativeMedia || '__uflinuxCodecFilterMode' in window) {
    document.title = 'unexpected-codec-shim';return;
  }
  const enabled = name !== 'embedded' && name !== 'excepted';
  const blocked = await fetch('filter-test.txt',{cache:'no-store'}).then(()=>false,()=>true);
  // CEF sends the stylesheet to the renderer asynchronously at load start.
  // Wait for enabled rules, including in an unfocused app window.
  const placement = document.querySelector('.uf-test-placement');
  const isHidden = () => getComputedStyle(placement).display === 'none';
  const deadline = performance.now() + 5000;
  while (enabled && !isHidden() && performance.now() < deadline) {
    await new Promise(resolve => setTimeout(resolve, 50));
  }
  const hidden = isHidden();
  if (hidden!==enabled || blocked!==enabled) {
    document.title = 'filters-' + name + '-hidden-' + hidden + '-blocked-' + blocked;return;
  }
  {
    const saved = localStorage.getItem('test') || 'empty';
    if (name !== 'read') localStorage.setItem('test',name);
    document.title = 'playback-' + name;
    const video = document.querySelector('video');
    video.loop = true;
    await video.play();
    // Let navigation commit and wait for the input to accept keystrokes.
    if (name === 'next') {
      document.title = 'focus-' + name;
      field.focus();
      await new Promise(resolve => requestAnimationFrame(resolve));
      if (document.activeElement !== field) throw new Error('editor lost focus');
    }
    document.title = name + '-' + saved;
  }
};
player.src = 'player.html';
document.body.appendChild(player);
</script>
EOF
python3 -u -m http.server 0 -b 127.0.0.1 -d "$stage/www" >"$stage/http" 2>&1 &
server=$!
for _ in {1..80}; do grep -q 'port ' "$stage/http" && break; sleep .1; done
url="http://127.0.0.1:$(awk '/^Serving HTTP/ {print $6; exit}' "$stage/http")/"
wait_for(){
 for _ in {1..160}; do
  if xdotool search --name "^$1$" >/dev/null; then echo "PASS $1";return;fi
  kill -0 "$pid";sleep .1
 done
 echo "Timed out waiting for $1" >&2
 cat "$stage/http" >&2
 xwininfo -root -tree
 exit 1
}
start(){ "$bin" "$@" & pid=$!; }
stop(){ gapplication action org.uflinux.WebBrowser quit; wait "$pid";unset pid; }
start
wait_for "New Tab"
test -r "/proc/$pid/maps"
if grep -q '/libcef.so' "/proc/$pid/maps"; then echo "CEF loaded on startup"; exit 1; fi
echo "PASS native start without CEF"
python3 "$(dirname "$0")/memory.py" "$pid" native-start
"$bin" "$url"
wait_for main-empty
python3 "$(dirname "$0")/memory.py" "$pid" one-tab
id=$(xdotool search --name '^main-empty$'|head -1)
sleep .3
xdotool windowfocus "$id" key ctrl+l
xdotool type --delay 25 "$url?next"
xdotool key Return
wait_for next-main
sleep .2
xdotool type --delay 35 abc
wait_for typed-abc
xdotool key ctrl+l
xdotool type --delay 15 "$url"controls.html
xdotool key Return
wait_for controls
sleep .35
# Exercise Chromium zoom and native find without relying on GTK theme geometry.
xdotool key ctrl+equal
wait_for zoomed
xdotool key ctrl+0
wait_for controls
xdotool key ctrl+f
sleep .2
xdotool type --delay 25 finderword
sleep .25
xdotool key F3
wait_for second-match
xdotool key shift+Return
wait_for controls
xdotool key Escape
xdotool key ctrl+d
sleep .2
test "$(sqlite3 "$db" "select count(*) from pages where uri like '%controls.html' and favorite=1")" = 1
echo 'PASS zoom, find navigation and bookmarking'
# Use broad hit targets so this works with both sizes of the tab bar.
click(){ xdotool mousemove --window "$id" "$1" 190 click "$2"; sleep .3; }
for button in middle ctrl; do
 if [[ "$button" == middle ]]; then click 80 2
 else xdotool keydown ctrl; click 80 1; xdotool keyup ctrl; fi
 wait_for controls
 xdotool key ctrl+Page_Down
 wait_for linked
 xdotool key ctrl+w
 wait_for controls
 sleep .25
done
click 240 1
wait_for linked
xdotool key ctrl+w
wait_for controls
sleep .25
click 560 1
wait_for with-opener
xdotool key ctrl+w
wait_for controls
sleep .25
click 400 1
target="$stage/Saved files/report (1).txt"
for _ in {1..100}; do if cmp -s "$stage/www/report.txt" "$target"; then break; fi; sleep .1; done
cmp "$stage/www/report.txt" "$target"
cmp "$stage/original" "$stage/Saved files/report.txt"
echo "PASS XDG downloads and filename collision"
xdotool key ctrl+j
sleep .3
xdotool type --delay 20 report
sleep .3
xdotool key Escape
sleep .2
xdotool key Escape
sleep .3
xdotool key ctrl+t
wait_for "New Tab"
xdotool key ctrl+w
wait_for controls
"$bin" --private-window "$url?private"
wait_for private-empty
private=$(xdotool search --name '^private-empty$'|head -1)
xdotool windowfocus "$private" key ctrl+l
xdotool type --delay 12 "$url"controls.html
xdotool key Return
sleep .7
xdotool mousemove --window "$private" 400 190 click 1
target="$stage/Saved files/report (2).txt"
for _ in {1..100}; do if cmp -s "$stage/www/report.txt" "$target"; then break; fi; sleep .1; done
cmp "$stage/www/report.txt" "$target"
gdbus call --session -d org.uflinux.WebBrowser -o /org/uflinux/WebBrowser/WebView \
 -m org.uflinux.WebBrowser1.OpenWebView "$url?embedded"
wait_for embedded-empty
python3 "$(dirname "$0")/memory.py" "$pid" three-windows
if "$bin" --webview file:///etc/passwd; then exit 1;fi
stop
db="$XDG_DATA_HOME/uflinux-webbrowser/browser.db"
test "$(sqlite3 "$db" "select count(*) from transfers")" = 1
test "$(sqlite3 "$db" "select name from transfers where state='complete' and received>0")" = 'report (1).txt'
echo 'PASS private download excluded from history'
if [[ ${UF_PREVIEW:-0} == 1 ]]; then
    for root in "$HOME/.mozilla-webbrowser" "$XDG_CONFIG_HOME/webbrowser"; do
        grep -qx preserved "$root/profile/places.sqlite"
    done
    test "$(sqlite3 "$db" "select count(*) from settings where key='legacy-cleaned'")" = 0
    echo 'PASS preview preserved Firefox profiles'
fi

a=abababababababababababababababab
b=cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd
test "$(sqlite3 "$db" "select count(*) from pages where uri like '%private' or uri like '%embedded'")" = 0
sqlite3 "$db" "insert into apps values('$a','$url?alpha','A'),('$b','$url?beta','B');"
start --app "$a"
wait_for alpha-empty
"$bin" --app "$b"
wait_for beta-empty
stop
sqlite3 "$db" "update apps set uri='$url?read';"
start --app "$a"
wait_for read-alpha
"$bin" --app "$b"
wait_for read-beta
stop

sqlite3 "$db" "update settings set value=json_set(value,'$.exceptions',json_array('127.0.0.1')) where key='ad-blocking';"
start "$url?excepted"
wait_for excepted-next
stop
echo "PASS network and CSS filters, exceptions, private windows, apps and WebView isolation"

# Check the actual capability APIs before page scripts can replace them.
# CI's headless worker has no video devices. Its fallback allows VP8,
# H.264 and VP9 but does not advertise AV1 in strict mode.
cat > "$stage/www/probe.html" <<'EOF_PROBE'
<!doctype html><script>
const type='video/mp4; codecs="av01.0.05M.08"';
const v=document.createElement('video');
const mse=MediaSource.isTypeSupported(type);
const html=!!v.canPlayType(type);
const vp8=!!v.canPlayType('video/webm; codecs="vp8"');
navigator.mediaCapabilities.decodingInfo({type:"media-source",
  video:{contentType:type,width:640,height:360,bitrate:250000,framerate:24}})
  .then(info=>{document.title=vp8 && mse===html && html===info.supported ?
    (mse ? 'av1-available' : 'av1-filtered') : 'inconsistent-media-apis';});
</script>
EOF_PROBE
sqlite3 "$db" "insert or replace into settings values('codecs','1');"
start "$url"probe.html
if [[ $UF_EXPECT_NATIVE_MEDIA == 1 ]]; then wait_for av1-filtered
else wait_for av1-available;fi
stop
origin=${url%/}
sqlite3 "$db" "insert or replace into settings values('site-modes',json_object('$origin',2));"
start "$url"probe.html
wait_for av1-available
stop
