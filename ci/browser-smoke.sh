#!/bin/sh
# Run as an unprivileged user inside the installed target system.
set -eu
work=$(mktemp -d)
server='' browser=''
# Referenced only from the trap, so shellcheck sees the body as unreachable
# (SC2317) and the function as unused (SC2329); both are true and both are fine.
# shellcheck disable=SC2317,SC2329
cleanup() {
	[ -z "$browser" ] || kill "$browser" 2>/dev/null || :
	[ -z "$server" ] || kill "$server" 2>/dev/null || :
	rm -rf "$work"
}
trap cleanup EXIT
app=/usr/lib/uflinux-webbrowser
"$app/bin/uflinux-codec-probe" --selftest >"$work/probe.json"
python3 -m json.tool "$work/probe.json"
mkdir "$work/profile"
cat >"$work/profile/user.js" <<'PREFS'
user_pref("devtools.console.stdout.content", true);
user_pref("browser.policies.loglevel", "debug");
user_pref("media.autoplay.default", 0);
PREFS
# H.264 exercises system FFmpeg and also plays on builders without a GPU.
python3 - "$app/browser/extensions/codec-filter@uflinux.xpi" "$work" <<'PYTHON'
import pathlib, sys, zipfile
with zipfile.ZipFile(sys.argv[1]) as archive:
    pathlib.Path(sys.argv[2], "check.mp4").write_bytes(archive.read("options/check.mp4"))
PYTHON
cat >"$work/index.html" <<'HTML'
<!doctype html>
<title>UFLinux browser smoke test</title>
<video muted></video>
<script>
const module = new WebAssembly.Module(new Uint8Array([
  0,97,115,109,1,0,0,0,1,5,1,96,0,1,127,3,2,1,0,
  7,7,1,3,114,117,110,0,0,10,6,1,4,0,65,42,11
]));
const run = new WebAssembly.Instance(module).exports.run;
let sum = 0;
for (let i = 0; i < 10000; i++) sum += run();
const player = document.querySelector("video");
player.onended = () => {
  const q = player.getVideoPlaybackQuality();
  if (sum !== 420000 || q.totalVideoFrames <= q.droppedVideoFrames) return;
  const poll = setInterval(() => {
    const cfg = JSON.parse(localStorage.getItem("uflinux.codecfilter.allow"));
    if (!cfg || cfg.version !== 2 ||
        JSON.stringify(cfg.allow) !== JSON.stringify(window.__uflinuxCodecAllowList)) return;
    clearInterval(poll);
    fetch("/smoke-pass?frames=" + q.totalVideoFrames + "&dropped=" + q.droppedVideoFrames);
  }, 250);
};
player.src = "/check.mp4";
player.play();
</script>
HTML
cd "$work"
touch smoke-pass
python3 -u -m http.server 18791 --bind 127.0.0.1 >http.log 2>&1 &
server=$!
env MOZ_HEADLESS=1 MOZ_CRASHREPORTER_DISABLE=1 \
	webbrowser --no-theme --headless --no-remote --profile "$work/profile" \
	http://127.0.0.1:18791/ >firefox.log 2>&1 &
browser=$!
for _ in $(seq 1 180); do
	if grep -q 'GET /smoke-pass?' http.log &&
	   grep -q 'codec-filter.*native messaging reply received' firefox.log; then
		if grep -E 'console.error: Policies:|Policies: Ignoring' firefox.log; then
			cat firefox.log >&2
			exit 1
		fi
		grep 'GET /smoke-pass?' http.log
		echo UFLINUX_BROWSER_SMOKE_PASSED
		exit 0
	fi
	kill -0 "$browser" 2>/dev/null || break
	sleep 2
done
cat http.log firefox.log >&2
exit 1
