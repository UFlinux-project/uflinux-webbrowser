/*
 * UFLinux codec filter - synchronous bootstrap.
 *
 * Runs in the page's MAIN world at document_start, before any site script, and
 * is the only piece that decides *whether filtering is active at all*. It reads
 * the value the background script mirrored into this origin's localStorage (see
 * background.js `writeToTab`) and publishes it as
 *
 *   window.__uflinuxCodecAllowList   null            -> do not filter anything
 *                                      array of str  -> codec families to expose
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

  function publish() {
    window.__uflinuxCodecAllowList = normaliseAllowList(readStoredConfig());
  }

  publish();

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
