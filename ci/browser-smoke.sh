#!/bin/sh
# Run as an unprivileged user inside the installed target system.
set -eu
work=$(mktemp -d)
server='' browser=''
# shellcheck disable=SC2329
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
cat >"$work/index.html" <<'HTML'
<!doctype html>
<title>UFLinux browser smoke test</title>
<script>
const module = new WebAssembly.Module(new Uint8Array([
  0,97,115,109,1,0,0,0,1,5,1,96,0,1,127,3,2,1,0,
  7,7,1,3,114,117,110,0,0,10,6,1,4,0,65,42,11
]));
const run = new WebAssembly.Instance(module).exports.run;
let sum = 0;
for (let i = 0; i < 10000; i++) sum += run();
if (sum === 420000) fetch('/smoke-pass');
</script>
HTML
cd "$work"
python3 -u -m http.server 18791 --bind 127.0.0.1 >http.log 2>&1 &
server=$!
env MOZ_HEADLESS=1 MOZ_CRASHREPORTER_DISABLE=1 \
	"$app/firefox" --headless --no-remote --profile "$work/profile" \
	http://127.0.0.1:18791/ >firefox.log 2>&1 &
browser=$!
for _ in $(seq 1 180); do
	if grep -q 'GET /smoke-pass ' http.log; then
		echo UFLINUX_BROWSER_SMOKE_PASSED
		exit 0
	fi
	kill -0 "$browser" 2>/dev/null || break
	sleep 2
done
cat http.log firefox.log >&2
exit 1
