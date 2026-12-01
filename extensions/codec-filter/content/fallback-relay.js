/*
 * UFLinux codec filter - fallback uplink.
 *
 * ISOLATED world, document_start. The only script in the add-on that is not in the
 * page's own realm, and it exists for one reason: a MAIN-world content script has
 * no browser.* API, which is why the allow-list reaches a page through localStorage
 * in the first place. A *report* has to travel the other way, and the other way
 * needs an extension realm, so this file listens for the messages
 * content/playback.js posts and forwards them to background.js.
 *
 * It is deliberately dumb. No decisions, no state, no retries: a message it cannot
 * deliver is a fallback the background never heard about, which costs the page a
 * persisted relaxation and nothing else, because playback.js already widened its own
 * document before posting.
 *
 * The listener does not check event.source. Each frame gets its own relay and its
 * own window, so a message posted in an iframe is seen only by that frame's relay,
 * and the channel string plus the background's own validation of every family name
 * is what bounds what a page can achieve by forging one.
 */
(function () {
  "use strict";

  var FLAG = "__uflinuxCodecFilterRelay";
  if (window[FLAG]) {
    return;
  }
  window[FLAG] = true;

  var CHANNEL = "__uflinuxCodecFilter";

  window.addEventListener("message", function (event) {
    var data = event && event.data;
    if (!data || typeof data !== "object" || data.channel !== CHANNEL) {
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
