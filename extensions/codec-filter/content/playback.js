/*
 * UFLinux codec filter - playback monitor and software fallback.
 *
 * MAIN world, document_start, loaded after the patches in mediacapabilities.js.
 * Its one job is to notice that a page cannot play what it tried to play *because
 * of this extension* and to undo exactly as much of the filtering as that needs.
 *
 * Where the candidates come from. content/mediacapabilities.js sees the platform's
 * own answer before it overrides it, so it can say "Firefox said yes to av01 and we
 * said no". That record is the only source of fallback families: the monitor never
 * re-advertises a family the browser itself did not approve, which is what makes
 * widening safe. It costs nothing to keep, because the answer was already in hand.
 *
 * Three triggers, in the order they can fire:
 *
 *   1. "container" - the page asked about video codecs and every family it asked
 *      about was hidden by us while the platform had approved it. No media element
 *      is involved: this is a site that has already concluded this browser cannot
 *      play its video and is about to say so in its own UI. Checked a few seconds
 *      after load so the page has finished asking; a site that was told yes to
 *      anything at all is not a candidate, because it has something to serve.
 *   2. "error" - MEDIA_ERR_DECODE (3) or MEDIA_ERR_SRC_NOT_SUPPORTED (4).
 *   3. "starved" - playing, ready, buffered ahead, rendered, and no new presented
 *      frame for two one-second windows. This is the black-rectangle case.
 *
 * What is deliberately *not* treated as a codec failure: a hidden document (frames
 * legitimately stop there), a network error (code 2), anything with an EME key
 * session (DRM fails for its own reasons), an element that is not rendered, a plain
 * rebuffer (nothing buffered ahead of the playhead), and an element with no video
 * size. None of those are this extension's doing, and reacting to them would turn a
 * compatibility shim into a source of surprise reloads.
 *
 * Acting once, and only once. Widening is one-shot per element and one-shot per
 * document, a reload is asked for at most once per element, and the background
 * keeps the per-tab guard, so a page that fails twice cannot reload itself in a
 * loop. Media listeners and timers are active only in adaptive mode.
 */
(function () {
  "use strict";

  var FLAG = "__uflinuxCodecFilterPlayback";
  if (window[FLAG]) {
    return; // Idempotent: content scripts can be injected more than once.
  }
  window[FLAG] = true;

  /* The contract this script shares with the bootstrap that reads the key, the
   * relay that forwards what is written here, and the background that owns the
   * same state: one file, constants.js, listed first in this world's script list.
   * Nothing below repeats a value, because the failure mode of a second copy is a
   * fallback that writes a key nobody reads - invisible at runtime in exactly the
   * way the worst bugs are, and `make check-xpi` is what proves the file is
   * loaded, not this comment. */
  var CONTRACT = globalThis.__uflinuxCodecFilterContract;
  if (!CONTRACT || typeof CONTRACT.storageKey !== "string" ||
      typeof CONTRACT.channel !== "string" ||
      typeof CONTRACT.relaxTtlSeconds !== "number") {
    return; // No contract loaded: widen nothing rather than guess which key to widen.
  }
  var STORAGE_KEY = CONTRACT.storageKey;
  var CHANNEL = CONTRACT.channel;
  var STATE_KEY = "__uflinuxCodecFilterVideo";

  var TICK_MS = 1000;
  /* How long to wait before deciding a page has no codec to serve: the codec
   * battery a player runs at startup takes a moment, and deciding too early means
   * widening for a site that was about to be told yes to something. */
  var CONTAINER_CHECK_TICKS = 3;
  var STARVE_WINDOWS = 2;
  var STARVE_WINDOWS_LIVE = 3; // a live edge stalls for honest reasons more often
  var GRACE_TICKS = 4;         // after widening, give the player time to notice
  /* Same two weeks the background expires its own copy with, from the contract: a
   * document that kept a relaxation a day longer than the worker would serve a
   * codec the next navigation takes away again. */
  var RELAX_TTL_S = CONTRACT.relaxTtlSeconds;
  var BUFFER_AHEAD_S = 0.5;
  var MAX_ATTEMPTS = 3;

  var mode;

  var util = window.__uflinuxCodecFilterUtil;
  if (!util || typeof util.hiddenFamilies !== "function") {
    return; // No patch layer to ask what we hid, so nothing to fall back to.
  }

  var tracked = [];
  var ticks = 0;
  var timer = null;
  var containerChecked = false;
  var containerState = { attempts: 0, done: false };
  var lastOutcome = { trigger: "", families: [] };

  function nowSeconds() {
    return Math.floor(Date.now() / 1000);
  }

  function originOf() {
    try {
      var origin = window.location.origin;
      /* "null" is what an opaque origin reports; keying a relaxation on it would
       * apply one sandboxed iframe's failure to every other one. */
      return typeof origin === "string" && origin.length > 0 && origin !== "null" ? origin : "";
    } catch (err) {
      return "";
    }
  }

  // --------------------------------------------------------------- element state

  function stateOf(element) {
    var state = element[STATE_KEY];
    if (!state) {
      state = {
        progress: null, // last observed presented-frame count (or currentTime)
        frozen: 0,      // consecutive ticks with no progress
        attempts: 0,
        done: false,    // already widened for this element
        waited: 0,      // ticks since widening, 0 = not waiting
        askedReload: false
      };
      try {
        Object.defineProperty(element, STATE_KEY, { value: state, configurable: true });
      } catch (err) {
        element[STATE_KEY] = state;
      }
    }
    return state;
  }

  function isVideo(target) {
    return !!target && String(target.nodeName || "").toUpperCase() === "VIDEO";
  }

  // --------------------------------------------------------------- the candidates

  function candidates() {
    var hidden = util.hiddenFamilies();
    var already = window.__uflinuxCodecFilterRelaxed;
    var out = [];
    if (!Array.isArray(hidden)) {
      return out;
    }
    for (var i = 0; i < hidden.length; i++) {
      var family = hidden[i];
      if (typeof family !== "string" || family.length === 0) {
        continue;
      }
      if (window.__uflinuxCodecBlocked?.includes(family)) continue;
      if (Array.isArray(already) && already.indexOf(family) !== -1) {
        continue; // Already relaxed for this origin; asking again fixes nothing.
      }
      if (out.indexOf(family) === -1) {
        out.push(family);
      }
    }
    return out;
  }

  /* Writes this origin's relaxation into the same localStorage payload the
   * background script owns, then asks bootstrap to republish. Doing it here rather
   * than waiting for the round-trip through the background is the difference
   * between the current player seeing the wider list and the *next* page load
   * seeing it. */
  function widen(families, trigger) {
    var origin = originOf();
    if (origin) {
      var cfg = null;
      try {
        var raw = window.localStorage.getItem(STORAGE_KEY);
        if (raw) {
          cfg = JSON.parse(raw);
        }
      } catch (err) {
        cfg = null;
      }
      if (!cfg || typeof cfg !== "object") {
        cfg = {}; // First document of the session: bootstrap reads the defaults.
      }
      if (!cfg.relaxed || typeof cfg.relaxed !== "object") {
        cfg.relaxed = {};
      }
      var entry = cfg.relaxed[origin] && typeof cfg.relaxed[origin] === "object"
        ? cfg.relaxed[origin] : {};
      cfg.version = 2;
      /* Only this origin's key is replaced, never the map. Replacing the map looks
       * equivalent and is not: the other entries are other sites' earned fallbacks,
       * read out of this same document's localStorage, and wiping them means a site
       * that failed last week is filtered as strictly as one that never did, for as
       * long as it takes the site that just failed to load something. */
      var have = Array.isArray(entry.families) ? entry.families.slice(0) : [];
      for (var i = 0; i < families.length; i++) {
        if (have.indexOf(families[i]) === -1) {
          have.push(families[i]);
        }
      }
      entry.families = have;
      entry.reason = String(trigger);
      entry.at = nowSeconds();
      entry.until = entry.at + RELAX_TTL_S;
      cfg.relaxed[origin] = entry;
      try {
        window.localStorage.setItem(STORAGE_KEY, JSON.stringify(cfg));
        if (typeof window.__uflinuxCodecFilterPublish === "function") {
          window.__uflinuxCodecFilterPublish();
        }
      } catch (err) {
        /* An opaque origin cannot keep it; the background's own write still covers
         * the next navigation, so the fallback is delayed rather than lost. */
      }
    }
    post({ type: "fallback", families: families, reason: trigger });
  }

  function askReload(reason) {
    post({ type: "reload", reason: String(reason) });
  }

  /* The MAIN world has no browser.* API, so the uplink is a postMessage that
   * content/fallback-relay.js forwards to the background. A page can post the same
   * shape itself; the background validates the family names against its own
   * catalogue and only ever widens with what it recognises, so the worst a site can
   * do with a forged message is ask for a codec its own browser already supports. */
  function post(extra) {
    var message = { channel: CHANNEL };
    for (var key in extra) {
      if (Object.prototype.hasOwnProperty.call(extra, key)) {
        message[key] = extra[key];
      }
    }
    try {
      window.postMessage(message, "*");
    } catch (err) {
      // A window that cannot post cannot report; the filter itself is unaffected.
    }
  }

  // -------------------------------------------------------------------- deciding

  function consider(element, trigger) {
    var state = element ? stateOf(element) : containerState;
    if (state.done || state.attempts >= MAX_ATTEMPTS) {
      return;
    }
    state.attempts++;
    var families = candidates();
    if (!families.length) {
      /* Nothing we hid that the platform would have played: this failure is not
       * ours, and staying quiet is the correct answer. No `done`, so a later query
       * that does produce a candidate can still act. */
      return;
    }
    state.done = true;
    lastOutcome = { trigger: trigger, families: families.slice(0) };
    widen(families, trigger);
    if (!element || trigger === "container") {
      // No player to give a grace period: the page has nothing to play right now.
      askReload(trigger);
      return;
    }
    state.waited = 1;
  }

  function stillBroken(element) {
    if (element.error) {
      return true; // A hard error is the strongest signal there is.
    }
    return stateOf(element).frozen >= STARVE_WINDOWS;
  }

  function bufferedAhead(element) {
    try {
      var ranges = element.buffered;
      if (!ranges || !ranges.length) {
        return false;
      }
      for (var i = 0; i < ranges.length; i++) {
        if (ranges.end(i) > element.currentTime + BUFFER_AHEAD_S) {
          return true;
        }
      }
    } catch (err) {
      // A detached or reused element can throw out of the TimeRanges access.
    }
    return false;
  }

  /* Progress, in whatever unit this build exposes. Presented frames are the real
   * question - a decoder that produced nothing presents nothing - and currentTime
   * is the fallback for a build without getVideoPlaybackQuality(). Both are only
   * ever compared with the previous tick's value, so the units never mix. */
  function progressOf(element) {
    if (typeof element.getVideoPlaybackQuality === "function") {
      try {
        var quality = element.getVideoPlaybackQuality();
        if (quality && typeof quality.totalVideoFrames === "number") {
          return quality.totalVideoFrames;
        }
      } catch (err) {
        // Fall through to currentTime.
      }
    }
    if (typeof element.currentTime === "number") {
      return element.currentTime;
    }
    return null;
  }

  function checkContainers() {
    if (typeof util.starvedContainers !== "function" ||
        typeof util.allowedAnyFamily !== "function") {
      return;
    }
    var starved = util.starvedContainers();
    if (!Array.isArray(starved) || starved.length === 0) {
      return;
    }
    if (util.allowedAnyFamily()) {
      return; // The page was told yes to something, so it has something to serve.
    }
    consider(null, "container");
  }

  function watchElement(element) {
    var state = stateOf(element);
    if (state.waited > 0) {
      state.waited++;
      if (state.waited >= GRACE_TICKS) {
        state.waited = 0;
        if (!state.askedReload && stillBroken(element)) {
          state.askedReload = true;
          askReload("still-broken");
        }
      }
    }
    if (document.hidden || element.paused || element.ended || element.seeking) {
      state.progress = null;
      state.frozen = 0;
      return;
    }
    if (element.error || element.mediaKeys || element.readyState < 3) {
      state.progress = null;
      state.frozen = 0;
      return;
    }
    if (!element.videoWidth || !element.videoHeight) {
      state.progress = null;
      state.frozen = 0;
      return; // Audio-only, or metadata that never arrived.
    }
    if (typeof element.getClientRects === "function" &&
        element.getClientRects().length === 0) {
      state.progress = null;
      state.frozen = 0;
      return; // Not rendered: a preview, or a player the site keeps parked.
    }
    if (!bufferedAhead(element)) {
      state.progress = null;
      state.frozen = 0;
      return; // A rebuffer, not a decoder.
    }
    var progress = progressOf(element);
    if (progress === null) {
      state.progress = null;
      state.frozen = 0;
      return;
    }
    if (progress !== state.progress) {
      state.progress = progress;
      state.frozen = 0;
      return;
    }
    state.frozen++;
    if (state.done) {
      return; // Already widened for this element; the grace check above is all that is left.
    }
    var needed = element.duration === Infinity ? STARVE_WINDOWS_LIVE : STARVE_WINDOWS;
    if (state.frozen >= needed) {
      consider(element, "starved");
    }
  }

  // ------------------------------------------------------------------------ ticks

  function tick() {
    if (mode !== "adaptive") return;
    ticks++;
    if (!containerChecked && ticks >= CONTAINER_CHECK_TICKS) {
      containerChecked = true;
      checkContainers();
    }
    var kept = [];
    for (var i = 0; i < tracked.length; i++) {
      var element = tracked[i];
      if (element.isConnected === false) {
        continue; // Gone; the next element to play registers itself again.
      }
      watchElement(element);
      kept.push(element);
    }
    tracked = kept;
    if (containerChecked && tracked.length === 0) {
      stopTicking();
    }
  }

  function startTicking() {
    if (timer === null) {
      timer = setInterval(tick, TICK_MS);
    }
  }

  function stopTicking() {
    if (timer !== null) {
      clearInterval(timer);
      timer = null;
    }
  }

  function track(element) {
    for (var i = 0; i < tracked.length; i++) {
      if (tracked[i] === element) {
        return;
      }
    }
    tracked.push(element);
    startTicking();
  }

  // ---------------------------------------------------------------------- events

  var EVENTS = ["error", "play", "playing", "waiting", "stalled", "loadstart"];

  function onMediaEvent(event) {
    var element = event && event.target;
    if (!isVideo(element)) {
      return;
    }
    track(element);
    if (event.type === "error") {
      var error = element.error;
      /* 1 is MEDIA_ERR_ABORTED, which a site causes itself by changing src, and 2
       * is a network failure. Neither is a codec verdict. */
      if (error && (error.code === 3 || error.code === 4)) {
        consider(element, "error");
      }
    }
  }

  function updateMode() {
    mode = window.__uflinuxCodecFilterMode;
    for (const event of EVENTS) {
      if (mode === "adaptive") document.addEventListener(event, onMediaEvent, true);
      else document.removeEventListener(event, onMediaEvent, true);
    }
    if (mode === "adaptive") {
      ticks = 0;
      containerChecked = false;
      startTicking();
    } else {
      stopTicking();
      tracked = [];
    }
  }
  window.addEventListener("uflinux-mode", updateMode);
  updateMode();

  // --------------------------------------------------------------- introspection

  /* The tick is exposed so test/fallback.js can advance time deterministically
   * instead of waiting on wall-clock timers; a page has no reason to call it. */
  window.__uflinuxCodecFilterTick = tick;
  window.__uflinuxCodecFilterPlayback = {
    version: 1,
    get mode() { return mode; },
    outcome: function () {
      return { trigger: lastOutcome.trigger, families: lastOutcome.families.slice(0) };
    },
    candidates: candidates,
    watched: function () {
      return tracked.length;
    }
  };
})();
