# Preferences, policies and patches

Three mechanisms decide what the browser does on first run. They are layered
deliberately: a **policy** is forced and cannot be changed in the UI, a **pref**
is a default the user may change, and a **patch** removes something that has
neither.

## `vendor-prefs.js`

Installed in the browser defaults directory. Profile preferences take precedence.
Grouped by what they are for:

Every name in the file is checked against the pinned source tree by
`scripts/check-prefs.sh <firefox-source-dir>`, which fails on a name this Firefox
does not define. That matters more than it sounds: an unknown default is not an
error at runtime, it is a silent nothing, and a "feature is off" default that
stopped existing reads as "feature is on" the moment the base moves.

**Behaviour the request asked for**
- `browser.tabs.unloadOnLowMemory = true` — discard background tabs under memory
  pressure instead of swapping the whole process.
- `network.trr.mode = 0` — plain system resolver. No built-in DoH provider, no
  mode 2/3 fallback (see `0120-uflinux-system-dns.patch`).
- `media.videocontrols.picture-in-picture.*` — 5 entries: the feature itself and the
  three doors into it (video hover toggle, audio toggle, urlbar button), plus the
  first-use marker. The rest of the tree describes the behaviour of a player this
  build cannot open: `0130-uflinux-pip-off.patch` takes the add-on out of the build
  and the `PictureInPicture` policy locks the master switch.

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
`network.prefetch-next`, `network.dns.disablePrefetch`,
`network.captive-portal-service.enabled`, `network.http.referer.*`,
`media.autoplay.*` (2), `media.gmp.*`, `media.eme.*`, `media.av1.enabled`,
`media.peerconnection.*`, `media.hardwaremediakeys.enabled` (2),
`media.hardware-video-decoding.enabled`, `dom.webnotifications.*`,
`identity.fxaccounts.*`, `browser.shell.*`, `browser.taskbar.*`,
`browser.toolbars.*`, `browser.download.*`, `browser.safebrowsing.*` (2).
`network.predictor.enabled` is gone from this Firefox; the equivalent is
`NetworkPrediction` in `policies.json`, which is forced rather than defaulted.

**The GNOME theme**
`svg.context-properties.content.enabled` and
`toolkit.legacyUserProfileCustomizations.stylesheets` decide whether the theme's
chrome CSS is read at all and whether its icons can be recoloured — without the
first, every icon the theme tints falls back to the black fill written in the SVG
file, on any desktop, in either mode. Plus the theme's own metrics:
`browser.uidensity`, `browser.theme.dark-private-windows`,
`widget.gtk.rounded-bottom-corners.enabled`. These are defaults, not profile state,
so a profile created later gets them and about:config can still change them; see
the comment block in `vendor-prefs.js`. `scripts/check-theme.sh` compares that list
against the theme's own `configuration/user.js` on every build, so an upstream
requirement we do not ship fails the build instead of shipping as a defect.

**Browser chrome**
- `gnomeTheme.hideSingleTab = true` — one of the theme's own options, which are
  ordinary preferences guarded by `@media -moz-pref(...)` in its CSS. With one tab
  open the strip collapses instead of sitting as 100% chrome over a single page, and
  the window's own title bar carries the page title. The native New Tab button sits
  beside Forward. Reload remains available through Ctrl+R, F5 and Customize Toolbar.
  The launcher preserves existing profile stylesheets unless passed `--reset-theme`.
- `sidebar.verticalTabs = false` keeps horizontal tabs by default. The sidebar
  provides the optional vertical layout. Private windows have a purple accent.
- `browser.uflinux.showSidebarButton = false` hides the sidebar toolbar button
  with horizontal tabs. Set it to `true` in `about:config` to show the button.
- `browser.uflinux.showFirefoxView = false` — hides the Firefox View button. This
  one is not a Firefox name and never was: 153 gates that button on nothing at all
  (it is a plain `removable="true"` toolbarbutton), and the pref that used to control
  it is no longer read by anything, so the hiding is done by a rule in
  `chrome/uflinux-chrome.css` and this pref is the switch for it.
- `identity.fxaccounts.enabled = false` — no account button, no Sync UI. This is
  what the `DisableFirefoxAccounts` policy does (`Policies.sys.mjs` calls
  `setAndLockPref` on this one pref and nothing else), taken as a default instead of
  a lock so that a user who wants Sync turns it on rather than editing a root-owned
  file and finding it greyed out.

The theme option and the two `browser.uflinux.*` preferences are read by chrome
CSS. `scripts/check-prefs.sh` lists them as *kept-although-absent* because they are
defined downstream.

## `policies.json`

Deployed to the system `distribution/` directory, so they win over anything the
user or a sync sets. `DisableTelemetry`, `DisableFirefoxStudies`,
`DisableRemoteImprovements`, `UserMessaging`, `FirefoxSuggest`, `FirefoxHome`,
`AIControls`, `VisualSearchEnabled`,
`DisablePocket`, `NetworkPrediction`, `Preferences` (locked
values), `PictureInPicture`, `NoDefaultBookmarks`, `DontCheckDefaultBrowser`,
`DisableProfileImport`, `DisableFeedbackCommands`, `OverrideFirstRunPage`,
`OverridePostUpdatePage`, `EnableTrackingProtection`, `HttpsOnlyMode`,
`EncryptedMediaExtensions`, `OfferToSaveLogins`,
`DisableFormHistory`, `PromptForDownloadLocation`, `HardwareAcceleration`.

There is no `ExtensionSettings` stanza, and that is a decision rather than an
omission: a policy install lands in the *profile* scope, which
`--with-unsigned-addon-scopes=app,system` does not exempt from signing, so the
unsigned xpis we ship would fail with `SIGNEDSTATE_REQUIRED` and — because the
profile location outranks the application one — shadow the working builtin copies.
Both add-ons ship once, in `browser/extensions/`. The reasoning is in
`extensions/codec-filter/README.md`.

There is no `DNSOverHTTPS` policy either, and that one is a conflict rather than a
scope problem: `Enabled: false` makes the engine write `network.trr.mode = 5` itself,
while the `Preferences` policy locks the same pref at `0`. Two policies, one pref, two
answers, and the winner decided by the order the engine walks the object's keys. The
`Preferences` form is the one that can state both the value and that the user may not
change it, so it is the one that stays; see the note at the top of `policies.json`.

Neither one arrives pinned to the toolbar. uBlock Origin's own manifest asks for
`"default_area": "navbar"`, and Firefox reads that as the widget's initial placement
(`ExtensionActions.sys.mjs`: the ExtensionSettings policy value, then the manifest's,
then `menupanel`), so `scripts/build-ublock.sh` rewrites that one value to
`menupanel` in the built xpi. The blocker is then behind the puzzle-piece button with
its badge intact, which is also the placement a user can choose per window; what the
rewrite changes is only the default, and it changes it in the direction of not taking
toolbar space from a chrome themed to look like GNOME. The script fails the build if
the manifest it patched does not look like the one it expected, so an upstream change
to that key is noticed rather than quietly unpinned.

Policies are used rather than prefs wherever the difference matters: a forced
policy cannot be silently flipped by a Nimbus rollout delivered from Mozilla's
servers, which is exactly the failure mode LibreWolf's "annoyances" list warns
about.

Startup uses Firefox Home (`about:home`), which shares the New Tab layout.
`FirefoxHome.Highlights` disables Recent Activity on both pages by default.
Users can still change their homepage or turn Recent Activity back on.

## `distribution.ini`

Sets the product name shown in the UI and turns the profile migrator off. It does
*not* install the bundled add-ons: the modern distribution parser has no
`[Addon:n]` sections, and the add-ons are application-scoped anyway. See the
comments in the file.

## The UFLinux patch series

`aports/uflinux-webbrowser/patches/01xx-uflinux-*.patch`. Each patch is applied
unconditionally (`absonly`), so a Firefox bump that breaks one fails the build
rather than quietly reintroducing an annoyance.

| patch | what it removes |
|---|---|
| `0100-uflinux-branding` | `MOZ_APP_DISPLAYNAME` becomes "Web Browser"; `brand.ftl`/`brand.properties` lose the vendor name. Branding is compile-time, so no pref can do this. |
| `0110-uflinux-no-annoyances` | the About:Welcome setup button and the ASRouter newtab hook — unconditional entries in a BrowserGlue idle-task list, so there is no runtime off-switch at that level. |
| `0120-uflinux-system-dns` | `network.trr.default_provider_uri` is a static pref that lets TRRService auto-configure Cloudflare DoH; the patch deletes it, so nothing can reach a resolver the system does not know about. |
| `0130-uflinux-pip-off` | the PiP system add-on's entry in `browser/extensions/moz.build`, so there is no component to load. Its entry points are build-graph and markup, not prefs: every `media.videocontrols.picture-in-picture.*` default in the world still leaves the add-on's own startup code to un-hide the urlbar button. |

`0140-uflinux-gkcodecs-system-av1` is the odd one out: it removes nothing and is a
build fix rather than a policy. `--with-system-av1` leaves `media/libaom` out of the
build, while `config/external/gkcodecs/gkcodecs.symbols` still names every `aom_*`
and `av1_*` symbol in its version script. GNU ld calls that a warning, which is why
Alpine's own build never sees it; ld.lld calls it an error, and this recipe links
with lld because thin LTO and llvm-bolt both want it. The patch guards the block with
`MOZ_SYSTEM_AV1`, exactly as the file already guards the libvpx block with
`MOZ_SYSTEM_LIBVPX`, and sets that define from the configure result the way the file
already does for libvpx. Nothing is lost at runtime: with a system aom those symbols
were never in the library to export.

There is no patch for the codec allow-list, and there was one. The number is now
reused, but `0140-uflinux-vaapi-codecs` once added a
`media.ffmpeg.codec-filter.allow-list` string pref holding the shipped
default, which reads correctly and does nothing: a WebExtension cannot read a
Firefox preference, and the probe that decides the real answer is a C program with
no pref service. The list now lives in exactly one place,
`extensions/codec-filter/codecs.json`; the add-on's own copy of it is the contract in
`extensions/codec-filter/constants.js`, which every realm loads before it needs it,
and `make check-xpi` fails when the two disagree.

Patch `0150-uflinux-new-tab` changes the default placement and migrates an
existing profile's nav bar once: the button is *inserted* before
`stop-reload-button` rather than written over it, so a migrated profile keeps the
widget it had and gains the one it did not, and the same list is what a new profile
starts from. Firefox retains its normal graphics driver checks and software fallback.
Use `scripts/check-decoder.sh` in a desktop session to log the decoder chosen for the
bundled H.264 sample.

The remaining eleven patches (`abseil-cpp.patch`, `fix-rust-target.patch`,
`lfs64.patch`, `musl-no-linux-prctl.patch`, `rust-lto-thin.patch`,
`sandbox-sched_setscheduler.patch`, `sqlite-ppc.patch`, `wasip1.patch`, …) are
musl/ppc64le/toolchain correctness fixes carried over from Alpine's own Firefox
packaging, not UFLinux policy. They are forked from Alpine's `community/firefox`
aport and re-rolled against the pinned Firefox version, so a version bump is
expected to need a pass over them.
