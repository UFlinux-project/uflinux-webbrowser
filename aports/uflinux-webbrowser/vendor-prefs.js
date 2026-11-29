/* UFLinux Web Browser — vendor defaults.
 *
 * Installed as $_mozappdir/browser/defaults/preferences/vendor.js, i.e. on the
 * *default* preference branch. Everything here is a default: the user (or the
 * profile) always wins, and nothing in this file can lock a pref. Where the
 * user must not be able to flip a value (system DNS mode) the lock comes from
 * distribution/policies.json, which is applied on the locked branch.
 *
 * Every pref name below was verified against the Firefox 161.0 sources
 * (browser/app/profile/firefox.js, modules/libpref/init/all.js and
 * modules/libpref/init/StaticPrefList.yaml). Plan-listed names that do not
 * exist in 161 are called out inline where they would have gone.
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
 * media.videocontrols.picture-in-picture.* tree that exists in 161 is set, so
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
 * no longer exists in 161 (the PiP confirmation prompt was removed upstream). */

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
/* REPLACED: the plan's network.predictor.enabled is gone in 161; the only
 * remaining predictor knob is the hover-on-SSL trigger. The predictor itself
 * is disabled from policies.json via the NetworkPrediction policy. */
pref("network.predictor.enable-hover-on-ssl", false);
/* Captive-portal detection issues plain HTTP GETs to vendor URLs; keep the
 * behaviour (it is useful, and it uses the system resolver like everything
 * else now that TRR is off). */
pref("network.captive-portal-service.enabled", true);

/* =====================================================================
 * 4. Annoyances — LibreWolf "annoyances" set, 161 spellings
 * ===================================================================== */

/* No sponsored content or recommendation surface. LibreWolf disables Pocket via
 * extensions.pocket.enabled; Pocket was removed from the browser in 161, so the
 * equivalents are the unified-ads/discoverystream knobs and the FirefoxHome +
 * UserMessaging policies in policies.json.
 * DROPPED (no longer exist in 161): extensions.pocket.enabled,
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
 * 161. browser.urlbar.merino.enabled does not exist — Merino (the backend) is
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
 * and privacy.partition.network_state.ocsp_cache are not in the 161 corpus;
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
/* DROPPED: media.ffmpeg.vaapi.enabled no longer exists in 161 (VAAPI is no
 * longer gated behind a pref; only media.ffmpeg.vaapi.force-surface-zero-copy
 * remains and is left at its default). media.hwdec.* never existed. Hardware
 * decode is forced through media.hardware-video-decoding.force-enabled above
 * and the shipped default allow-list is the static pref added by
 * patches/0140-uflinux-vaapi-codecs.patch. */

/* =====================================================================
 * 8. Bundle plumbing
 * ===================================================================== */

/* Scopes NOT auto-disabled: APP(4) | SYSTEM(8) minus... = 11 (USE_ADDONS_MGR(1)
 * | APP(4) | SYSTEM(8) is not the point — 11 keeps the app-scoped uBlock xpi
 * and the app-scoped codec-filter extension enabled without the user having to
 * confirm anything). */
pref("extensions.autoDisableScopes", 11);
/* The GNOME theme is a userChrome.css/userContent.css bundle seeded into the
 * profile by the launcher; without this, 161 ignores profile chrome styles. */
pref("toolkit.legacyUserProfileCustomizations.stylesheets", true);
/* Language packs are shipped from the -intl subpackage unsigned by us. */
pref("extensions.langpacks.signatures.required", false);
/* No "what's new / welcome" page on first run or after an update.
 * REPLACED: browser.startup.homepage_override.mstone was removed upstream; the
 * equivalent is the OverrideFirstRunPage / OverridePostUpdatePage policies in
 * policies.json, which ship empty. */
pref("datareporting.policy.firstRunURL", "");

/* =====================================================================
 * 9. Mirrored from the distro's aports/uflinux/firefox-defaults.js
 * ===================================================================== */

/* Shipped verbatim so the two files cannot disagree. NOTE: as of Firefox 161
 * browser.tabs.firefox-view and browser.tabs.vertical are no longer read by
 * the browser (the tab-view/vertical-tabs prefs moved to browser.firefox-view.*
 * and sidebar.verticalTabs); they are kept for parity with the distro file and
 * because setting an unknown default is harmless. */
pref("browser.tabs.firefox-view", false);
pref("browser.tabs.vertical", false);
pref("sidebar.revamp", false);
pref("browser.toolbars.bookmarks.visibility", "never");
