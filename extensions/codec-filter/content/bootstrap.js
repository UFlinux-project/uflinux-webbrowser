/*
 * UFLinux codec filter - synchronous bootstrap.
 *
 * Runs in the page's MAIN world at document_start, before any site script, and
 * is the only piece that decides *whether filtering is active at all*. It reads
 * the value the background script mirrored into this origin's localStorage (see
 * background.js `writeToTab`) and publishes it as
 *
 *   window.__uflinuxCodecAllowList   null            -> do not filter anything
 *                                      array of str  -> codec families to expose,
 *                                                       including any this origin
 *                                                       earned back by failing
 *   window.__uflinuxCodecFilterRelaxed  the families of that list that came from a
 *                                       software fallback rather than the probe, so
 *                                       the playback monitor does not offer them a
 *                                       second time
 *   window.__uflinuxCodecFilterMode     "strict" | "adaptive" | "unrestricted"
 *
 * It is also the single merge point for a relaxation: the monitor writes the
 * storage key and calls the publish hook below, so a `storage` event and a
 * hand-written widening go through exactly the same arithmetic.
 *
 * localStorage (rather than browser.storage) is used because it is the only
 * storage a document_start MAIN-world script can read synchronously; the
 * patched APIs below have to answer synchronously, so an async round-trip to
 * extension storage is not an option.
 *
 * Three states, and they are not the same:
 *
 *   1. A value is there            -> use it. It is the probe's answer, or the
 *                                     options page's escape hatch (allowAll), and
 *                                     it is the only state that can be wrong about
 *                                     this machine in either direction.
 *   2. Nothing is there yet        -> use DEFAULT_ALLOW_LIST, the bundled
 *                                     catalogue's defaults. This is the state of
 *                                     the *first* document after startup: the
 *                                     background script has to load codecs.json,
 *                                     ask the native host and only then write this
 *                                     key, and a page that finishes loading inside
 *                                     that window (YouTube does, on a cold start)
 *                                     would otherwise be told "do not filter
 *                                     anything" for its whole life - an SPA never
 *                                     re-runs document_start, so the one document
 *                                     that missed the window keeps the wrong answer
 *                                     however correct the eventual value becomes.
 *                                     Filtering with the catalogue defaults is the
 *                                     conservative choice: it is what the extension
 *                                     itself falls back to when the host is missing.
 *   3. localStorage cannot be read -> do not filter. An opaque origin (sandboxed
 *                                     iframe) cannot tell us whether the user chose
 *                                     the escape hatch, and guessing "no AV1" on a
 *                                     machine that has AV1 hardware is a regression
 *                                     we would rather not invent.
 *
 * `make check-xpi` verifies DEFAULT_ALLOW_LIST below still equals the
 * default_allowed / allow_without_hardware set of codecs.json, so the two cannot
 * drift apart.
 */
(function () {
  "use strict";

  var STORAGE_KEY = "uflinux.codecfilter.allow";
  var BOOTSTRAP_FLAG = "__uflinuxCodecFilterBootstrapped";

  /* Mirrors codecs.json: every family whose default_allowed or
   * allow_without_hardware is true. No AV1, no HEVC, no VP9.1: those need
   * hardware, and a document that has not seen the probe result has no evidence
   * of any. */
  var DEFAULT_ALLOW_LIST = ["h264", "vp8", "vp9.0", "vp9.2", "theora"];

  // Idempotent: content scripts can be re-injected (reload, iframe reuse).
  if (window[BOOTSTRAP_FLAG]) {
    return;
  }
  window[BOOTSTRAP_FLAG] = true;

  /* Returns the stored config object, or UNREADABLE, or ABSENT. Keeping the two
   * apart is the whole point: they get different answers. */
  var UNREADABLE = { unreadable: true };
  var ABSENT = { absent: true };

  function readStoredConfig() {
    var raw;
    try {
      raw = window.localStorage.getItem(STORAGE_KEY);
    } catch (err) {
      // Throws on opaque origins (sandboxed iframe), in private mode with
      // "never remember history", and for some file:// documents.
      return UNREADABLE;
    }
    if (!raw) {
      return ABSENT;
    }
    try {
      var cfg = JSON.parse(raw);
      if (cfg && typeof cfg === "object") {
        return cfg;
      }
    } catch (err) {
      // Ignore malformed values.
    }
    return ABSENT;
  }

  function normaliseAllowList(cfg) {
    if (cfg === UNREADABLE) {
      return null; // Fail open: we cannot know the user's escape hatch.
    }
    if (cfg === ABSENT) {
      return DEFAULT_ALLOW_LIST.slice(); // State 2 above.
    }
    if (cfg.allowAll === true) {
      return null; // Escape hatch from the options page.
    }
    if (!Array.isArray(cfg.allow)) {
      return DEFAULT_ALLOW_LIST.slice();
    }
    var out = [];
    for (var i = 0; i < cfg.allow.length; i++) {
      if (typeof cfg.allow[i] === "string" && cfg.allow[i].length > 0) {
        out.push(cfg.allow[i]);
      }
    }
    /* An empty list is a real answer - "nothing may be advertised" - and would
     * otherwise read as a malformed value; only a list that ends up empty after
     * dropping non-strings falls back to the defaults. */
    return out.length > 0 ? out : DEFAULT_ALLOW_LIST.slice();
  }

  /* This document's own origin, which is the key a software fallback is stored
   * under. "null" (an opaque origin) is treated as no origin: a relaxation learned
   * in one sandboxed iframe must not silently apply to every other one. */
  function originOf() {
    try {
      var origin = window.location.origin;
      return typeof origin === "string" && origin.length > 0 && origin !== "null" ? origin : "";
    } catch (err) {
      return "";
    }
  }

  function nowSeconds() {
    return Math.floor(Date.now() / 1000);
  }

  /*
   * Families the background script (or this document's own playback monitor, which
   * writes the same key) has relaxed back for *this* origin, after a player failed
   * with the filtered list. They are merged into the allow-list rather than
   * replacing it, and an expired entry is dropped here as well as in the background,
   * because this is the copy a page is actually filtered with.
   */
  function relaxedOf(cfg) {
    if (cfg === UNREADABLE || cfg === ABSENT || !cfg || typeof cfg !== "object") {
      return [];
    }
    if (cfg.allowAll === true) {
      return []; // Nothing is filtered, so nothing needed relaxing.
    }
    var origin = originOf();
    if (!origin || !cfg.relaxed || typeof cfg.relaxed !== "object") {
      return [];
    }
    var entry = cfg.relaxed[origin];
    if (!entry || typeof entry !== "object" || !Array.isArray(entry.families)) {
      return [];
    }
    if (!(Number(entry.until) > nowSeconds())) {
      return []; // Expired, or a value that never said when it ends.
    }
    var out = [];
    for (var i = 0; i < entry.families.length; i++) {
      var family = entry.families[i];
      if (typeof family === "string" && family.length > 0 && out.indexOf(family) === -1) {
        out.push(family);
      }
    }
    return out;
  }

  /* The filtering mode, as the options page set it. `allowAll` is the pre-1.1 name
   * for "unrestricted" and is still what an older stored value says, so the two are
   * read here rather than in two places. A document that has seen no value at all
   * uses the shipped default, which is adaptive: the mode that can recover a broken
   * player, and the one whose failure mode is only ever a busier CPU. */
  var MODES = ["strict", "adaptive", "unrestricted"];

  function modeOf(cfg) {
    if (cfg === UNREADABLE || cfg === ABSENT || !cfg || typeof cfg !== "object") {
      return "adaptive";
    }
    if (MODES.indexOf(cfg.mode) !== -1) {
      return cfg.mode;
    }
    return cfg.allowAll === true ? "unrestricted" : "adaptive";
  }

  function publish() {
    var cfg = readStoredConfig();
    var relaxed = relaxedOf(cfg);
    var list = normaliseAllowList(cfg);
    if (list !== null) {
      for (var i = 0; i < relaxed.length; i++) {
        if (list.indexOf(relaxed[i]) === -1) {
          list.push(relaxed[i]);
        }
      }
    }
    window.__uflinuxCodecAllowList = list;
    window.__uflinuxCodecFilterRelaxed = relaxed;
    window.__uflinuxCodecFilterMode = modeOf(cfg);
  }

  publish();

  /* The playback monitor widens this document's own copy by writing the storage key
   * and calling this, rather than waiting for a round-trip through the background
   * worker - which is the difference between the player that just failed seeing the
   * wider list and only the next page load seeing it. */
  window.__uflinuxCodecFilterPublish = publish;

  // The background script writes the localStorage key from the same tab's
  // isolated world or from a sibling tab. Same-origin documents are notified
  // with a `storage` event, though Firefox does not have to deliver it to the
  // document whose own isolated world performed the write, so this is a bonus
  // path: the background also rewrites the key on every navigation
  // (tabs.onUpdated / webRequest.onCompleted), which is what guarantees a
  // reload picks up a new allow-list. The patched functions consult
  // window.__uflinuxCodecAllowList on every call, so republishing is enough -
  // including for a first document that started from DEFAULT_ALLOW_LIST and is
  // corrected as soon as the probe answer arrives.
  window.addEventListener("storage", function (event) {
    if (!event || event.key === null || event.key === STORAGE_KEY) {
      publish();
    }
  });
})();
