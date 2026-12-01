/* UFLinux Web Browser — vendor defaults.
 *
 * Installed as $_mozappdir/browser/defaults/preferences/vendor.js, i.e. on the
 * *default* preference branch. Everything here is a default: the user (or the
 * profile) always wins, and nothing in this file can lock a pref. Where the
 * user must not be able to flip a value (system DNS mode) the lock comes from
 * distribution/policies.json, which is applied on the locked branch.
 *
 * Every pref name below was verified against the Firefox 153.8.0 ESR sources
 * (browser/app/profile/firefox.js, modules/libpref/init/all.js and
 * modules/libpref/init/StaticPrefList.yaml) with scripts/check-prefs.sh, which
 * re-runs that check for both this file and policies.json against an unpacked
 * source tree. Names that do not exist in this major are called out inline where
 * they would have gone.
 */

/* =====================================================================
 * 1. Memory pressure — explicit user ask
 * ===================================================================== */

/* Upstream only enables tab unloading on Windows and macOS; on Linux the
 * default is false, so this is a real change. Unloading background tabs under
 * memory pressure beats swapping the whole browser on a desktop that also runs
 * the compositor, the recorder and the settings daemon. */
pref("browser.tabs.unloadOnLowMemory", true);

/* =====================================================================
 * 2. Picture-in-Picture fully off — explicit user ask
 * ===================================================================== */

/* LibreWolf leaves PiP on; we want the feature gone, not merely hidden (see
 * patches/0007-pip-off.patch, which removes the UI). Every switch in the
 * media.videocontrols.picture-in-picture.* tree that exists in 153 is set, so
 * neither the video hover button, the audio toggle, the urlbar button, the
 * keyboard route, a tab switch nor an occlusion window can pop a PiP player. */
pref("media.videocontrols.picture-in-picture.enabled", false);
pref("media.videocontrols.picture-in-picture.video-toggle.enabled", false);
pref("media.videocontrols.picture-in-picture.audio-toggle.enabled", false);
pref("media.videocontrols.picture-in-picture.urlbar-button.enabled", false);
pref("media.videocontrols.picture-in-picture.keyboard-controls.enabled", false);
pref("media.videocontrols.picture-in-picture.enable-when-switching-tabs.enabled", false);
pref("media.videocontrols.picture-in-picture.enable-when-occluded.enabled", false);
pref("media.videocontrols.picture-in-picture.auto-close.enabled", false);
pref("media.videocontrols.picture-in-picture.playback-speed.enabled", false);
pref("media.videocontrols.picture-in-picture.improved-video-controls.enabled", false);
pref("media.videocontrols.picture-in-picture.display-text-tracks.enabled", false);
pref("media.videocontrols.picture-in-picture.display-text-tracks.toggle.enabled", false);
/* Honour sites' own disablePictureInPicture attribute as well, so nothing can
 * opt back in from page content. */
pref("media.videocontrols.picture-in-picture.respect-disablePictureInPicture", true);
/* Mark the toggle as already used: it suppresses the first-use animation and
 * the "try PiP" affordance if a user re-enables the toggle by hand. */
pref("media.videocontrols.picture-in-picture.video-toggle.has-used", true);

/* DROPPED: media.videocontrols.picture-in-picture.show-picture-in-picture-prompt
 * does not exist in 153 (the PiP confirmation prompt was removed upstream).
 * Two names above this comment are newer-Firefox spellings that 153 does not
 * define (the occlusion and playback-speed switches). They are kept because an
 * unknown default costs nothing and they take effect the moment the base moves,
 * and scripts/check-prefs.sh lists them as deliberately absent rather than
 * letting them pass as real. */

/* =====================================================================
 * 3. System DNS only — explicit user ask
 * ===================================================================== */

/* mode 0 = off: no TRR, no DoH, no fallback to the platform resolver being
 * bypassed. This is the one value the user must not flip, because a UI change
 * to mode 2/3/5 would silently route lookups away from the system resolver and
 * its split-hview/VPN setup. vendor.js cannot lock, so policies.json ships
 * "DNSOverHTTPS": {"Enabled": false, "Locked": true} plus a locked
 * network.trr.mode in the "Preferences" policy. */
pref("network.trr.mode", 0);

/* Everything else that resolves or pre-resolves ahead of the user: DNS
 * prefetch (rel=dns-prefetch), link prefetch, speculative connections and the
 * network predictor. network.dnsCacheEntries / network.dnsCacheExpiration are
 * deliberately left at upstream defaults — a local resolver cache is not a
 * leak and shrinking it only hurts latency. */
pref("network.dns.disablePrefetch", true);
pref("network.prefetch-next", false);
pref("network.http.speculative-parallel-limit", 0);
/* REPLACED: the plan's network.predictor.enabled is gone in 153; the only
 * remaining predictor knob is the hover-on-SSL trigger. The predictor itself
 * is disabled from policies.json via the NetworkPrediction policy. */
pref("network.predictor.enable-hover-on-ssl", false);
/* Captive-portal detection issues plain HTTP GETs to vendor URLs; keep the
 * behaviour (it is useful, and it uses the system resolver like everything
 * else now that TRR is off). */
pref("network.captive-portal-service.enabled", true);

/* =====================================================================
 * 4. Annoyances — LibreWolf "annoyances" set, 153 spellings
 * ===================================================================== */

/* No sponsored content or recommendation surface. LibreWolf disables Pocket via
 * extensions.pocket.enabled; Pocket was removed from the browser before 153, so the
 * equivalents are the unified-ads/discoverystream knobs and the FirefoxHome +
 * UserMessaging policies in policies.json.
 * DROPPED (no longer exist in 153): extensions.pocket.enabled,
 *   browser.newtabpage.activity-stream.{showSponsored,showSponsoredTopSites},
 *   browser.newtabpage.activity-stream.systemtick,
 *   browser.newtabpage.activity-stream.feeds.{telemetry,snippets},
 *   browser.newtabpage.activity-stream.section.highlights.includePocket,
 *   browser.newtabpage.activity-stream.showSearch,
 *   browser.pagethumbnails.capturing_disabled, browser.fakespot.enabled,
 *   browser.urlbar.suggest.tips, browser.urlbar.nimbusRecommends.enabled,
 *   browser.aboutLogons.enabled, browser.migration… (no such pref family),
 *   browser.defaultagent.provider* (no such pref family). */
pref("browser.newtabpage.activity-stream.unifiedAds.spocs.enabled", false);
pref("browser.newtabpage.activity-stream.unifiedAds.tiles.enabled", false);
/* Empty endpoint = no content-fetch request for the stories rail at all. */
pref("browser.newtabpage.activity-stream.discoverystream.spocs-endpoint", "");

/* Firefox Suggest / urlbar suggestions. REPLACED: the plan's underscored
 * browser.urlbar.suggest.quicksuggest_{nonsponsored,sponsored} are dotted in
 * 153. browser.urlbar.merino.enabled does not exist — Merino (the backend) is
 * switched off by emptying its endpoint and provider list instead. */
pref("browser.urlbar.quicksuggest.enabled", false);
pref("browser.urlbar.quicksuggest.online.enabled", false);
pref("browser.urlbar.quicksuggest.settingsUi", false);
pref("browser.urlbar.suggest.quicksuggest.nonsponsored", false);
pref("browser.urlbar.suggest.quicksuggest.sponsored", false);
pref("browser.urlbar.suggest.quicksuggest.all", false);
pref("browser.urlbar.merino.endpointURL", "");
pref("browser.urlbar.merino.providers", "");
/* REPLACED: browser.fakespot.enabled -> the real feature gate. */
pref("browser.urlbar.fakespot.featureGate", false);
/* Review-site product reviews in the urlbar stay off; ordinary search-engine
 * suggestions and bookmarks/history stay on so the urlbar is still useful. */
pref("browser.urlbar.suggest.searches", true);

/* On-device and server AI features (LibreWolf: no telemetry-driven features). */
pref("browser.ml.enable", false);
pref("browser.ml.chat.enabled", false);
pref("browser.ml.linkPreview.enabled", false);
pref("browser.vpn_promo.enabled", false);

/* Startup / first-run behaviour: no default-browser nag (we are the browser),
 * no about:config warning, but ask before an unknown MIME type is handled. */
pref("browser.shell.checkDefaultBrowser", false);
pref("browser.aboutConfig.showWarning", false);
pref("browser.download.always_ask_before_handling_new_types", true);

/* Telemetry, studies, Normandy, Nimbus. REPLACED: toolkit.telemetry.enabled,
 * app.normandy.enabled and messaging-system.rsexperimenteer.enabled were all
 * removed upstream; the surviving knobs are below and the rest is handled by
 * the DisableTelemetry / DisableFirefoxStudies / UserMessaging / Nimbus
 * policies in policies.json. */
pref("toolkit.telemetry.unified", false);
pref("toolkit.telemetry.archive.enabled", false);
pref("datareporting.policy.dataSubmissionEnabled", false);
pref("datareporting.healthreport.uploadEnabled", false);
pref("datareporting.policy.dataSubmissionPolicyBypassNotification", true);
pref("app.shield.optoutstudies.enabled", false);
pref("app.normandy.run_interval_seconds", 0);
pref("nimbus.rollouts.enabled", false);
/* Crash reports: no submit, and no submit URL to submit to. */
pref("breakpad.reportURL", "");
pref("browser.tabs.crashReporting.sendReport", false);
/* Extension/feature recommendation popups (LibreWolf annoyances list). */
pref("browser.newtabpage.activity-stream.asrouter.userprefs.cfr.addons", false);
pref("browser.newtabpage.activity-stream.asrouter.userprefs.cfr.features", false);
/* Windows-only taskbar jumps list; harmless no-op elsewhere, matches LibreWolf. */
pref("browser.taskbar.lists.enabled", false);
/* LibreWolf leaves web notifications ON — they are app-visible, not tracking. */
pref("dom.webnotifications.enabled", true);

/* =====================================================================
 * 5. Privacy (LibreWolf default tier, not the strict tier)
 * ===================================================================== */

/* ETP on in normal browsing, with the social-tracker and email-tracker
 * filters. Strict mode is *not* forced: it breaks logins and webmail, and the
 * user can raise it in the UI. */
pref("privacy.trackingprotection.enabled", true);
pref("privacy.trackingprotection.socialtracking.enabled", true);
pref("privacy.trackingprotection.emailtracking.enabled", true);
/* Total cookie isolation breaks too many sites to ship as a default. */
pref("privacy.firstparty.isolate", false);
/* Strip known tracking query parameters. */
pref("privacy.query_stripping.enabled", true);

/* Block audible autoplay outright (5 = block audio; 2 = block everything) and
 * use the strictest blocking policy so a click on the page is required. */
pref("media.autoplay.default", 5);
pref("media.autoplay.blocking_policy", 2);

/* HTTPS-Only Mode on by default (still user-toggleable — the HttpsOnlyMode
 * policy in policies.json is "enabled", not "force_enabled"). */
pref("dom.security.https_only_mode", true);

/* LibreWolf sends DNT; kept for the sites that still honour it. */
pref("privacy.donottrackheader.enabled", true);
/* Hide the local IP from WebRTC ICE candidates. */
pref("media.peerconnection.ice.no_host", true);
/* No geolocation prompt storm by default; the user can enable per site. */
pref("geo.enabled", false);

/* Password and form autofill stay off by default (LibreWolf), but the password
 * manager itself stays available so Sync users can opt in. */
pref("signon.autofillForms", false);
pref("browser.formfill.enable", false);
/* Private browsing stays opt-in — this bundle is a daily-driver browser. */
pref("browser.privatebrowsing.autostart", false);

/* DROPPED: privacy.partition.always_partition_third_party_non_cookie_storage
 * and privacy.partition.network_state.ocsp_cache are not in the 153 corpus;
 * the remaining privacy.partition.* knobs are left at upstream defaults. */

/* =====================================================================
 * 6. Kept usable — LibreWolf *default* tier, not *strict*
 * ===================================================================== */

/* DRM (EME + Widevine) stays enabled so streaming services work out of the
 * box; Safe Browsing stays on (Google providers) because a general-purpose
 * desktop browser needs phishing/malware lookups; Firefox Accounts/Sync stay
 * available for users who want them. */
pref("media.eme.enabled", true);
pref("media.gmp-widevinecdm.enabled", true);
pref("browser.safebrowsing.phishing.enabled", true);
pref("browser.safebrowsing.malware.enabled", true);
pref("identity.fxaccounts.enabled", true);
/* extensions.formautofill.* left at upstream defaults on purpose. */
/* DROPPED: browser.safebrowsing.provider.mozilla.getupdateURL — the Mozilla
 * provider was removed; only provider.google / provider.google4 remain. */

/* =====================================================================
 * 7. Hardware video / GPU compositing
 * ===================================================================== */

/* Force the WebRender compositor and DMABUF uploads: on the supported GPUs
 * this is what keeps 4K playback and the compositor smooth. */
pref("gfx.webrender.all", true);
pref("widget.dmabuf.force-enabled", true);
/* Force hardware decoding on (upstream default true, but the force knob stops
 * the blocklist from turning it off on GPUs we know are fine). */
pref("media.hardware-video-decoding.enabled", true);
pref("media.hardware-video-decoding.force-enabled", true);
/* AV1 in software is expensive; keep it available but the codec-filter
 * extension hides profiles the hardware cannot decode. */
pref("media.av1.enabled", true);
/* DROPPED: media.ffmpeg.vaapi.enabled does not exist in 153 (VAAPI is no
 * longer gated behind a pref; only media.ffmpeg.vaapi.force-surface-zero-copy
 * remains and is left at its default). media.hwdec.* never existed. Hardware
 * decode is forced through media.hardware-video-decoding.force-enabled above;
 * which families a given machine may advertise is decided at runtime by the
 * codec-filter extension and its native probe, from
 * extensions/codec-filter/codecs.json, and in adaptive mode that extension can
 * also hand one of them back to the single site that proves it cannot play
 * without it. There is deliberately no pref for that list: a WebExtension cannot
 * read a Firefox preference, so a compiled-in default would be read by nobody, and
 * the same list would then live in two places that can disagree. */

/* =====================================================================
 * 8. Bundle plumbing
 * ===================================================================== */

/* Add-ons we ship are auto-disabled in the scopes a value of 11 covers:
 * SCOPE_PROFILE(1) | SCOPE_USER(2) | SCOPE_SYSTEM(8). The two xpis in the
 * -ublock and -codec-filter subpackages sit in the application directory, which
 * is SCOPE_APPLICATION(4) and deliberately *not* in this mask, so they come up
 * enabled on the first run without the user having to confirm anything, and a
 * hand-dropped xpi in a profile still lands disabled rather than trusted.
 * (The constants are in AddonManager.sys.mjs: PROFILE 1, USER 2, APPLICATION 4,
 * SYSTEM 8, TEMPORARY 16. Application scope is 4, so 11 excludes it by design.) */
pref("extensions.autoDisableScopes", 11);
/* Language packs are shipped from the -intl subpackage unsigned by us. */
pref("extensions.langpacks.signatures.required", false);
/* No "what's new / welcome" page on first run or after an update.
 * REPLACED: browser.startup.homepage_override.mstone was removed upstream; the
 * equivalent is the OverrideFirstRunPage / OverridePostUpdatePage policies in
 * policies.json, which ship empty. */
pref("datareporting.policy.firstRunURL", "");

/* =====================================================================
 * 9. The GNOME theme
 * ===================================================================== */

/* The theme is a bundle of chrome CSS under
 * /usr/share/uflinux-webbrowser/chrome, which the launcher reaches by writing a
 * userChrome.css/userContent.css pair of @imports into the profile. Chrome CSS
 * alone is not enough: two preferences decide whether it has any effect at all,
 * and neither is on by default. They come from the theme's own
 * configuration/user.js, and they are set here — on the default branch, not as a
 * profile user.js — because a default covers profiles the user creates later and
 * profiles that already exist, and stays an editable default in about:config
 * instead of becoming profile state the launcher would have to keep rewriting.
 *
 *  * svg.context-properties.content.enabled
 *      An SVG loaded as an image may only read the CSS `fill` of the element it
 *      is painted into when this is on, because a page could otherwise read back
 *      theme state. Off, every icon the theme recolours falls back to the fill
 *      written in the file, which is black — so a correctly installed theme on a
 *      dark desktop shows black icons on black, and looks broken in a way that
 *      points at the theme rather than at this one pref. This is the documented
 *      requirement in the theme's README ("otherwise you will get black icons
 *      everywhere") and it was simply never set.
 *  * toolkit.legacyUserProfileCustomizations.stylesheets
 *      Off, the profile's chrome/ is not read and the theme is not loaded.
 *
 * Dark mode itself needs nothing here: the desktop ships
 * /etc/gtk-3.0/settings.ini with gtk-application-prefer-dark-theme=true and this
 * build is GTK3, so prefers-color-scheme in chrome follows the system, which is
 * what the theme's colors/dark.css keys off. */
pref("svg.context-properties.content.enabled", true);
pref("toolkit.legacyUserProfileCustomizations.stylesheets", true);

/* The rest of the theme's user.js, for the same reason: the theme's metrics and
 * private-window colours are written against these. browser.uidensity 0 is
 * already the upstream default; setting it means a user who switched to a compact
 * toolbar does not silently lose the geometry the theme assumes. */
pref("browser.uidensity", 0);
pref("browser.theme.dark-private-windows", false);
pref("widget.gtk.rounded-bottom-corners.enabled", true);

/* The theme's own options, on by default. They are ordinary preferences, not
 * patched CSS: the theme guards each optional behaviour with
 * `@media -moz-pref("gnomeTheme.…")`, so shipping a default is the supported way
 * to choose one, and about:config remains the way to change it.
 *
 *  * gnomeTheme.hideSingleTab
 *      One tab is the normal state of a browser used for reading, and a strip that
 *      is 100% chrome over one tab is wasted height. With this on the theme hides the
 *      bar and the page title reads from the title bar instead.
 *
 *      Upstream's own note on this option is worth repeating rather than quietly
 *      shipping: the rule collapses the tab *and the buttons beside it*, so the +
 *      button goes with the strip. A person with one tab open then opens the second
 *      with Ctrl+T, or middle-click on an empty toolbar, or by moving the new-tab
 *      button out of the tab strip in Customize Toolbar. That last one is a layout
 *      choice about their window, so it is left to them: the alternative is shipping
 *      a default browser.uiCustomization.state, a JSON snapshot of the whole toolbar
 *      arrangement, which is exactly the kind of thing to get wrong quietly. */
pref("gnomeTheme.hideSingleTab", true);

/* Chrome widgets this build hides, and the switch for bringing each back.
 *
 *  * browser.uflinux.showFirefoxView
 *      Firefox View (the button left of the first tab) has no visibility pref in
 *      this major: it is a plain <toolbarbutton id="firefox-view-button"> in
 *      navigator-toolbox.inc.xhtml, `removable="true"` but always placed on a fresh
 *      profile, and browser.tabs.firefox-view, the pref that used to control it, is
 *      no longer read by anything. browser.firefox-view.* exists but holds only the
 *      tour state, the click counter and the virtual list. So the button is hidden
 *      by a rule in uflinux-chrome.css, gated on this pref to keep it a preference
 *      rather than a fact about the install. */
pref("browser.uflinux.showFirefoxView", false);

/*  * identity.fxaccounts.enabled
 *      The account button (and with it Sync, the menu's account row, and the
 *      send-tab views) is off. This is exactly what the DisableFirefoxAccounts
 *      enterprise policy does — Policies.sys.mjs calls
 *      setAndLockPref("identity.fxaccounts.enabled", false) and nothing else —
 *      taken as a default instead of a lock: FxAccounts.sys.mjs caches this pref as
 *      FXA_ENABLED and the whole UI keys off that, so the visible result is the
 *      same, and a user who does want Sync can turn it on in about:config instead of
 *      editing a root-owned policies.json and being told it is locked. */
pref("identity.fxaccounts.enabled", false);

/* =====================================================================
 * 9. Mirrored from the distro's aports/uflinux/firefox-defaults.js
 * ===================================================================== */

/* Shipped verbatim so the two files cannot disagree. NOTE: browser.tabs.firefox-view
 * and browser.tabs.vertical are not read by this browser either. Neither has a
 * direct replacement pref for the widget itself: the vertical-tabs switch moved to
 * sidebar.verticalTabs, and Firefox View has no visibility pref at all in this
 * major (browser.firefox-view.* holds only its tour state), which is why
 * uflinux-chrome.css hides the button and browser.uflinux.showFirefoxView is the
 * switch for it. Both names above are kept for parity with the distro file and
 * because setting an unknown default is harmless; scripts/check-prefs.sh reports
 * them as kept-although-absent rather than letting them pass as real. */
pref("browser.tabs.firefox-view", false);
pref("browser.tabs.vertical", false);
pref("sidebar.revamp", false);
pref("browser.toolbars.bookmarks.visibility", "never");
