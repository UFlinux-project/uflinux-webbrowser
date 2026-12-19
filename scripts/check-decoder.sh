#!/bin/sh
# Run in the desktop session to see which backend Firefox actually selects.
# Set MOZ_HEADLESS=1 for CI (headless rendering can select another decoder).
set -eu
app=${UFLINUX_WEBBROWSER_APPDIR:-/usr/lib/uflinux-webbrowser}
work=$(mktemp -d)
pid=
# Referenced only from the trap, so shellcheck sees the body as unreachable
# (SC2317) and the function as unused (SC2329); both are true and both are fine.
# shellcheck disable=SC2317,SC2329
cleanup() {
	if [ -n "$pid" ]; then
		kill "$pid" 2>/dev/null || :
		wait "$pid" 2>/dev/null || :
	fi
	rm -rf "$work"
}
trap cleanup EXIT
mkdir "$work/profile"
printf '%s\n' 'user_pref("media.autoplay.default", 0);' \
	'user_pref("devtools.console.stdout.content", true);' >"$work/profile/user.js"
unzip -p "$app/browser/extensions/codec-filter@uflinux.xpi" options/check.mp4 >"$work/check.mp4"
cat >"$work/check.html" <<'HTML'
<!doctype html>
<title>UFLinux H.264 playback check</title>
<video muted></video>
<script>
const player = document.querySelector("video");
player.onended = () => {
  const {totalVideoFrames, droppedVideoFrames} = player.getVideoPlaybackQuality();
  if (totalVideoFrames > droppedVideoFrames)
    console.log("UFLINUX_VIDEO_PASS", totalVideoFrames, droppedVideoFrames);
};
player.src = "check.mp4";
player.play();
</script>
HTML
MOZ_LOG=PlatformDecoderModule:4 "$app/firefox" --no-remote --profile "$work/profile" \
	"file://$work/check.html" >"$work/log" 2>&1 &
pid=$!
for _ in $(seq 1 30); do
	if grep -q UFLINUX_VIDEO_PASS "$work/log"; then
		grep 'initialized - description:' "$work/log" || echo 'Decoder backend unknown'
		awk '/UFLINUX_VIDEO_PASS/ {print "Total frames", $(NF-1), "dropped", $NF}' "$work/log"
		exit 0
	fi
	kill -0 "$pid" 2>/dev/null || break
	sleep 1
done
echo 'H.264 playback did not complete' >&2
tail -n 15 "$work/log" >&2
exit 1
