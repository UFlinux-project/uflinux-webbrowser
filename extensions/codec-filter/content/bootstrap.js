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
 * Fail-open everywhere: a missing, unparseable or unreadable value means "no
 * filtering", which is the pre-extension behaviour.
 */
(function () {
  "use strict";

  var STORAGE_KEY = "uflinux.codecfilter.allow";
  var BOOTSTRAP_FLAG = "__uflinuxCodecFilterBootstrapped";

  // Idempotent: content scripts can be re-injected (reload, iframe reuse).
  if (window[BOOTSTRAP_FLAG]) {
    return;
  }
  window[BOOTSTRAP_FLAG] = true;

  function readStoredConfig() {
    var raw;
    try {
      raw = window.localStorage.getItem(STORAGE_KEY);
    } catch (err) {
      // Throws on opaque origins (sandboxed iframe), in private mode with
      // "never remember history", and for some file:// documents.
      return null;
    }
    if (!raw) {
      return null;
    }
    try {
      var cfg = JSON.parse(raw);
      if (cfg && typeof cfg === "object") {
        return cfg;
      }
    } catch (err) {
      // Ignore malformed values and fall open.
    }
    return null;
  }

  function normaliseAllowList(cfg) {
    if (!cfg || cfg.allowAll === true) {
      // Escape hatch from the options page, or "no decision yet".
      return null;
    }
    if (!Array.isArray(cfg.allow)) {
      return null;
    }
    var out = [];
    for (var i = 0; i < cfg.allow.length; i++) {
      if (typeof cfg.allow[i] === "string" && cfg.allow[i].length > 0) {
        out.push(cfg.allow[i]);
      }
    }
    return out;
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
  // window.__uflinuxCodecAllowList on every call, so republishing is enough.
  window.addEventListener("storage", function (event) {
    if (!event || event.key === null || event.key === STORAGE_KEY) {
      publish();
    }
  });
})();
