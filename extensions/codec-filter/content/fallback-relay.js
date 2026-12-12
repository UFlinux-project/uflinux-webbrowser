// One isolated relay per frame. The background derives the site from port.sender.
(function () {
  "use strict";

  var FLAG = "__uflinuxCodecFilterRelay";
  if (window[FLAG]) {
    return;
  }
  window[FLAG] = true;

  var CHANNEL = "__uflinuxCodecFilter";

  const key = "uflinux.codecfilter.allow";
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
})();

// Read playback counters only when the user opens diagnostics.
browser.runtime.onMessage.addListener(message => {
  if (message.type !== "playback-quality") return undefined;
  const video = Array.from(document.querySelectorAll("video")).find(v => !v.paused && !v.ended);
  if (!video) return Promise.resolve(null);
  const quality = video.getVideoPlaybackQuality();
  return Promise.resolve({ width: video.videoWidth, height: video.videoHeight,
    total: quality.totalVideoFrames, dropped: quality.droppedVideoFrames });
});
