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

## Layout

```
manifest.json                  Manifest V2, content scripts in both worlds
codecs.json                    static fallback table + documented defaults
background.js                  probe, prefs, effective allow-list, localStorage push,
                               the per-origin software fallbacks and their one reload
content/bootstrap.js           reads localStorage -> window.__uflinuxCodecAllowList,
                               merges in this origin's fallbacks, names the mode
content/mediacapabilities.js   codec/MIME parser + capability API patches, and the
                               record of which "no" was ours rather than the platform's
content/sdp.js                 setLocal/RemoteDescription m=video payload filter
content/playback.js            watches video elements; decides when the filter is what
                               broke the page (MAIN world)
content/fallback-relay.js      forwards that decision to the background (ISOLATED world,
                               the only script here with browser.* access)
options/options.html|.js       hardware report, mode, per-family toggles, fallback list
Makefile                       xpi packaging + probe/manifest install targets
host/uflinux-codec-probe.c     the native probe (libdrm + libva + V4L2, no GLib)
host/Makefile                  build / selftest / install
host/native-manifest.json.in   native-messaging manifest template
test/startup.js                background.js against stubbed WebExtension APIs
test/fallback.js               playback.js against a stubbed DOM
```

Only the files above (minus `host/`, `test/` and the Makefiles) go inside the xpi.

## How the pieces talk to each other

```mermaid
sequenceDiagram
    participant B as background.js
    participant H as uflinux-codec-probe (native host)
    participant S as browser.storage.local
    participant T as tab (origin localStorage)
    participant P as page scripts (MAIN world)
    participant R as fallback-relay.js (isolated world)
    B->>H: sendNativeMessage("uflinux_codec_filter_host", {probe:true})
    H-->>B: {"devices":[...],"codecs":{...},"probed_at":N}
    B->>B: fall back to codecs.json if the host is missing/fails
    B->>S: cache probe + prefs (mode, per-family overrides) + earned fallbacks
    B->>B: computeEffective() -> allow-list
    B->>T: tabs.executeScript(localStorage.setItem(...))
    T->>P: bootstrap.js -> window.__uflinuxCodecAllowList
    P->>P: patched isTypeSupported / canPlayType / getCapabilities / SDP
    P->>P: playback.js: this player failed with the list we gave it
    P->>T: write the widened list for this origin, and apply it now
    P->>R: postMessage({channel, families})
    R->>B: sendMessage({type:"playback-fallback"})
    B->>S: relax[origin] = {families, until, attempts}
    B->>T: publishToLocal(), so every open tab sees it
    B->>B: tabs.reload the asking tab, at most once
```

1. **Probe.** `background.js` asks the native host once per session start, with a
   15 s ceiling (see [Startup and its cost](#startup-and-its-cost)).
   The host opens each DRM render node, initialises the matching `*_drv_video.so`,
   and queries VAAPI profiles/entrypoints; it also walks `/dev/video*` for mem2m
   devices and enumerates each one's **OUTPUT** queue for coded-format fourccs (that
   is the queue a decoder is fed compressed video on; its CAPTURE queue yields raw
   frames, so it names no codecs). The ceiling is deliberately above what a healthy
   machine needs: a timeout is not a neutral outcome, it means "no probe data", which
   denies every family that needs hardware. Any failure inside the probe degrades to
   an empty device list and exit 0 — the probe never breaks a browser session.
2. **Fallback, in order of trust.** The host is optional, so each session starts
   with the best of what exists: this session's probe answer (`source: "native"`), the
   last answer this machine gave, kept in `browser.storage.local` for a day
   (`source: "snapshot"`), or the bundled `codecs.json` defaults
   (`source: "bundled"`). Families
   flagged `allow_without_hardware` (VP8, Theora — always software-decodable)
   stay allowed in every mode, so a failed probe can never break plain video. A probe
   that is deliberately not run — "allow all codecs" is on, so nothing would be
   filtered anyway — reports `source: "skipped"` with the reason, instead of letting
   the options page imply the host failed.
3. **Prefs.** The options page stores the filtering `mode` (`strict`, `adaptive`,
   `unrestricted` — and `unrestricted` is the old `allowAll` escape hatch, which is
   still what a stored `allowAll: true` means) plus per-family manual overrides in
   `browser.storage.local`. `computeEffective()` combines probe + defaults +
   overrides; `unrestricted` short-circuits everything.
4. **Crossing into the page.** Main-world content scripts have no `browser.*`
   access, so the bridge is `localStorage`, which is synchronous and available
   at `document_start`. The background writes key `uflinux.codecfilter.allow`
   with `{"allow":[...],"allowAll":bool,"mode":"strict"|"adaptive"|"unrestricted","probedAt":N,"source":"native"|"snapshot"|"skipped"|"bundled"|"none","relaxed":{origin:{"families":[...],"reason":str,"at":N,"until":N}}}`
   into every tab via `tabs.executeScript` (on startup, on `tabs.onUpdated`, and
   on each top-level `webRequest.onCompleted`), and `content/bootstrap.js`
   turns it into `window.__uflinuxCodecAllowList`. Three states, deliberately
   different: a value that is *there* is used (and `allowAll` in it yields
   `null`, *do not filter*); a value that is *not there yet* yields the bundled
   `codecs.json` defaults, because the first document after startup loses the race
   against the probe and a single-page app never re-runs `document_start` to
   correct itself; and a `localStorage` that *throws* (opaque origin) yields
   `null`, since guessing there would deny AV1 on machines that have it.
   `relaxed` is this origin's earned fallbacks, merged into the list by
   `bootstrap.js` and empty whenever the mode is not `adaptive`, so one write can
   never carry a mode and a fallback set that disagree with each other.
5. **Filtering.** `mediacapabilities.js` and `sdp.js` re-read
   `window.__uflinuxCodecAllowList` on every call, so a re-probe takes effect as
   soon as the page's copy of the allow-list changes. The background rewrites
   that copy on every navigation, and `bootstrap.js` additionally re-reads it on
   the `storage` event, which Firefox fires for sibling tabs of the same origin
   (it does not have to fire it for the document whose own isolated world did
   the write) — so a re-probe applies live in other tabs and on the next load in
   the current one.
6. **Earning a codec back.** `content/playback.js` (MAIN world) and
   `content/fallback-relay.js` (ISOLATED world) close the loop the other way: a
   document that fails to play writes its own widened copy of the key, applies it
   through the same publish hook a `storage` event uses, and posts a message the
   relay forwards to the background, which is the only realm that can persist it,
   re-publish it to every tab, and reload the tab that asked.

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
`vp9.2`, `av01`, `hevc`, `theora`. The parser in `mediacapabilities.js` handles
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
background persists `relax[origin]` for two weeks and re-publishes to every open tab;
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

## Startup and its cost

What one session start does, in the order it does it:

| step | cost |
| --- | --- |
| read `prefs` and the stored probe out of `browser.storage.local` | one storage read |
| fetch `codecs.json` | one read of a file inside the add-on, memoised for the life of the worker |
| publish an allow-list from the stored probe | no probe needed; this is what the session's first document sees |
| spawn the native host, once | one fork, one pass over `/dev/dri` and `/dev/video*` |
| write the allow-list into every open tab | one `tabs.executeScript` per tab, per frame |

Three properties of that sequence are worth defending, and `test/startup.js`
(`make check-startup`) is what defends them:

* **One probe per start.** It used to be three. The script's own body,
  `runtime.onStartup` and `runtime.onInstalled` each ran the whole path, each
  re-fetching the catalogue, and only a shared in-flight promise hid the duplication —
  and on an add-on update, where `onInstalled` forced, not even that. `onStartup` is
  not observed any more: the script body *is* the startup hook, and a background
  script is loaded once per session.
* **The stored answer goes out first.** `snapshot` in `browser.storage.local` holds
  the previous session's reply and is trusted for a day. Without it every cold start
  spends its first seconds advertising the bundled defaults — which deny AV1 and HEVC
  — on a machine that may have both, and a single-page app that loads inside that
  window keeps the answer it got. A probe that fails with a snapshot in hand keeps the
  snapshot and reports the failure, because the hardware has not changed since the
  answer was taken.
* **Do not ask what cannot matter.** With "allow all codecs" on, nothing is filtered,
  so the host is not started until the option is turned off; the options page says
  "Probe not run" and why rather than implying the host failed. An add-on update drops
  the snapshot — a codec vocabulary that changed between versions is exactly what a
  snapshot cannot survive — but does not re-probe, because the probe that already ran
  used the new files.

Each phase logs the milliseconds since the worker started to the add-on's own console,
so "it is slow to start" is answerable from `about:debugging` instead of arguable.

What is *not* startup work: `content/bootstrap.js` runs once per document per frame,
which is what a per-document decision costs. It reads one `localStorage` key and parses
one small object, and an idempotence flag keeps a re-injection from doing it twice.

Finally, the browser's own startup cache has to be on for any of this to be cheap: it
is what keeps the main-world scripts from being re-parsed per process.
`aports/uflinux-webbrowser/mozconfig.in` used to pass `--disable-startupcache`; the
comment there says why it no longer does.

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
* The native host is read-only and answers exactly one request shape; it never
  reads a request payload, never spawns anything, and cannot be coaxed into
  acting on page-supplied data, because only the extension talks to it
  (`allowed_extensions` is pinned to `codec-filter@uflinux`).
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
VP9 profile 1, because those are the families most commonly missing from older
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
* **A family is the whole granularity.** The probe sees `V4L2_PIX_FMT_AV1_FRAME`
  or `VAProfileAV1Profile0` and stops there: main-profile-only, 10-bit-only, or a
  1080p-class block that cannot do 4K all look like full support. The V4L2
  per-format `VIDIOC_G_FMT` limits and the VAAPI `VAConfigAttrib` caps would say
  more, and neither maps onto a MIME codec string.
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
                             # webRequest permission vs world:MAIN, the shipped
                             # default allow-list vs codecs.json, every content
                             # script the manifest names being in the archive and in
                             # both worlds, and the native host name against what
                             # Firefox accepts and what the template and the package say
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

`make xpi` stages the eleven content files under `build/xpi-stage/`, stamps them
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

## Validating without a build

```sh
python3 -m json.tool manifest.json codecs.json
python3 -m json.tool <(sed 's|\${PROBE_PATH}|/usr/bin/true|' host/native-manifest.json.in)
node --check background.js content/bootstrap.js content/mediacapabilities.js \
              content/sdp.js content/playback.js content/fallback-relay.js \
              options/options.js test/startup.js test/fallback.js
```

## Manifest notes

`content_scripts[].world: "MAIN"` was checked against MDN's
`manifest.json/content_scripts` page and `mdn/browser-compat-data`: it is
supported in Firefox 128+. `strict_min_version` is therefore **153.0**, the
version this package builds: below 128 the key is ignored, the scripts load in the
isolated world, and every patch then applies to the wrong world — the extension
looks installed and filters nothing, which is a silent failure no user can
diagnose. Raising the floor turns that into an install-time refusal instead.
`make check-xpi` asserts the pair (MAIN world ⇒ floor ≥ 128) so the manifest cannot
drift back. `tabs.executeScript()` has **no** `world` option in Firefox, so the
background's injection runs in the extension's isolated world; that is still
correct, because `localStorage` is per-origin and shared by both worlds of the same
tab.

There are two `content_scripts` entries, and both are load-bearing. The MAIN-world
one patches the page's own API calls and watches playback; the ISOLATED one is the
only script with `browser.*`, so it is the sole route by which a page's failure can
be persisted. Delete either and the add-on still installs and still filters — it just
never notices that it broke something. `make check-xpi` asserts the archive carries a
script in each world, that every script the manifest names is actually in the archive,
and that `STORAGE_KEY` is the same string in `content/bootstrap.js` and
`content/playback.js`; that last one is worth naming, because the monitor writes the
key and the bootstrap reads it, and a typo in either produces a fallback that quietly
does nothing.

`host/native-manifest.json.in` is a template, so validate it after substituting
`${PROBE_PATH}` (the APKBUILD uses `envsubst`; the Makefile's `manifest` target
uses `sed`). The extra `description` and `_comment` keys are ignored by Firefox.

### The host name

The name is the one part of that file that cannot be wrong. Firefox resolves a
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

## Manual smoke test

1. Load the unpacked directory as a temporary add-on (`about:debugging`).
2. In `about:debugging#/runtime/this-firefox`, open this add-on's console and run:

   ```js
   await browser.runtime.sendNativeMessage("uflinux_codec_filter_host", {probe: true})
   ```

   A device list plus a codec map means the whole native-messaging path works.
   `Application not found` means the name, the file name or the install path is
   wrong, and this console is the only place Firefox says so.
3. Open <https://webmproject.org/webm/vp9/> or YouTube and check the options page
   shows the probed device list and reports "Live probe from
   uflinux_codec_filter_host" — not "built-in defaults", which means step 2 failed.
   "…from an earlier session" is fine and means the probe has not answered yet (or
   failed this time, which the same line says); "Probe not run" is only right with
   "Allow every codec" as the mode.
4. In the page console:
   `MediaSource.isTypeSupported('video/mp4; codecs="av01.00.05.00"')` should be
   `false` on a machine without AV1 decode, and
   `MediaSource.isTypeSupported('video/mp4; codecs="avc1.42E01E,mp4a.40.2"')`
   should stay `true`.
5. Pick "Allow every codec" in the options page and re-check — the first call
   must become `true` again after the tab's localStorage is rewritten (reload
   the tab if it was already open).

The fallback needs a machine where the filter actually denies something the browser
could decode, so the honest test is to force it: set a family to "Never allow" (AV1
works on any machine that has the decoder), open a page that only serves that family,
and then in the page console:

```js
// What the patch layer saw, and what it would hand back:
window.__uflinuxCodecFilterUtil.hiddenFamilies();     // e.g. ["av01"]
window.__uflinuxCodecFilterUtil.starvedContainers();  // e.g. ["video/mp4"]
window.__uflinuxCodecFilterPlayback.outcome();        // what the monitor decided
JSON.parse(localStorage.getItem("uflinux.codecfilter.allow")).relaxed;
```

An empty `hiddenFamilies()` means the platform itself refused that codec, so there is
nothing to give back and the fallback is right to stay out of the way. After a
fallback has been recorded, the options page lists the origin under "Given back after a
failure", the toolbar icon carries an `SW` badge, and switching the mode to strict
empties `relaxed` in the payload without forgetting the stored entry.

An installed browser can be checked without the extension in the loop: run
`/usr/lib/uflinux-webbrowser/bin/uflinux-codec-probe --selftest` as the user who runs
the browser, not as root, and read its `"error"` against `id` and
`ls -l /dev/dri/renderD* /dev/video*` — a `Permission denied` there is group
membership, not a missing decoder. `vainfo --display drm --device
/dev/dri/renderD128` is the independent answer for the VAAPI half, and `about:support`
shows what the media backend itself believes it can decode.
