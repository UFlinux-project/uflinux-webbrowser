# UFLinux Codec Filter

An h264ify-style WebExtension that makes web pages see **only the video codecs
this machine can actually decode**, according to the local VAAPI drivers and V4L2
mem2m devices. Players that ask `MediaSource.isTypeSupported()` /
`canPlayType()` / `RTCRtpSender.getCapabilities()` about an unsupported family
get a negative answer and fall back to a format that works, instead of selecting
e.g. AV1 and then stalling on a black rectangle.

Filtering that strict would be a filter that can break a site it never looked at,
so the default mode is adaptive: when a page proves it cannot play anything with the
filtered list, and the codec it wanted is one **Firefox itself says it can decode**,
that codec is given back to that site alone. See
[Software fallback](#software-fallback) for what counts as proof and what does not.

Everything here lives under `extensions/codec-filter/`. The extension id is
`codec-filter@uflinux`; the native host is `uflinux_codec_filter_host`. The host is
named with underscores, not hyphens, because Firefox validates native host names
against `^\w+(\.\w+)*$` before it spawns anything and rejects the manifest outright
if it does not match - see [Manifest notes](#manifest-notes).

## Video diagnostics

Open **Tools → Video diagnostics** or use the extension popup. The popup shows
the current HTTP(S) site's allowed codecs, filter mode and a snapshot of the
playing video's frame counters in the main document. The full page lists
driver limits, saved site rules and exceptions. **Copy report** excludes URLs,
site exceptions and the cache key. Every string here is translated from the
catalogs in `po/` (see `po/README.md` for the pipeline and `locales.json` for
the list the language menu offers); English is the fallback for any string a
catalog is missing, and Czech is the one catalog `make check` requires to be
complete.

**Test playback** plays a one-second local H.264 clip on machines advertising
H.264, or VP8 otherwise. The result shows dropped frames and the browser's
power efficiency estimate. To inspect the decoder Firefox actually picked, run
`scripts/check-decoder.sh` from the repository with the package installed.
It uses a temporary profile, `unzip` and the desktop display. Headless results
may differ from desktop playback.

The samples are generated locally with FFmpeg using these commands from the
extension directory.

```sh
ffmpeg -f lavfi -i testsrc2=size=320x180:rate=24 -t 1 -c:v libx264 -preset slow -crf 31 -an -movflags +faststart options/check.mp4
ffmpeg -f lavfi -i testsrc2=size=160x90:rate=15 -t 1 -c:v libvpx -b:v 100k -an options/check.webm
```

## Probe and frame updates

The background script stores the hardware result in extension storage for up
to one day. It asks the native host to validate a cache key based on the
device nodes, kernel, driver libraries and probe executable. A match avoids
initializing the drivers again. A mismatch runs a full scan and invalidates
the old result even if the new scan fails. **Detect again** forces a full scan.

The patch layer runs in the top document, not in every frame. A frame the user
cannot see has no badge to explain a denial and no popup to relax it, and four
patched scripts in every ad iframe of a news page is four patched scripts nobody
can account for. An embedded player that is told about everything Firefox
supports behaves the way it did before this add-on existed: a software decode,
not a broken page.

The isolated relay does run in every HTTP(S) frame. The background script uses the
browser-supplied frame URL to select the site's mode and unexpired fallback.
It sends only changed settings through the frame's port. The relay updates
`uflinux.codecfilter.allow` in that origin's storage for the next navigation -
which is what makes the first top-level visit to an origin previously only seen
inside an iframe start filtered rather than on bundled defaults - and dispatches
a live update for the current document. This works even when storage writes fail.
A first visit can use bundled defaults until the reply arrives. Players that
already selected a stream may need to ask again.

The full site map stays in extension storage. The bootstrap removes old
multi-site payloads when an origin is revisited. A site can inspect its own
effective configuration, including codec limits.

### What is patched

| API | Behaviour for a disallowed video family |
| --- | --- |
| `MediaSource.isTypeSupported`, `ManagedMediaSource.isTypeSupported` | `false` |
| `HTMLMediaElement.prototype.canPlayType` | `""` (the "maybe/empty" answer) |
| `navigator.mediaCapabilities.decodingInfo()` | resolves `{supported:false, smooth:false, powerEfficient:false}` |
| `RTCRtpSender/RTCRtpReceiver.getCapabilities("video")` | matching entries spliced out of `answer.codecs` |
| `RTCPeerConnection.setLocalDescription` / `setRemoteDescription` | `m=video` format list rewritten, dead `a=rtpmap:`/`a=fmtp:`/`a=rtcp-fb:` lines dropped |
| `navigator.mediaDevices.getUserMedia` | untouched — this is about decode, not capture |

Audio-only codec strings (`mp4a.*`, `opus`, `vorbis`, `fLaC`, …) are always
passed through unchanged. Each patch is guarded (only installed if the API
exists), idempotent (a flag per patched function), and never throws where the
original wouldn't.

`decodingInfo()` is in the list because it is the API a current web player asks
when it chooses a stream, and it is a separate question from `canPlayType()`: a
page told "no" synchronously can still be told "yes, smoothly, efficiently" here
and act on that. Patching three of four entry points is how a machine with H.264
hardware ends up being handed an AV1 adaptation set.

### Codec vocabulary

Families: `h264`, `vp8`, `vp9` (wildcard for any profile), `vp9.0`, `vp9.1`,
`vp9.2`, `vp9.3`, `av01`, `hevc`, `theora`. The parser in `mediacapabilities.js` handles
`video/mp4; codecs="avc1.42E01E,mp4a.40.2"`, RFC 6381-style `codecs=avc1.640028`
without quotes, multiple comma-separated codecs (a container string is allowed
only if *every* video codec in it is allowed), `vp09.00.10.08` profile extraction
from the third field, and the `av01.00.04.0` profile byte. Prefix map:
`avc1`/`avc3`→h264, `hev1`/`hvc1`→hevc, `vp08`→vp8, `vp09`→vp9 (+profile),
`vp9`/`vp9.2`→vp9, `av01`→av01, `thea`→theora.

## Software fallback

Filtering on the probe's answer is right for the machine and wrong for the site in
exactly one situation: the codec the page wanted is one **Firefox can decode in
software** and this extension refused to mention. Nothing here can tell a page "you
may decode this" — the browser never needed permission for that — so what the filter
can actually break is a site's *choice*, and the symptom is a player that gives up
rather than one that stutters.

That distinction is what makes the fallback safe. `patchStatic()` calls the platform's
original first and only then overrides it, so at the moment of every denial the
extension holds both answers and can record "Firefox said yes, we said no". A
fallback therefore never re-advertises anything the browser itself did not approve,
needs no second probe, and cannot make a working page worse. Only an unambiguous yes
counts as a candidate — `isTypeSupported(true)`, `canPlayType("probably")`,
`decodingInfo({supported:true})`, a codec present in `getCapabilities()` — because a
bare `"maybe"` is the platform hedging and re-advertising on a hedge is how a shim
starts causing failures instead of fixing them.

Three things count as proof that the filtered list is what broke the page:

| Trigger | What was observed | Why it is the filter's fault |
| --- | --- | --- |
| `container` | Every video family the page asked about was denied **by us**, at least one of those the platform would have played, and it was told yes to nothing at all | The site has already concluded this browser cannot play its video and is about to say so in its own UI. Visible with no media element, which is the only failure class the patch layer can catch on its own. |
| `error` | `MEDIA_ERR_DECODE` (3) or `MEDIA_ERR_SRC_NOT_SUPPORTED` (4) on a `<video>` | A player that picked a source and then could not decode it, on a page that had a candidate it was told "no" to. |
| `starved` | Playing, `readyState ≥ 3`, rendered, data buffered ahead of the playhead, and no new presented frame for two one-second windows | The black rectangle. Presented frames are the question; `getVideoPlaybackQuality().totalVideoFrames` answers it, `currentTime` is the fallback where that is missing. |

Deliberately **not** triggers, each of which looks identical from the outside: a
hidden document (frames legitimately stop when the tab is throttled), `error.code 1`
(the site changed `src`) and `2` (the network), an element with a `mediaKeys` session
(DRM fails for its own reasons), an element with no video size (audio-only), one that
is not rendered (a preview the player keeps parked), and nothing buffered ahead of
the playhead (a rebuffer). Reacting to any of those is a page reloading for a reason
nothing in the interface explains, which is why `make check-fallback` is mostly
assertions that the monitor stays quiet.

What happens then, in order: the document writes the wider list into its own origin's
`localStorage` and republishes, so the current player sees it without a reload; the
background persists `relax[origin]` for two weeks and updates connected frames for that origin;
and if that element is still broken four seconds later, or there was no element to
wait on, the background reloads that tab once. `browser.tabs.reload` needs no extra
permission, and the guard is per tab and per origin and lives only in memory, so the
worst case the whole feature can do to a site is one surprise reload per tab.

Bounds, all of them there to stop a retry loop: one widening per element, one reload
per element, one reload per tab per origin, and three reports per origin in total —
after that the codecs stay given back (the browser can decode them, so keeping them
advertised costs nothing) but nothing is retried and nothing is reloaded again.
`clear-relaxations` from the options page forgets all of it at once.

### Modes

| Mode | Advertises | On a page that cannot play |
| --- | --- | --- |
| `strict` | Only what the probe found in hardware | Reports the badge, changes nothing. This is the pre-1.1 behaviour, byte for byte: `playback.js` installs nothing at all. |
| `adaptive` | Same, plus what each site earned back | Everything above. The default. |
| `unrestricted` | Everything Firefox supports | Nothing is filtered, so nothing can fail this way. The old "allow all codecs" checkbox; a stored `allowAll: true` still means this. |

A stored prefs object with no `mode` reads as `unrestricted` if `allowAll` is true and
`adaptive` otherwise, and a document that has seen no value at all uses `adaptive` —
the mode whose worst case is a busier CPU.

### What the fallback cannot fix

A black screen where the codec **was** allowed is not the filter's failure and no
amount of widening helps. `aports/uflinux-webbrowser/vendor-prefs.js` pins
`media.hardware-video-decoding.force-enabled`, so on a driver that advertises a
profile it cannot actually run, Gecko is told to use the block that then produces
nothing; the fix there is a decoder retry in `dom/media/platforms/`, not a different
advertised list. The monitor still classifies that case correctly (it is the `starved`
trigger) and still does the only thing available to it: it widens what it can and asks
for one reload, which helps when the site has another family to fall back to once the
list is wider, and does nothing when it has none.

## Rule precedence

A saved site mode overrides the global mode. Off bypasses filtering entirely.
In both filtered modes **Never allow** wins over a remembered fallback and
**Always allow** bypasses hardware restrictions. Strict mode keeps the
software baseline and disables adaptive retries. The extension cannot add
support for a codec Firefox cannot decode.

## Threat model

**This is a compatibility shim, not a security boundary.** The patches run in
the page's own JavaScript realm:

* A site can read the original function back (`document.createElement("video")`
  via an iframe of its own, `contentWindow` snapshots, or simply re-deriving
  behaviour from `HTMLMediaElement.prototype` in a fresh same-origin iframe),
  and it can always detect the patch because `Function.prototype.toString()` of
  a patched method shows our wrapper.
* Fingerprinting scripts can therefore infer both that the filter exists and
  what the underlying hardware supports — the filter changes *which* codecs are
  advertised, not how much the page can learn.
* Sites that ignore capability probing entirely (play AV1 and hope) are
  unaffected by anything here; the real protection in that case is the
  platform's own software-decode fallback.
* The read-only native host accepts a probe request or a cache key from
  `codec-filter@uflinux`. Only the background script calls it.
* The fallback uplink *is* page-supplied data: a script in the page can post the
  same `{channel:"__uflinuxCodecFilter"}` message the monitor posts, and the relay
  forwards it. What that can achieve is bounded by what the background does with it
  — every family name is checked against `codecs.json` before it is stored, a
  relaxation only ever adds a family the platform itself approved, the whole map is
  per-origin and expires, and the reload it can trigger is one per tab and only for
  a tab that just reported a failure. The worst outcome a site can cause by forging
  one is that it is told yes about a codec its own browser can already decode.

The one thing it *is* trusted for: making the failure mode of an unsupported
codec a clean player fallback rather than a stalled pipeline.

## Defaults

`codecs.json` carries the reasoning per family. In short: default-allow H.264
(all profiles), VP8, VP9 profile 0 and 2, Theora; default-deny HEVC, AV1 and
VP9 profiles 1 and 3, because those are the families most commonly missing from older
VAAPI drivers (pre-Mesa-20 AMD, Bay Trail/Haswell-era Intel, most `nouveau`)
while being the ones modern players most eagerly pick.

The mode defaults to `adaptive`, and a fallback a site earned lasts two weeks. Both
are choices about who pays for a wrong guess: in `adaptive` the cost of guessing wrong
is one codec advertised that the browser already said it could decode, and in `strict`
it is a site that shows the user an "unsupported browser" page.

## Known limits

What the probe answers is "some decoder on this machine can take this coded
format", which is close to but not the same as "the page may be told yes":

* **The codec set is the union across devices.** A machine with an Intel GPU that
  decodes H.264 and a stateless V4L2 decoder that does AV1 is reported as decoding
  both, while Firefox's media backend picks one device and may be the one without
  AV1. Per-device answers would need the probe to know which decoder the media
  stack chose, which is not something Linux exposes.
* **Limits depend on the driver.** VA-API reports decode profiles, available
  output bit depths and maximum dimensions. V4L2 reports coded formats and,
  when available, frame sizes. Missing limits remain unknown. MIME checks use
  explicit profiles. MediaCapabilities also checks requested dimensions.
  Surface limits cannot guarantee smooth playback at a given frame rate.
* **Detecting a decoder is not the same as Firefox using it.** The browser decodes
  through its own VA-API path, and a V4L2-only decoder is used only where the media
  backend is wired to one (Raspberry Pi being the case that matters). A family the
  probe found on a device Firefox never opens therefore costs a software decode it
  might have managed — the failure mode is a busier CPU, never a broken page.
* **Encode-only hardware is reported and denied.** An encoder is a mem2m node whose
  OUTPUT queue names no codecs, so it shows up in the options page device list
  without adding a family.
* **A widening only lands where the site asks again.** The list changes immediately
  for the document that earned it, but a player that cached its codec choice at
  startup keeps acting on the old answer, which is why the fallback can ask for one
  reload. An MSE player (YouTube, and anything built on `ManagedMediaSource`) only
  ever re-asks after a player reinitialisation, so for those the reload *is* the
  retry; a plain `<video src>` player would have re-run `canPlayType()` on its own.
* **A site that never asked cannot be helped.** The fallback candidates come from
  answers the platform already gave, so a page that plays an unsupported codec on
  spec without probing anything leaves the monitor with an empty candidate set and
  nothing to do but stay quiet. That is the same limit the filter itself has, seen
  from the other side.

## Install layout

The `uflinux-webbrowser-codec-filter` subpackage installs three things; the
top-level `Makefile` has a target for each:

| path | produced by |
| --- | --- |
| `/usr/lib/uflinux-webbrowser/browser/extensions/codec-filter@uflinux.xpi` | `make check-xpi OUT=$pkgdir/usr/lib/uflinux-webbrowser/browser/extensions/codec-filter@uflinux.xpi` |
| `/usr/lib/uflinux-webbrowser/bin/uflinux-codec-probe` | `make install-probe PREFIX=/usr/lib/uflinux-webbrowser DESTDIR=$pkgdir` |
| `/usr/lib/mozilla/native-messaging-hosts/uflinux_codec_filter_host.json` | `make install-manifest PREFIX=/usr/lib/uflinux-webbrowser DEST=/usr/lib/mozilla/native-messaging-hosts DESTDIR=$pkgdir` |

The extension is shipped **packed, in the application scope**, and that is the
only place it is installed. `browser/extensions/*.xpi` is the scope
`--with-unsigned-addon-scopes=app,system` (see `mozconfig.in`) exempts from the
signing requirement, which an xpi we built and nobody else signed needs. There is
deliberately no `ExtensionSettings` policy for it:

```json
"ExtensionSettings": {
  "codec-filter@uflinux": {
    "installation_mode": "force_installed",
    "install_url": "file:///usr/lib/uflinux-webbrowser/browser/extensions/codec-filter@uflinux.xpi",
    "updates_disabled": true
  }
}
```

looks equivalent and is not: a policy install lands in the *profile* scope, which
is not exempt, so the same file fails with `SIGNEDSTATE_REQUIRED` on every startup
— and because the profile location outranks the application one, the failed copy
shadows the working builtin. The result is an add-on that shows as installed and
filters nothing. One add-on, one scope.

The file name must still be exactly `codec-filter@uflinux.xpi` (it is also the
`browser_specific_settings.gecko.id`, which is what Firefox keys the install on).
`make install-manifest` renders `host/native-manifest.json.in` with `PROBE_PATH`
defaulting to `$(PREFIX)/bin/uflinux-codec-probe`, so passing `PREFIX` once keeps
the binary and the manifest's `"path"` the same string by construction; the APKBUILD
then asserts exactly that. (Passing `PROBE_PATH` by hand is how the manifest came
to name `//usr/lib/…` for a while.)

## Building and testing

```sh
make xpi                     # -> ./codec-filter@uflinux.xpi
make xpi OUT=$pkgdir/…/codec-filter@uflinux.xpi SOURCE_DATE_EPOCH=$SOURCE_DATE_EPOCH
make check-xpi               # build + verify zip, MV2 manifest, id, member list,
                             # native messaging permission vs world:MAIN, the shared
                             # contract in constants.js (loaded first everywhere, its
                             # allow-list equal to what codecs.json decides, named by
                             # nowhere but that file), every content script the
                             # manifest names being in the archive and in both worlds,
                             # and the native host name against what Firefox accepts
                             # and what the template and the package say
make check-startup           # background.js in a stubbed browser: one probe per
                             # start, one catalogue read, and what a page is told
                             # before the probe answers (needs node)
make check-fallback          # playback.js in a stubbed DOM: which playback failures
                             # it acts on, the longer list it leaves alone, and that
                             # it widens and reloads at most once each (needs node)
make probe                   # delegates to host/Makefile
make selftest-probe          # ./uflinux-codec-probe --selftest | python3 -m json.tool
make install-probe    PREFIX=/usr/lib/uflinux-webbrowser DESTDIR=$pkgdir
make install-manifest DEST=/usr/lib/mozilla/native-messaging-hosts DESTDIR=$pkgdir
make clean
```

`make xpi` stages the extension files under `build/xpi-stage/`, stamps them
with `SOURCE_DATE_EPOCH` when set (Info-ZIP 3.0 ignores the variable itself),
and feeds a `LC_ALL=C`-sorted file list to `zip -X -9 … -@`, which stores
exactly those names and no directory entries. Two runs of the same tree with
the same epoch are byte-identical.

The probe itself can also be built standalone from `host/`:

```sh
cd host
make            # pkg-config libdrm libva, plus -lva-drm (see note below)
make selftest
make install PREFIX=/usr/lib/uflinux-webbrowser
make install-manifest PROBE_PATH=/usr/lib/uflinux-webbrowser/bin/uflinux-codec-probe
```

`--selftest` prints the JSON it would advertise and always exits 0, so CI can
compile and run the probe on a machine with no GPU at all. Such a machine reports
`"devices": []` **plus an `"error"`**: not being able to open a render node is the
probe having learned nothing, which is a different answer from opening one and
finding no usable profile, and the extension treats them differently (bundled
defaults versus the probe's verdict). Without arguments the binary speaks native
messaging instead: a 4-byte little-endian length prefix plus JSON on stdin, same
framing out.

### CI container recipe

Verified in `alpine:3.24` (linux/x86_64) with:

```sh
apk add --no-cache build-base libdrm-dev libva-dev linux-headers pkgconf make python3 zip
```

That set compiles the probe warning-free, and `--selftest` in the container
(no `/dev/dri`, no `/dev/video*`) exits 0 with `"devices": []` and an `"error"`
string — the "nothing observed" path, not a crash. The APKBUILD's `build()` runs
`make selftest-probe` on every arch, emulated ones included, so broken JSON from
the probe is a build failure rather than a browser that silently stops filtering.
`python3` and `zip` are only needed for the `selftest` /
`xpi` targets and the JSON checks, not for the compile.

Notes for whoever packages this:

* **`-lva-drm` is required.** `vaGetDisplayDRM()` lives in `libva-drm.so`, not
  `libva.so`; `pkg-config --libs libva` alone produces an undefined reference.
  Alpine ships a `libva-drm.pc` module (not `va-drm`), but the Makefile passes
  `-lva-drm` explicitly so it links either way.
* `makedepends` needs `libdrm-dev libva-dev linux-headers`.
* The linked binary depends on nothing beyond `libdrm`, `libva`, `libva-drm`
  and libc — verified with `ldd` in the Alpine container.
* There is no public libdrm "list capable devices" flag set: `drmGetDevices2()`
  is called with `flags = 0` and the results are filtered on
  `available_nodes & (1 << DRM_NODE_RENDER)`.
* There is no `V4L2_CAP_M2M` macro, but there are `V4L2_CAP_VIDEO_M2M` and
  `V4L2_CAP_VIDEO_M2M_MPLANE`, which is what the v4l2-mem2m core reports. Drivers
  that fill `QUERYCAP` themselves — most vendor decoders — advertise
  `V4L2_CAP_STREAMING` plus both queues (`_VIDEO_CAPTURE`/`_MPLANE` and
  `_VIDEO_OUTPUT`/`_MPLANE`) instead. Either shape is a mem2m node and either is
  accepted.
* Those bits are read from `device_caps` when the driver sets
  `V4L2_CAP_DEVICE_CAPS`, and from `capabilities` otherwise. `device_caps` describes
  the node that was opened; `capabilities` describes the whole device, so on a
  capture card that also has an output node it claims both queues and looks exactly
  like a decoder.
* Coded formats are enumerated on the **OUTPUT** queue: on a decoder that is the
  queue fed the compressed stream, while the CAPTURE queue yields raw frames and
  names no codecs. Enumerating CAPTURE instead finds nothing on a decoder *and*
  finds the codecs on an encoder, so an encode-only device gets reported as a
  decoder. Enumerating OUTPUT cannot make that mistake.
* Both spellings of a family are matched: the codec-stream fourccs (`H264`, `VP80`,
  `VP90`, `HEVC`, `AV1F`) and the stateless parsed-payload ones (`S264`, `VP8F`,
  `VP9F`, `S265`), which newer drivers expose instead of the old ones. `codecs.json`
  lists both per family. Emulated formats (`V4L2_FMT_FLAG_EMULATED`) are skipped:
  those are the kernel doing the decoding in software, which is not what is asked.
* The libva symbols are `VAProfileVP8Version0_3` (not `..._0_4`),
  `VAEntrypointVLD` (there is no `VAEntrypointVideoDec`/`VAEntrypointSLicedata`),
  and `vaGetDisplayDRM()` + `vaSetDriverName()` + `vaInitialize()`.
* Driver candidates are globbed from the usual `dri` directories and sorted so
  vendor drivers (`iHD`, `i965`, `radeonsi`, `amdgpu`, `nouveau`, `r600`,
  `vmwgfx`) win over generic ones.

## Manifest notes

Run `make check-xpi check-startup check-fallback` for packaging, startup,
frame isolation, codec limits and playback behavior. The installed browser
smoke test also checks the native messaging exchange, the first document's
live configuration, policy errors, WebAssembly and video playback.

The package runs `make install-manifest` to substitute `${PROBE_PATH}` in
`host/native-manifest.json.in`. Firefox rejects unknown fields such as `_comment`
and reports “No such native application” even when the file exists.
`make check-xpi` checks the field names against Firefox's stdio manifest schema.

### The host name

Firefox resolves a
native host by joining a search directory with `<name>.json`, and before it spawns
anything it validates the name against `^\w+(\.\w+)*$` — letters, digits and
underscores, with dots allowed only between those — and rejects the manifest
outright otherwise. A hyphen in the name is therefore not a cosmetic difference:
`sendNativeMessage()` throws `Application not found`, the probe is never started,
the options page reports "built-in defaults", and AV1 and HEVC stay denied on a
machine that has both in hardware. Nothing in the browser's own UI says so.

Three artefacts have to agree on it: `HOST` in `background.js`, the template's
`"name"`, and the installed file name. `host/Makefile` reads the name out of the
template rather than repeating it, refuses to build if it is not in the accepted
form, and `make check-xpi` compares the shipped `background.js` against the
template — so the name can only drift by changing one of them and never building.

### One copy of each shared value

The storage key, the message channel, the default allow-list and the relaxation
lifetime are each needed by more than one realm, and the three realms here cannot
import each other: the content scripts are classic scripts in the page's own realm,
where an ES module is a global the page can see and rewrite and `import()` resolves
too late for a document that is filtered at `document_start`, and the worker shares
nothing with either world except messages. So the shared values are one script,
`constants.js`, which the manifest lists before every script that reads it, and which
freezes its object because page code runs in the same realm as the copy the `MAIN`
world reads.

That is only as good as the build's willingness to check it, so `make check-xpi`
asserts the three ways this can rot: the file loading after a consumer rather than
before it, its `defaultAllowList` not being the list `codecs.json` decides, and a
consumer spelling one of the values out a second time anyway. The last of those is
the failure the mechanism exists to prevent — a fallback written under one key and
read under another is a fallback nobody sees, and a list kept twice is a document
filtered on a list nobody chose.

## Manual smoke test

Open a new HTTP(S) origin. Change its filter to Off and back to Strict.
The value of `window.__uflinuxCodecAllowList` should update without a reload.
A different origin should retain its original settings. Run **Detect again**
and verify the device list, then run **Test playback** under Advanced.
