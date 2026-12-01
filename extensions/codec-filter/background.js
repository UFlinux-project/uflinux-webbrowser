/*
 * UFLinux codec filter - background worker.
 *
 * Responsibilities:
 *   1. Ask the native host what this machine can decode in hardware.
 *   2. Combine that with the user's per-family overrides and the bundled
 *      catalogue (codecs.json) into an "effective allow-list".
 *   3. Mirror that list into every tab's localStorage under LOCAL_KEY, where the
 *      MAIN-world bootstrap script can read it synchronously.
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
// Storage keys. PREFS is the user's choice, PROBE_CACHE what the options page reads,
// SNAPSHOT (below) the allow-list's head start on the next session.
var PREFS = "prefs";
var PROBE_CACHE = "probeCache";
var LOCAL_KEY = "uflinux.codecfilter.allow";
/* The last good probe answer, kept across restarts. Its only job is to make the
 * *second* cold start as good as the first: until the host answers this session,
 * the allow-list is computed from this instead of from the bundled defaults, so a
 * machine that decodes AV1 does not spend its first seconds advertising that it
 * cannot. Hardware changes rarely enough that a day is a safe shelf life, and the
 * probe runs at every startup anyway, so this is only ever a stopgap. */
var SNAPSHOT = "snapshot";
var SNAPSHOT_MAX_AGE_S = 86400;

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

// Families that are always fine to advertise regardless of hardware, read from
// codecs.json; kept here as a last-ditch constant in case even that fetch fails.
var ALWAYS_OK_FALLBACK = ["vp8", "theora"];

var state = {
  allow: null, // null => do not filter
  allowAll: false,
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
var prefs = { allowAll: false, overrides: {} };
var cataloguePromise = null;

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

function probeHost() {
  return withTimeout(browser.runtime.sendNativeMessage(HOST, { probe: true }), PROBE_TIMEOUT_MS)
    .then(function (reply) {
      if (!reply || typeof reply !== "object" || !reply.codecs) {
        throw new Error("native host returned an unusable reply");
      }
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
  return {
    allowAll: p.allowAll === true,
    overrides: (p.overrides && typeof p.overrides === "object") ? p.overrides : {}
  };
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
  return { devices: stored.devices, codecs: stored.codecs, probed_at: at };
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
    state.overrides = prefs.overrides;

    if (!catalogue) {
      // No catalogue: fall back to the built-in minimum so pages still work.
      state.source = "none";
      state.allow = state.allowAll ? null : ALWAYS_OK_FALLBACK.concat(["h264", "vp9.0", "vp9.2"]);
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
 * off starts the probe then (see onPrefsChanged). And if this build exposes neither
 * the tabs nor the webRequest API, the allow-list cannot reach a document, so the
 * answer could not be acted on either way.
 */
function probeSkipReason() {
  if (prefs.allowAll) {
    return "all codecs are allowed, so nothing is filtered";
  }
  if (typeof browser.tabs === "undefined" && typeof browser.webRequest === "undefined") {
    return "this build cannot hand a codec list to a page";
  }
  return null;
}

function startProbe() {
  if (probeInFlight) {
    return probeInFlight;
  }
  probeInFlight = probeHost().then(
    function (reply) {
      probeInFlight = null;
      probeFailed = false;
      probeData = reply;
      phase("probe answered", (reply.devices || []).length + " device(s)");
      return applyProbeResult(reply, "native").then(function () {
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
    devices: reply.devices || [],
    codecs: reply.codecs || {}
  })).catch(function (err) {
    log("snapshot not saved:", err && err.message);
  });
}

function dropSnapshot() {
  probeData = null;
  return browser.storage.local.remove(SNAPSHOT).catch(function () {
    return null;
  });
}

// ------------------------------------------------------------------ persistence

function publishToLocal() {
  var payload = currentPayload();
  return browser.storage.local.set(makeEntry(PROBE_CACHE, {
    at: state.probedAt,
    source: state.source,
    devices: state.devices,
    codecs: state.codecs || {},
    error: state.error,
    allow: state.allow,
    allowAll: state.allowAll
  })).then(function () {
    return writeLocalToAllTabs(payload);
  });
}

function makeEntry(key, value) {
  var entry = {};
  entry[key] = value;
  return entry;
}

// ------------------------------------------------------------- localStorage IO

/*
 * Firefox has no `world` option for tabs.executeScript, so this runs in the
 * extension's isolated world. That is fine: localStorage is per-origin, not
 * per-world, so the write is visible to content/bootstrap.js in the page's main
 * world. One self-contained statement, no identifiers to collide with.
 */
function localStorageCode(payload) {
  return "try{localStorage.setItem(" + JSON.stringify(LOCAL_KEY) + "," +
    JSON.stringify(JSON.stringify(payload)) + ");}catch(e){}void 0;";
}

function writeLocalToTab(tabId) {
  return browser.tabs.executeScript(tabId, {
    code: localStorageCode(currentPayload()),
    runAt: "document_start",
    allFrames: true
  }).catch(function (err) {
    log("localStorage write skipped for tab", tabId, err && err.message);
  });
}

function currentPayload() {
  return {
    allow: state.allow,
    allowAll: state.allowAll,
    probedAt: state.probedAt,
    source: state.source
  };
}

function writeLocalToAllTabs(payload) {
  if (typeof browser.tabs === "undefined" || !browser.tabs.query) {
    return Promise.resolve();
  }
  var code = localStorageCode(payload || currentPayload());
  return browser.tabs.query({}).then(function (tabs) {
    var writes = [];
    for (var i = 0; i < tabs.length; i++) {
      var tab = tabs[i];
      if (typeof tab.id !== "number") {
        continue;
      }
      writes.push(browser.tabs.executeScript(tab.id, {
        code: code,
        runAt: "document_start",
        allFrames: true
      }).catch(function (err) {
        log("localStorage write skipped for tab", tab.id, err && err.message);
      }));
    }
    return Promise.all(writes);
  }, function () {
    return null;
  });
}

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
    browser.storage.local.get([PREFS, SNAPSHOT]),
    getCatalogue()
  ]).then(
    function (results) {
      var stored = results[0] || {};
      prefs = normalisePrefs(stored[PREFS]);
      phase("storage read");

      /* A snapshot first, before the probe: the point is that the first document of
       * the session is filtered with yesterday's knowledge rather than with the
       * bundled defaults, and that has to happen before any page can ask. */
      var snapshot = usableSnapshot(stored[SNAPSHOT]);
      if (snapshot) {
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
    return startProbe().then(function () {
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
  var mustProbe = probeSkipReason() === null && probeData === null && probeInFlight === null;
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

  if (type === "get-state") {
    return Promise.resolve({
      ok: true,
      state: {
        allow: state.allow,
        allowAll: state.allowAll,
        probedAt: state.probedAt,
        source: state.source,
        error: state.error,
        devices: state.devices,
        codecs: state.codecs || {},
        families: state.families,
        overrides: state.overrides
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
      allowAll: message.allowAll === true,
      overrides: message.overrides || {}
    });
    return browser.storage.local.set(makeEntry(PREFS, prefs)).then(function () {
      return refreshAfterPrefsChange();
    }).then(function () {
      return { ok: true, allow: state.allow, allowAll: state.allowAll };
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
  phase("add-on updated, dropping the previous version's snapshot");
  dropSnapshot().then(function () {
    if (state.source === "snapshot") {
      probeData = null;
      return applyProbeResult(null, "bundled", false);
    }
    return null;
  });
});

// Every completed navigation gets a fresh write, which covers normal browsing,
// reloads, and back/forward restores. The bootstrap script also re-reads the
// value on the "storage" event, so a tab that is already open when the probe
// finishes is corrected without a reload.
browser.tabs.onUpdated.addListener(function (tabId, changeInfo) {
  if (changeInfo.status === "complete" || changeInfo.status === "loading") {
    writeLocalToTab(tabId);
  }
});

// A late write catches frames that attached after the load event.
if (browser.webRequest && browser.webRequest.onCompleted) {
  browser.webRequest.onCompleted.addListener(function (details) {
    if (details.type === "main_frame" && typeof details.tabId === "number" && details.tabId >= 0) {
      writeLocalToTab(details.tabId);
    }
  }, { urls: ["<all_urls>"] });
}

startup();
