# Preferences, policies and patches

Three mechanisms decide what the browser does on first run. They are layered
deliberately: a **policy** is forced and cannot be changed in the UI, a **pref**
is a default the user may change, and a **patch** removes something that has
neither.

## `vendor-prefs.js` — 87 defaults

Compiled into the binary, applied once on first run, and changeable afterwards.
Grouped by what they are for:

**Behaviour the request asked for**
- `browser.tabs.unloadOnLowMemory = true` — discard background tabs under memory
  pressure instead of swapping the whole process.
- `network.trr.mode = 0` — plain system resolver. No built-in DoH provider, no
  mode 2/3 fallback (see `0120-uflinux-system-dns.patch`).
- `media.videocontrols.*` — 14 entries: the video-overlay surface is trimmed to
  the controls that survive `0130-uflinux-pip-off.patch`.

**Telemetry and studies**
`toolkit.telemetry.enabled`, `datareporting.healthreport.uploadEnabled`,
`app.shield.optoutstudies.enabled`, `app.normandy.enabled`,
`nimbus.rollouts.enabled`, `browser.ml.*` (3), `breakpad.reportURL`,
`datareporting.policy.*`.

**Marketing surface**
`browser.urlbar.*` (10: no sponsored suggestions, no quicksuggest, no
search-trending), `browser.newtabpage.*` (5: no discoverystream, no
personalisation), `browser.vpn_promo.enabled`, `sidebar.revamp`,
`browser.about.*`, `extensions.langpacks.prompted`, `extensions.auto.*`.

**Privacy**
`privacy.trackingprotection.*` (3), `privacy.donottrackheader.enabled`,
`privacy.firstparty.isolate`, `privacy.query_stripping.enabled`,
`signon.autofillForms`, `browser.formfill.*`, `browser.privatebrowsing.*`,
`dom.security.https_only_mode`, `geo.enabled`.

**Platform integration**
`network.prefetch-next`, `network.dns.disablePrefetch`, `network.predictor.enabled`,
`network.captive-portal-service.enabled`, `network.http.referer.*`,
`media.autoplay.*` (2), `media.gmp.*`, `media.eme.*`, `media.av1.enabled`,
`media.peerconnection.*`, `media.hardwaremediakeys.enabled` (2),
`widget.dmabuf.force_enabled`, `gfx.webrender.all`, `toolkit.legacyUserProfileCustomizations.stylesheets`
(true, so the GNOME theme's `userChrome.css` applies), `dom.webnotifications.*`,
`identity.fxaccounts.*`, `browser.shell.*`, `browser.taskbar.*`,
`browser.toolbars.*`, `browser.download.*`, `browser.safebrowsing.*` (2).

## `policies.json` — 30 enterprise policies

Deployed to the system `distribution/` directory, so they win over anything the
user or a sync sets. `DisableTelemetry`, `DisableFirefoxStudies`,
`DisableRemoteImprovements`, `UserMessaging`, `FirefoxSuggest`, `FirefoxHome`,
`AIControls`, `GenerativeAI`, `TranslateEnabled`, `VisualSearchEnabled`,
`DisablePocket`, `NetworkPrediction`, `DNSOverHTTPS`, `Preferences` (locked
values), `PictureInPicture`, `NoDefaultBookmarks`, `DontCheckDefaultBrowser`,
`DisableProfileImport`, `DisableFeedbackCommands`, `OverrideFirstRunPage`,
`OverridePostUpdatePage`, `EnableTrackingProtection`, `HttpsOnlyMode`,
`EncryptedMediaExtensions`, `OfferToSaveLogins`, `OfferToSaveLoginsDefault`,
`DisableFormHistory`, `PromptForDownloadLocation`, `HardwareAcceleration`,
`ExtensionSettings` (pins uBlock Origin as force-installed and non-removable).

Policies are used rather than prefs wherever the difference matters: a forced
policy cannot be silently flipped by a Nimbus rollout delivered from Mozilla's
servers, which is exactly the failure mode LibreWolf's "annoyances" list warns
about.

## `distribution.ini`

Sets the product name shown in the UI and registers the bundled extensions for
first-run installation.

## The UFLinux patch series

`aports/uflinux-webbrowser/patches/01xx-uflinux-*.patch`. Each patch is applied
unconditionally (`absonly`), so a Firefox bump that breaks one fails the build
rather than quietly reintroducing an annoyance.

| patch | what it removes |
|---|---|
| `0100-uflinux-branding` | `MOZ_APP_DISPLAYNAME` becomes "Web Browser"; `brand.ftl`/`brand.properties` lose the vendor name. Branding is compile-time, so no pref can do this. |
| `0110-uflinux-no-annoyances` | the About:Welcome setup button and the ASRouter newtab hook — unconditional entries in a BrowserGlue idle-task list, so there is no runtime off-switch at that level. |
| `0120-uflinux-system-dns` | `network.trr.default_provider_uri` is a static pref that lets TRRService auto-configure Cloudflare DoH; the patch deletes it, so nothing can reach a resolver the system does not know about. |
| `0130-uflinux-pip-off` | the PiP UI: video toggle, urlbar button, keyboard shortcut. The PiP system add-on is built unconditionally and its entry points are build-graph and markup, not prefs. |
| `0140-uflinux-vaapi-codecs` | adds the string pref `media.ffmpeg.codec-filter.allow-list`, the allow-list the package ships as its default (see `extensions/codec-filter/codecs.json` for the same list in JSON form). It is `mirror: never` because `String` static prefs have no C++ mirror type; it stays readable and overridable through the pref service. |

The remaining eleven patches (`abseil-cpp.patch`, `fix-rust-target.patch`,
`lfs64.patch`, `musl-no-linux-prctl.patch`, `rust-lto-thin.patch`,
`sandbox-sched_setscheduler.patch`, `sqlite-ppc.patch`, `wasip1.patch`, …) are
musl/ppc64le/toolchain correctness fixes carried over from Alpine's own Firefox
packaging, not UFLinux policy. They are forked from Alpine's `community/firefox`
aport and re-rolled against the pinned Firefox version, so a version bump is
expected to need a pass over them.
