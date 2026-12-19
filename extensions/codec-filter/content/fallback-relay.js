// One isolated relay per frame. The background derives the site from port.sender.
(function () {
  "use strict";

  var FLAG = "__uflinuxCodecFilterRelay";
  if (window[FLAG]) {
    return;
  }
  window[FLAG] = true;

  /* constants.js is first in this world's script list. The channel the monitor posts on
   * and the key the configuration is stored under are the ones the page's own world uses,
   * so neither is spelled out a second time here: a relay listening on a channel nothing
   * posts to, or writing a key nothing reads, is a relay that looks installed. */
  var CONTRACT = globalThis.__uflinuxCodecFilterContract;
  if (!CONTRACT || typeof CONTRACT.storageKey !== "string" ||
      typeof CONTRACT.channel !== "string") {
    return;
  }

  var CHANNEL = CONTRACT.channel;
  const key = CONTRACT.storageKey;
  function connect() {
    const port = browser.runtime.connect({ name: "codec-config" });
    port.onMessage.addListener(config => {
      const serialized = JSON.stringify(config);
      try {
        if (window.localStorage.getItem(key) !== serialized) {
          window.localStorage.setItem(key, serialized);
        }
      } catch { /* Storage can be disabled. The live update still works. */ }
      // A storage event only reaches other documents. Send a string so that
      // the page can read it across Firefox's isolated-world boundary.
      window.dispatchEvent(new CustomEvent("uflinux-codecs", { detail: serialized }));
    });
    window.addEventListener("pagehide", () => port.disconnect(), { once: true });
  }
  connect();
  window.addEventListener("pageshow", event => { if (event.persisted) connect(); });

  window.addEventListener("message", function (event) {
    var data = event && event.data;
    if (event.source !== window || !data || typeof data !== "object" || data.channel !== CHANNEL) {
      return;
    }
    if (typeof browser === "undefined" || !browser.runtime ||
        typeof browser.runtime.sendMessage !== "function") {
      return;
    }
    var families = Array.isArray(data.families) ? data.families : [];
    var message = {
      type: data.type === "reload" ? "playback-reload" : "playback-fallback",
      families: families,
      reason: typeof data.reason === "string" ? data.reason : ""
    };
    try {
      var reply = browser.runtime.sendMessage(message);
      if (reply && typeof reply.catch === "function") {
        reply.catch(function () {
          // The background worker can be asleep or shutting down. Nothing to retry.
        });
      }
    } catch (err) {
      // Same outcome: this document keeps the list it already widened itself to.
    }
  }, false);

  /* Playback counters, read only when the user opens diagnostics.
   *
   * Inside the guard above, not after this function: the listener used to sit outside
   * the IIFE, where the guard could not reach it, so a script that ran a second time in
   * the same document (an add-on update re-injects, and a bfcache restore runs the
   * world again) answered once per registration - two answers to one diagnostics query,
   * from two closures over the same element.
   *
   * And the type is read optionally: anything in this frame can send a runtime message,
   * and a message with no fields in it is not a reason to throw inside a listener that
   * has no caller left to report to. */
  browser.runtime.onMessage.addListener(message => {
    if (message?.type !== "playback-quality") return undefined;
    const video = Array.from(document.querySelectorAll("video")).find(v => !v.paused && !v.ended);
    if (!video) return Promise.resolve(null);
    const quality = video.getVideoPlaybackQuality();
    return Promise.resolve({ width: video.videoWidth, height: video.videoHeight,
      total: quality.totalVideoFrames, dropped: quality.droppedVideoFrames });
  });
})();
