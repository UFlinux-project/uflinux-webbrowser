/*
 * UFLinux codec filter - background worker.
 *
 * Responsibilities:
 *   1. Ask the native host what this machine can decode in hardware.
 *   2. Combine that with the user's per-family overrides and the bundled
 *      catalogue (codecs.json) into an "effective allow-list".
 *   3. Send each connected frame its own effective rules on change.
 *   4. Keep the software fallbacks: when a page reports that it could not play
 *      something with that list and the codec it wanted is one Firefox itself
 *      claims to decode, give it back for that origin and say so.
 *
 * The native host is optional: a machine without the uflinux-webbrowser-codec-filter
 * subpackage must still browse, so every failure path here degrades to the bundled
 * defaults and never blocks the browser.
 */
"use strict";

/*
 * The native host's name. Firefox looks it up as "<name>.json" under
 * native-messaging-hosts/ and validates that name against ^\w+(\.\w+)*$ before it
 * runs anything, so hyphens are not allowed: with one, sendNativeMessage() rejects
 * the application as "Application not found", the probe is never even spawned, and
 * the whole extension runs on the bundled defaults forever, denying AV1 and HEVC on
 * machines that have the hardware for them. Underscores only. host/Makefile derives
 * the installed file name from host/native-manifest.json.in, and `make check-xpi`
 * compares that template's name with this constant, so the three cannot disagree
 * without a build failure.
 */
var HOST = "uflinux_codec_filter_host";

/*
 * The values this worker shares with the two content-script worlds, from constants.js,
 * which the manifest loads before this file. A missing contract is not a degraded
 * startup, it is a broken package: every relaxation would be stamped with an end date of
 * NaN and dropped the next time anything reads it, and the answer given when codecs.json
 * itself cannot be read would be `undefined` rather than a list. A filter that quietly
 * never relaxes anything is exactly the failure this file goes out of its way to make
 * loud, so it fails at load, in the one place a browser shows it.
 */
if (!globalThis.__uflinuxCodecFilterContract) {
  throw new Error("codec-filter: constants.js did not load, so nothing here knows the shared keys");
}
var CONTRACT = globalThis.__uflinuxCodecFilterContract;

// Storage keys. PREFS is the user's choice, PROBE_CACHE what the options page reads,
// SNAPSHOT (below) the allow-list's head start on the next session.
var PREFS = "prefs";
var PROBE_CACHE = "probeCache";
/* The last good probe answer, kept across restarts. Its only job is to make the
 * *second* cold start as good as the first: until the host answers this session,
 * the allow-list is computed from this instead of from the bundled defaults, so a
 * machine that decodes AV1 does not spend its first seconds advertising that it
 * cannot. Hardware changes rarely enough that a day is a safe shelf life, and the
 * probe runs at every startup anyway, so this is only ever a stopgap. */
var SNAPSHOT = "snapshot";
var SNAPSHOT_MAX_AGE_S = 86400;
/*
 * Origins that failed to play something with the filtered list and were given back a
 * codec Firefox itself said it could decode. Keyed by origin rather than global on
 * purpose: "youtube.com needs software AV1" is a fact about youtube.com, and a
 * fallback that applied everywhere is a filter that has quietly stopped being one.
 * Only configFor(origin) leaves the extension. Never send the full map.
 */
var RELAX = "relax";
var RELAX_MAX_AGE_S = CONTRACT.relaxTtlSeconds; // two weeks: long enough to stop paying for the same failure every session
var RELAX_MAX_ATTEMPTS = 3;    // after this the origin is left alone, widened but not retried

/* strict: never react to a failing player. adaptive: the default, react once per
 * site. unrestricted: the old "allow all codecs" escape hatch, which is what an
 * existing stored `allowAll: true` means. */
var MODES = ["strict", "adaptive", "unrestricted"];

/* Tabs that have already been reloaded to let a widened list take effect, keyed
 * "<tabId>|<origin>". In memory only, and deliberately not in storage: the point is
 * that one reload is enough to prove whether the fallback worked, and a guard that
 * survived a restart would let a site fail once per browser session forever. */
var reloadGuard = {};

/*
 * Ceiling on one probe, not an expected duration: the host writes its reply as soon
 * as it has looked at the hardware, typically in well under a second. It is the cold
 * start - disk cache empty, driver loading firmware - that is far slower than it is
 * later. Timing out is not harmless: it means "no probe data", which denies every
 * family that needs hardware, so the ceiling is set above what a slow machine needs
 * rather than below it. The probe runs once per worker lifetime (see startup()), and
 * the bundled defaults or the previous session's snapshot cover the browser until it
 * answers.
 */
var PROBE_TIMEOUT_MS = 15000;

var state = {
  allow: null, // null => do not filter
  allowAll: false,
  mode: "adaptive",
  probedAt: 0,
  source: "none", // "native" | "snapshot" | "bundled" | "skipped" | "none"
  devices: [],
  codecs: {},
  error: "",
  families: [], // the codecs.json catalogue, for the options page
  overrides: {} // the user's per-family overrides, for the options page
};

/* The user's prefs and the catalogue, both read once. `prefs` is filled in by
 * startup() before anything computes an allow-list; `cataloguePromise` is memoised
 * because a save from the options page used to re-fetch codecs.json, which is a file
 * inside the add-on and cannot change while it runs. */
var prefs = { mode: "adaptive", allowAll: false, overrides: {} };
var cataloguePromise = null;

/* origin -> {families, reason, at, until, attempts}. The software fallbacks this
 * machine has earned; see RELAX above for why it is per-origin. */
var relaxations = {};
var sites = {};
var frames = new Map();
var ready = false;

/* What the allow-list is currently computed from: this session's probe reply, or a
 * snapshot from the last one. Also the "we already have hardware data" test, which
 * is what keeps a prefs change from starting a second probe. */
var probeData = null;
var probeInFlight = null;
var probeFailed = false; // outcome of the last probe attempt, for the options page

function nowSeconds() {
  return Math.floor(Date.now() / 1000);
}

function log() {
  try {
    var args = ["codec-filter"];
    for (var i = 0; i < arguments.length; i++) {
      args.push(arguments[i]);
    }
    console.log.apply(console, args);
  } catch (err) {
    // A logging failure must never break the pipeline.
  }
}

/*
 * Startup timing, because "the add-on is slow to start" is otherwise unfalsifiable.
 * Every phase is measured from the moment this script started running and logged as
 * it happens, so about:debugging shows where the seconds went: reading storage,
 * publishing a first allow-list, and the probe.
 */
var startupAt = Date.now();
function phase(name, extra) {
  var ms = Date.now() - startupAt;
  log(name + " after " + ms + "ms" + (extra ? " (" + extra + ")" : ""));
}

// ------------------------------------------------------------------ catalogue

function loadCatalogue() {
  return fetch(browser.runtime.getURL("codecs.json"))
    .then(function (response) {
      if (!response.ok) {
        throw new Error("codecs.json: HTTP " + response.status);
      }
      return response.json();
    })
    .then(function (json) {
      if (!json || !Array.isArray(json.families)) {
        throw new Error("codecs.json: unexpected shape");
      }
      return json;
    });
}

function getCatalogue() {
  if (!cataloguePromise) {
    cataloguePromise = loadCatalogue().catch(function (err) {
      log("bundled catalogue unavailable:", err && err.message);
      /* Memoising the failure too, on purpose: a missing codecs.json will not
       * reappear, and retrying the fetch on every prefs save would mean a failing
       * path that is re-walked for the life of the session. */
      return null;
    });
  }
  return cataloguePromise;
}

// ---------------------------------------------------------------------- probe

function withTimeout(promise, ms) {
  return new Promise(function (resolve, reject) {
    var timer = setTimeout(function () {
      reject(new Error("native host timed out after " + ms + "ms"));
    }, ms);
    promise.then(
      function (value) {
        clearTimeout(timer);
        resolve(value);
      },
      function (err) {
        clearTimeout(timer);
        reject(err);
      }
    );
  });
}

function probeHost(snapshot) {
  const request = snapshot?.fingerprint ? "cache:" + snapshot.fingerprint : { probe: true };
  return withTimeout(browser.runtime.sendNativeMessage(HOST, request), PROBE_TIMEOUT_MS)
    .then(async function (reply) {
      if (snapshot?.fingerprint && reply?.unchanged === true) return snapshot;
      if (probeData && reply?.fingerprint && reply.fingerprint !== probeData.fingerprint) {
        probeData = null;
        await dropSnapshot();
      }
      if (!reply || typeof reply !== "object" || !reply.codecs) {
        throw new Error("native host returned an unusable reply");
      }
      log("native messaging reply received");
      if (reply.error) {
        throw new Error("native host: " + reply.error);
      }
      /*
       * A reply that names no hardware at all is a failure, not "this machine can
       * decode nothing". computeEffective() is fail-closed once a probe exists (it
       * asks the probe for each family), so an empty set would deny h264 and vp9 on
       * a machine where the probe merely could not open a render node, and the page
       * would be left with VP8 only. The host now reports an "error" for exactly
       * that case; this check keeps an older host honest too.
       */
      var seen = 0;
      for (var family in reply.codecs) {
        if (Object.prototype.hasOwnProperty.call(reply.codecs, family)) {
          seen++;
          break;
        }
      }
      if (seen === 0) {
        throw new Error("native host reported no hardware decode at all");
      }
      return reply;
    });
}

// ------------------------------------------------------------------ effective

function normalisePrefs(stored) {
  var p = (stored && typeof stored === "object") ? stored : {};
  /* An older stored prefs object has `allowAll` and no `mode`; a hand-edited one can
   * have a mode that is not one of the three. Both have to land somewhere sane,
   * because every other decision in this file reads `allowAll` off the result. */
  var mode = MODES.indexOf(p.mode) !== -1
    ? p.mode
    : (p.allowAll === true ? "unrestricted" : "adaptive");
  return {
    mode: mode,
    allowAll: mode === "unrestricted",
    overrides: (p.overrides && typeof p.overrides === "object") ? p.overrides : {}
  };
}

/* ------------------------------------------------------------------- fallbacks */

/* Family names this add-on knows. A relaxation is only ever stored for one of them:
 * a page (or a forged message) that asks for "av99" gets nothing, rather than a
 * family name the content scripts have no parser for. */
function knownFamilies(catalogue) {
  var source = Array.isArray(state.families) ? state.families : [];
  if (catalogue && Array.isArray(catalogue.families)) {
    source = catalogue.families; // Startup runs before state.families is filled.
  }
  var names = [];
  for (var i = 0; i < source.length; i++) {
    if (source[i] && typeof source[i].family === "string") {
      names.push(source[i].family);
    }
  }
  if (names.length) {
    return names;
  }
  return ["h264", "vp8", "vp9.0", "vp9.1", "vp9.2", "vp9.3", "av01", "hevc", "theora"];
}

function originOf(url) {
  try {
    const parsed = new URL(url);
    return ["http:", "https:"].includes(parsed.protocol) ? parsed.origin : "";
  } catch { return ""; }
}

function normaliseRelaxations(stored, catalogue) {
  var out = {};
  if (!stored || typeof stored !== "object") {
    return out;
  }
  var now = nowSeconds();
  var known = knownFamilies(catalogue);
  for (var origin in stored) {
    if (!Object.prototype.hasOwnProperty.call(stored, origin)) {
      continue;
    }
    var entry = stored[origin];
    if (!entry || typeof entry !== "object" || !Array.isArray(entry.families)) {
      continue;
    }
    var until = Number(entry.until) || 0;
    if (!(until > now)) {
      continue; // Expired, or a value that never said when it ends.
    }
    var families = [];
    for (var i = 0; i < entry.families.length; i++) {
      var family = entry.families[i];
      if (typeof family === "string" && known.indexOf(family) !== -1 &&
          families.indexOf(family) === -1) {
        families.push(family);
      }
    }
    if (!families.length) {
      continue;
    }
    out[origin] = {
      families: families,
      reason: String(entry.reason || ""),
      at: Number(entry.at) || 0,
      until: until,
      attempts: Math.min(Number(entry.attempts) || 1, RELAX_MAX_ATTEMPTS)
    };
  }
  return out;
}

/*
 * The relaxation map exactly as it was last handed to storage, serialised, or null when
 * nothing has been written this session.
 *
 * liveRelaxations() is a read path - it runs for every published allow-list, for every
 * badge refresh and for every options-page refresh - and pruning has to reach storage or
 * a site that failed once is exempt forever, so it has to be able to write. Comparing
 * against what is already stored is what stops "nothing changed" from being a write.
 * Without the comparison an expired entry is never removed from the in-memory map, so
 * every later call finds it, calls the map dirty and writes the same bytes again - and
 * the write fires the options page's storage.onChanged, which asks for the state again,
 * which calls updateBadge(), which calls this. One stale entry was a write loop with a
 * page refresh in the middle of it.
 */
var relaxStored = null;

/*
 * What a page is told about fallbacks: the live set, with anything expired gone.
 *
 * Two views, not one. What is stored is every unexpired entry; what is returned is the
 * subset the current mode and the user's overrides actually allow, because a page must not
 * be told about a fallback that is in force. They are not the same map and must not be
 * confused: writing the returned view back would delete a site's earned codec the moment
 * somebody switches to strict mode, which is the state the next switch back out of it
 * needs. Only expiry prunes.
 */
function liveRelaxations() {
  var now = nowSeconds();
  var out = {};
  var kept = {};
  for (var origin in relaxations) {
    if (relaxations[origin].until <= now) {
      continue;
    }
    kept[origin] = relaxations[origin];
    if (configFor(origin).relaxed[origin]) {
      out[origin] = relaxations[origin];
    }
  }
  var serialised = JSON.stringify(kept);
  if (serialised !== relaxStored) {
    relaxStored = serialised;
    browser.storage.local.set(makeEntry(RELAX, kept)).catch(function (err) {
      relaxStored = null; // A write that did not land must not be believed forever.
      log("relaxation write failed", err && err.message);
      return null;
    });
  }
  return out;
}

/*
 * One page failed with the filtered list. Record what the platform said it could
 * decode, so the next document from this origin is filtered with that back in.
 *
 * `attempts` counts every report, including one that added nothing new: a site that
 * was given AV1 back and still cannot play has now proven the fallback did not help,
 * and the third report stops both the widening and the reloading. Without that the
 * adaptive mode would be a mechanism that retries the same failure once per page
 * view, forever.
 */
function recordRelaxation(origin, families, reason) {
  var known = knownFamilies();
  var entry = Object.prototype.hasOwnProperty.call(relaxations, origin)
    ? relaxations[origin]
    : null;
  if (!entry) {
    entry = { families: [], reason: "", at: 0, until: 0, attempts: 0 };
    relaxations[origin] = entry;
  }
  if (entry.attempts >= RELAX_MAX_ATTEMPTS) {
    return { accepted: false, families: entry.families, attempts: entry.attempts };
  }
  var added = [];
  var list = Array.isArray(families) ? families : [];
  for (var i = 0; i < list.length; i++) {
    var family = list[i];
    if (prefs.overrides[family] === false || typeof family !== "string" || known.indexOf(family) === -1) {
      continue;
    }
    if (entry.families.indexOf(family) === -1) {
      entry.families.push(family);
      added.push(family);
    }
  }
  if (!entry.families.length) {
    delete relaxations[origin]; // Nothing recognisable: do not keep an empty entry.
    return { accepted: false, families: [], attempts: entry.attempts };
  }
  entry.attempts = Math.min(entry.attempts + 1, RELAX_MAX_ATTEMPTS);
  entry.reason = String(reason || "");
  entry.at = nowSeconds();
  entry.until = entry.at + RELAX_MAX_AGE_S;
  return {
    accepted: true,
    added: added,
    families: entry.families,
    attempts: entry.attempts,
    exhausted: entry.attempts >= RELAX_MAX_ATTEMPTS
  };
}

function clearRelaxations() {
  relaxations = {};
  reloadGuard = {};
  /* An absent key and an empty map are the same thing to every reader, so the belief
   * about what is stored has to say "empty" rather than "unknown" here, or the next
   * publish would write back a map that was just removed. */
  relaxStored = "{}";
  return browser.storage.local.remove(RELAX).catch(function () {
    return null;
  });
}

/* A reload is the only thing that reliably makes an MSE player ask again, and it is
 * also the only part of this feature a user can notice, so it is allowed exactly once
 * per tab per origin and only where a fallback was actually recorded. */
function requestReload(tabId, origin) {
  if (modeFor(origin) !== "adaptive") {
    return { reloaded: false, ignored: "mode" };
  }
  if (typeof tabId !== "number" || !origin) {
    return { reloaded: false, ignored: "no tab" };
  }
  if (!configFor(origin).relaxed[origin]) {
    return { reloaded: false, ignored: "no fallback for this site" };
  }
  var key = tabId + "|" + origin;
  if (reloadGuard[key]) {
    return { reloaded: false, ignored: "already reloaded once in this tab" };
  }
  if (!browser.tabs || !browser.tabs.reload) {
    return { reloaded: false, ignored: "no tabs API" };
  }
  reloadGuard[key] = true;
  log("reloading tab", tabId, "once, so the widened codec list takes effect");
  return Promise.resolve(browser.tabs.reload(tabId)).then(function () {
    return { reloaded: true };
  }, function (err) {
    delete reloadGuard[key];
    return { reloaded: false, ignored: String((err && err.message) || err) };
  });
}

/* One global badge, not a per-tab one: what it says is "this add-on gave a site
 * something back", which is a property of the session, and a per-tab badge can go
 * stale in three ways (a reload, a navigation, a mode change) that all have to be
 * chased to keep it honest. It is here so that a tab which reloaded itself has an
 * explanation the user can find without opening a console. */
function updateBadge() {
  if (!browser.browserAction || typeof browser.browserAction.setBadgeText !== "function") {
    return;
  }
  const on = Object.entries(liveRelaxations()).some(([origin, entry]) =>
    modeFor(origin) === "adaptive" && entry.families.some(f => prefs.overrides[f] !== false));
  try {
    browser.browserAction.setBadgeText({ text: on ? "SW" : "" });
    if (on && typeof browser.browserAction.setBadgeBackgroundColor === "function") {
      browser.browserAction.setBadgeBackgroundColor({ color: "#b4690e" });
    }
    if (typeof browser.browserAction.setTitle === "function") {
      browser.browserAction.setTitle({
        title: on
          ? "UFLinux Codec Filter - software decoding enabled for at least one site"
          : "UFLinux Codec Filter"
      });
    }
  } catch (err) {
    // A badge is never worth breaking the pipeline over.
  }
}

/*
 * A snapshot from an earlier session, if there is one and it is not stale. Returns
 * the same shape a probe reply has, so nothing downstream can tell the difference
 * except through `source`.
 */
function usableSnapshot(stored) {
  if (!stored || typeof stored !== "object" || !stored.codecs) {
    return null;
  }
  var at = Number(stored.probed_at) || 0;
  var age = nowSeconds() - at;
  if (at === 0 || age < 0 || age > SNAPSHOT_MAX_AGE_S) {
    return null;
  }
  if (!Array.isArray(stored.devices)) {
    return null;
  }
  return stored;
}

/*
 * The effective allow-list is: for every family in the catalogue, use the
 * user's explicit override if present; otherwise allow it if the probe saw
 * hardware for it, or if it is software-only-but-always-ok (VP8, Theora);
 * otherwise use the catalogue's default_allowed.
 */
function computeEffective(catalogue, probe, prefs) {
  var hardware = (probe && probe.codecs && typeof probe.codecs === "object") ? probe.codecs : {};
  var haveHardware = probe !== null;
  var allow = [];

  for (var i = 0; i < catalogue.families.length; i++) {
    var entry = catalogue.families[i];
    var family = entry.family;
    var allowed;
    if (Object.prototype.hasOwnProperty.call(prefs.overrides, family)) {
      allowed = prefs.overrides[family] === true;
    } else if (entry.allow_without_hardware === true) {
      allowed = true;
    } else if (haveHardware) {
      allowed = hardware[family] === true;
    } else {
      allowed = entry.default_allowed === true;
    }
    if (allowed) {
      allow.push(family);
    }
  }
  return allow;
}

/*
 * One place decides the allow-list and everything the UI shows about it, because the
 * same arithmetic runs for a fresh probe, for a snapshot, and for a prefs change.
 * `source` is what the options page reports; `keepError` is for the case where the
 * probe just failed and the answer on screen is a snapshot's, which the user has to
 * be able to see.
 */
function applyProbeResult(result, source, keepError) {
  return getCatalogue().then(function (catalogue) {
    state.allowAll = prefs.allowAll === true;
    state.mode = prefs.mode;
    state.overrides = prefs.overrides;

    if (!catalogue) {
      /* No catalogue: fall back to the built-in minimum so pages still work. That is the
       * contract's default list, the same one a session's first document is filtered
       * with - the families codecs.json marks default_allowed or allow_without_hardware -
       * rather than a second copy of that decision, spelled a second way. */
      state.source = "none";
      state.allow = state.allowAll ? null : CONTRACT.defaultAllowList
        .filter(f => prefs.overrides[f] !== false);
      state.families = [];
      state.devices = result && Array.isArray(result.devices) ? result.devices : [];
      state.codecs = result && result.codecs ? result.codecs : {};
      state.probedAt = (result && result.probed_at) || 0;
      return publishToLocal();
    }

    state.families = catalogue.families;
    state.devices = result && Array.isArray(result.devices) ? result.devices : [];
    state.codecs = result && result.codecs ? result.codecs : {};
    state.probedAt = (result && result.probed_at) || 0;
    state.source = source;
    if (!keepError) {
      state.error = "";
    }
    state.allow = state.allowAll ? null : computeEffective(catalogue, result, prefs);
    return publishToLocal();
  });
}

/*
 * Why the startup probe would be pointless, or null if it should run.
 *
 * With "allow all codecs" on, nothing is filtered at all, so asking the kernel what
 * it can decode buys nothing until the option is turned off again - and turning it
 * off starts the probe then. A filtered site override still needs hardware data.
 */
function probeSkipReason() {
  if (prefs.allowAll && !Object.values(sites).some(m => m !== "unrestricted")) {
    return "all codecs are allowed, so nothing is filtered";
  }
  return null;
}

function startProbe(snapshot) {
  if (probeInFlight) {
    return probeInFlight;
  }
  probeInFlight = probeHost(snapshot).then(
    function (reply) {
      probeInFlight = null;
      probeFailed = false;
      probeData = reply;
      phase("probe answered", (reply.devices || []).length + " device(s)");
      return applyProbeResult(reply, reply === snapshot ? "snapshot" : "native").then(function () {
        return persistSnapshot(reply);
      });
    },
    function (err) {
      probeInFlight = null;
      probeFailed = true;
      var message = String((err && err.message) || err);
      if (probeData) {
        /* The hardware did not change between the snapshot and now; a probe that
         * failed this session is a reason to report a problem, not to throw away an
         * answer that came from this same machine. Keep the list, say what happened. */
        state.error = "probe failed this session: " + message;
        log(state.error);
        return publishToLocal();
      }
      state.error = message;
      log("native probe failed:", message);
      /* keepError: the reason is the interesting part of the state now, and the
       * allow-list that goes with it is the catalogue's defaults. */
      return applyProbeResult(null, "bundled", true);
    }
  );
  return probeInFlight;
}

function persistSnapshot(reply) {
  return browser.storage.local.set(makeEntry(SNAPSHOT, {
    probed_at: reply.probed_at || nowSeconds(),
    fingerprint: reply.fingerprint || "",
    devices: reply.devices || [],
    codecs: reply.codecs || {}
  })).catch(function (err) {
    log("snapshot not saved:", err && err.message);
  });
}

function dropSnapshot() {
  return browser.storage.local.remove(SNAPSHOT).catch(function () {
    return null;
  });
}

// ------------------------------------------------------------------ persistence

function publishToLocal() {
  ready = true;
  updateBadge();
  frames.forEach(sendConfig);
  return browser.storage.local.set(makeEntry(PROBE_CACHE, {
    at: state.probedAt,
    source: state.source,
    devices: state.devices,
    codecs: state.codecs || {},
    error: state.error,
    allow: state.allow,
    allowAll: state.allowAll,
    mode: state.mode,
    relaxed: liveRelaxations()
  })).catch(err => log("probe cache write failed", err.message));
}

function makeEntry(key, value) {
  var entry = {};
  entry[key] = value;
  return entry;
}

// Each connection belongs to exactly one document. Never give a page the
// exception database, even transiently in an injected script or a subframe.
function modeFor(origin) {
  return sites[origin] || prefs.mode;
}

function configFor(origin) {
  const mode = modeFor(origin);
  const allow = mode === "unrestricted" ? null :
    (state.allow || computeEffective({ families: state.families }, probeData, prefs));
  const blocked = Object.keys(prefs.overrides).filter(f => prefs.overrides[f] === false);
  const entry = mode === "adaptive" && relaxations[origin];
  const relaxed = {};
  if (entry && entry.until > nowSeconds()) {
    const families = entry.families.filter(f => !blocked.includes(f));
    if (families.length) relaxed[origin] = { families, until: entry.until };
  }
  // Do not constrain a family when another backend can decode it but
  // cannot describe its limits (e.g. V4L2 without VA profile metadata).
  const limits = {};
  for (const device of state.devices) {
    for (const profile of device.profiles || []) {
      const f = profile.family;
      if (prefs.overrides[f] !== undefined || !allow?.includes(f) ||
          state.devices.some(d => d.codecs?.[f] && !d.profiles?.length)) continue;
      (limits[f] ||= []).push(profile);
    }
  }
  return { version: 2, allow, allowAll: allow === null, blocked, relaxed, mode, limits };
}

function sendConfig(frame) {
  if (!ready) return;
  const config = configFor(frame.origin);
  const key = JSON.stringify(config);
  if (frame.last === key) return;
  try {
    frame.port.postMessage(config);
    frame.last = key;
  } catch { frames.delete(frame.port); }
}

browser.runtime.onConnect.addListener(port => {
  if (port.name !== "codec-config") return;
  const origin = originOf(port.sender.url);
  if (!origin) return;
  const frame = { port, origin };
  frames.set(port, frame);
  port.onDisconnect.addListener(() => frames.delete(port));
  sendConfig(frame);
});

// ---------------------------------------------------------------------- startup

/*
 * The whole startup path, and it runs once.
 *
 * It used to run three times: once from the bottom of this file, once from
 * runtime.onStartup and once from runtime.onInstalled, each one re-fetching
 * codecs.json and re-spawning the probe. All three fire in the same tick of a
 * session start - the script body runs first, then the two events are dispatched -
 * so the coalescing that hid it only worked while the first was still in flight, and
 * an add-on update, where onInstalled forces, probed twice for certain. One call
 * site, with the phases logged, is what makes "it starts slowly" a question with an
 * answer.
 */
function startup() {
  phase("worker started");
  return Promise.all([
    browser.storage.local.get([PREFS, SNAPSHOT, RELAX, "sites"]),
    getCatalogue()
  ]).then(
    function (results) {
      var stored = results[0] || {};
      prefs = normalisePrefs(stored[PREFS]);
      sites = stored.sites || {};
      /* Before the first allow-list is published: a page that loads in the first
       * second of a session has to be filtered with the fallbacks it has already
       * earned, or every session starts by paying for the same failure again. */
      relaxations = normaliseRelaxations(stored[RELAX], results[1]);
      /* Believed stored until something actually changes: what was just read is on disk
       * in this exact shape, so the first read path has no reason to write it back. */
      relaxStored = JSON.stringify(relaxations);
      phase("storage read");

      /* A snapshot first, before the probe: the point is that the first document of
       * the session is filtered with yesterday's knowledge rather than with the
       * bundled defaults, and that has to happen before any page can ask. */
      var snapshot = usableSnapshot(stored[SNAPSHOT]);
      if (snapshot && !probeSkipReason()) {
        probeData = snapshot;
        return applyProbeResult(snapshot, "snapshot", false).then(function () {
          phase("allow-list published", "from the previous session's probe");
        });
      }
      return null;
    }
  ).then(function () {
    var reason = probeSkipReason();
    if (reason !== null) {
      /* Nothing to ask and nothing to act on. Reported, not hidden: the options page
       * says the probe did not run and why, rather than implying the host failed. */
      state.source = "skipped";
      state.error = reason;
      return applyProbeResult(probeData, probeData ? "snapshot" : "skipped", true).then(function () {
        phase("probe skipped", reason);
      });
    }
    return startProbe(probeData).then(function () {
      phase("probe settled");
    });
  }, function (err) {
    // Storage itself failed, which is rare and terminal for this add-on.
    state.error = String((err && err.message) || err);
    log("startup failed:", state.error);
    return applyProbeResult(null, "none", true);
  });
}

/* Recompute from whatever is known, and probe if filtering only just became
 * possible. Called when the options page saves: switching "allow all" off means the
 * machine now has to be asked, and switching an override needs no probe at all. */
function refreshAfterPrefsChange() {
  const skip = probeSkipReason();
  if (skip && !probeData) {
    state.error = skip;
    return applyProbeResult(null, "skipped", true);
  }
  var mustProbe = !skip && probeData === null && probeInFlight === null;
  var source;
  if (!probeData) {
    source = "bundled";
  } else {
    /* "skipped" was true a moment ago and may well not be now; data in hand means
     * the honest label is where that data came from. */
    source = state.source === "skipped" ? "snapshot" : state.source;
  }
  var recompute = applyProbeResult(probeData, source, false);
  if (mustProbe) {
    return recompute.then(function () {
      return startProbe();
    });
  }
  return recompute;
}

// -------------------------------------------------------------------- messages

function onMessage(message, sender) {
  var type = message && message.type;

  if (type === "site-mode") {
    const origin = originOf(message.origin);
    if (!origin || (message.mode && !MODES.includes(message.mode))) {
      return Promise.resolve({ ok: false });
    }
    if (message.mode) sites[origin] = message.mode;
    else delete sites[origin];
    return browser.storage.local.set({ sites }).then(refreshAfterPrefsChange)
      .then(() => ({ ok: true }));
  }
  if (type === "get-state") {
    const origin = originOf(message.origin);
    return Promise.resolve({
      ok: true,
      state: {
        allow: state.allow,
        allowAll: state.allowAll,
        mode: state.mode,
        probedAt: state.probedAt,
        source: state.source,
        error: state.error,
        devices: state.devices,
        codecs: state.codecs || {},
        families: state.families,
        overrides: state.overrides,
        siteMode: sites[origin] || "",
        site: configFor(origin),
        sites,
        relax: liveRelaxations()
      }
    });
  }

  if (type === "re-probe") {
    // The one path that always spawns the host again, from the options page button.
    return startProbe().then(function () {
      return {
        ok: !probeFailed,
        allow: state.allow,
        source: state.source,
        error: state.error
      };
    });
  }

  if (type === "save-prefs") {
    prefs = normalisePrefs({
      mode: message.mode,
      allowAll: message.allowAll === true,
      overrides: message.overrides || {}
    });
    return browser.storage.local.set(makeEntry(PREFS, prefs)).then(function () {
      return refreshAfterPrefsChange();
    }).then(function () {
      return { ok: true, allow: state.allow, allowAll: state.allowAll, mode: state.mode };
    });
  }

  /*
   * A page failed to play something and the monitor in its document worked out that
   * the codec it needed was one we hid. The document has already widened its own
   * copy of the allow-list; what it cannot do from the page's realm is remember, so
   * this is where the decision becomes per-origin state and reaches the other tabs.
   */
  if (type === "playback-fallback") {
    var origin = sender && typeof sender.url === "string" ? originOf(sender.url) : "";
    var tab = sender && sender.tab;
    if (modeFor(origin) !== "adaptive") {
      return Promise.resolve({ ok: true, accepted: false, ignored: "mode" });
    }
    if (!origin) {
      return Promise.resolve({ ok: true, accepted: false, ignored: "no usable origin" });
    }
    const candidates = (Array.isArray(message.families) ? message.families : [])
      .filter(f => prefs.overrides[f] !== false);
    if (!candidates.length) return Promise.resolve({ ok: true, accepted: false });
    var outcome = recordRelaxation(origin, candidates, message.reason);
    var reply = {
      ok: true,
      accepted: outcome.accepted,
      families: outcome.families,
      attempts: outcome.attempts
    };
    if (!outcome.accepted) {
      return Promise.resolve(reply);
    }
    log("software fallback for", origin, ":", outcome.families.join(", "),
      "(" + (message.reason || "unspecified") + ")");
    return browser.storage.local.set(makeEntry(RELAX, relaxations)).then(
      function () {
        return publishToLocal();
      },
      function (err) {
        log("fallback not persisted:", err && err.message);
        return publishToLocal();
      }
    ).then(function () {
      if (outcome.exhausted && tab && typeof tab.id === "number") {
        /* The widened list stays - the platform can decode those codecs, so keeping
         * them advertised costs nothing - but this site has now failed with them
         * twice, and a third reload would be the extension retrying its own guess. */
        reloadGuard[tab.id + "|" + origin] = true;
      }
      return reply;
    });
  }

  if (type === "playback-reload") {
    var asked = sender && sender.tab;
    return Promise.resolve(requestReload(asked && asked.id,
      sender && typeof sender.url === "string" ? originOf(sender.url) : ""));
  }

  if (type === "clear-relaxations") {
    return clearRelaxations().then(function () {
      return publishToLocal();
    }).then(function () {
      return { ok: true };
    });
  }

  return Promise.resolve({ ok: false, error: "unknown message" });
}

// --------------------------------------------------------------------- wiring

browser.runtime.onMessage.addListener(onMessage);

/*
 * runtime.onStartup is deliberately not observed: this file's own body already ran
 * startup(), and a background script is loaded exactly once per browser session, so
 * a listener there would be a second probe of the same session for no information.
 * runtime.onInstalled is observed only for an add-on update, where the bundled
 * catalogue may genuinely have changed under the snapshot this session started from.
 */
browser.runtime.onInstalled.addListener(function (details) {
  if (!details || details.reason !== "update") {
    return;
  }
  /*
   * Nothing here needs a second probe. The files on disk are already the new
   * version's when this fires, so this session's probe used the new catalogue and
   * overwrote the snapshot with a fresh answer. The case that does matter is an
   * allow-list computed from the *previous* version's snapshot - a vocabulary that
   * changed between versions is exactly what a snapshot cannot survive - so drop it
   * and fall back to the new catalogue's defaults rather than keep trusting it.
   */
  if (state.source === "native") return;
  phase("add-on updated, dropping the previous version's snapshot");
  dropSnapshot().then(function () {
    if (state.source === "snapshot") {
      probeData = null;
      return applyProbeResult(null, "bundled", false);
    }
    return null;
  });
});

/*
 * The fallback reload guard is per tab, so a closed tab has to give its entries
 * back: Firefox reuses tab ids across a session, and an entry left behind could
 * suppress a legitimate one-reload in a tab that has nothing to do with the site
 * that earned it.
 */
browser.tabs.onRemoved.addListener(function (tabId) {
  for (var key in reloadGuard) {
    if (Object.prototype.hasOwnProperty.call(reloadGuard, key) &&
        String(key).indexOf(tabId + "|") === 0) {
      delete reloadGuard[key];
    }
  }
});

startup();

if (browser.menus) {
  browser.menus.create({
    id: "diagnostics", contexts: ["tools_menu", "browser_action"], title: tr("diagnostics")
  });
  browser.menus.onClicked.addListener(info => {
    if (info.menuItemId === "diagnostics") browser.runtime.openOptionsPage();
  });
}
