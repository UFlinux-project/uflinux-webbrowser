// Read the last configuration synchronously, then follow live frame updates.
(function () {
  "use strict";

  /* The shared contract: constants.js is first in this world's script list, so it is
   * already there. If it is not, there is no key to read and no list to fall back to, and
   * the right answer is to leave the document alone rather than filter it on a guess. */
  var CONTRACT = globalThis.__uflinuxCodecFilterContract;
  if (!CONTRACT || typeof CONTRACT.storageKey !== "string" ||
      !Array.isArray(CONTRACT.defaultAllowList)) {
    return;
  }

  var BOOTSTRAP_FLAG = "__uflinuxCodecFilterBootstrapped";

  /* The key the worker publishes under and the list a document is filtered with before
   * any answer arrives. Both come from the contract rather than from a copy kept here:
   * this script is the reader of a key two other scripts write, and the shipped default
   * has to be the list codecs.json decides, not a second opinion on it. */
  var STORAGE_KEY = CONTRACT.storageKey;
  var DEFAULT_ALLOW_LIST = CONTRACT.defaultAllowList;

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
      if (cfg && cfg.version !== 2) {
        // Old releases stored a multi-site exception map. Purge on first visit.
        window.localStorage.removeItem(STORAGE_KEY);
        return ABSENT;
      }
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
    return out.length || !cfg.allow.length ? out : DEFAULT_ALLOW_LIST.slice();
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

  function publish(cfg = readStoredConfig()) {
    const blocked = Array.isArray(cfg.blocked) ? cfg.blocked : [];
    window.__uflinuxCodecBlocked = blocked;
    window.__uflinuxCodecLimits = cfg.limits || {};
    const relaxed = modeOf(cfg) === "adaptive" ?
      relaxedOf(cfg).filter(f => !blocked.includes(f)) : [];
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
    const previous = window.__uflinuxCodecFilterMode;
    window.__uflinuxCodecFilterMode = modeOf(cfg);
    if (previous !== window.__uflinuxCodecFilterMode) {
      window.dispatchEvent(new Event("uflinux-mode"));
    }
  }

  publish();

  /* The playback monitor widens this document's own copy by writing the storage key
   * and calling this, rather than waiting for a round-trip through the background
   * worker - which is the difference between the player that just failed seeing the
   * wider list and only the next page load seeing it. */
  window.__uflinuxCodecFilterPublish = publish;

  window.addEventListener("uflinux-codecs", event => {
    try {
      const cfg = JSON.parse(event.detail);
      if (cfg?.version === 2) publish(cfg);
    } catch { /* Ignore unrelated page events. */ }
  });
  window.addEventListener("storage", event => {
    if (event.key === STORAGE_KEY && event.newValue) publish();
  });
})();
