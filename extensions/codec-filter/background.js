/*
 * UFLinux codec filter - background (MV2 persistent page).
 *
 * Responsibilities
 *   1. Ask the native host for this machine's hardware decode capabilities.
 *   2. Fall back to the bundled codecs.json when the host is absent or fails.
 *   3. Turn that into an effective allow-list, plus the options-page overrides
 *      and the "allow all codecs" escape hatch.
 *   4. Get the result into every tab's localStorage, which is where
 *      content/bootstrap.js reads it from synchronously at document_start.
 *
 * The main world cannot use browser.* APIs, so localStorage is the bridge: the
 * extension origin and the page origin differ, so the value is written with
 * tabs.executeScript in the MAIN world rather than through storage.sync.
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
var LOCAL_KEY = "uflinux.codecfilter.allow"; // Must match content/bootstrap.js.
var PROBE_CACHE = "probeCache";
var PREFS = "prefs";
/*
 * Long enough for the worst realistic probe, not for politeness. The host opens a
 * render node per GPU and tries every installed *_drv_video.so against it, and on a
 * cold start - disk cache empty, driver loading firmware - that is far slower than
 * it is later. Timing out is not harmless: it means "no probe data", which denies
 * every family that needs hardware, so the ceiling is set above what a slow machine
 * needs rather than below it. The probe runs at startup and on demand only, and the
 * bundled defaults cover the browser until it answers.
 */
var PROBE_TIMEOUT_MS = 15000;

// Families that are always fine to advertise regardless of hardware, read from
// codecs.json; kept here as a last-ditch constant in case even that fetch fails.
var ALWAYS_OK_FALLBACK = ["vp8", "theora"];

var lastProbe = null; // last successful native reply, reused when only prefs changed

function nowSeconds() {
  return Math.floor(Date.now() / 1000);
}

var state = {
  allow: null, // null => do not filter
  allowAll: false,
  probedAt: 0,
  source: "none", // "native" | "bundled" | "none"
  devices: [],
  codecs: {},
  error: "",
  families: [], // the codecs.json catalogue, for the options page
  overrides: {} // the user's per-family overrides, for the options page
};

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

function readPrefs() {
  return browser.storage.local.get(PREFS).then(function (stored) {
    var prefs = (stored && stored[PREFS]) || {};
    return {
      allowAll: prefs.allowAll === true,
      overrides: (prefs.overrides && typeof prefs.overrides === "object") ? prefs.overrides : {}
    };
  }, function () {
    return { allowAll: false, overrides: {} };
  });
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

function publishToLocal() {
  var payload = {
    allow: state.allow,
    allowAll: state.allowAll,
    probedAt: state.probedAt,
    source: state.source
  };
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
 * per-world, so the write is visible to content/bootstrap.js in the page's
 * main world. One self-contained statement, no identifiers to collide with.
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

// ---------------------------------------------------------------------- refresh

var inFlight = null;

function refresh(options) {
  var opts = options || {};
  // Startup, install and the first navigation can all land in the same tick;
  // one probe per tick is enough.
  if (inFlight && !opts.force) {
    return inFlight;
  }
  inFlight = runRefresh(opts).then(function (value) {
    inFlight = null;
    return value;
  }, function (err) {
    inFlight = null;
    log("refresh failed:", err && err.message);
    throw err;
  });
  return inFlight;
}

function runRefresh(options) {
  var opts = options;
  return Promise.all([
    loadCatalogue().catch(function (err) {
      log("bundled catalogue unavailable:", err && err.message);
      return null;
    }),
    opts.skipProbe ? Promise.resolve(lastProbe) : probeHost().catch(function (err) {
      log("native probe failed:", err && err.message);
      state.error = String((err && err.message) || err);
      return null;
    }),
    readPrefs()
  ]).then(function (results) {
    var catalogue = results[0];
    var probe = results[1];
    var prefs = results[2];

    state.allowAll = prefs.allowAll === true;

    if (!catalogue) {
      // No catalogue: fall back to the built-in minimum so pages still work.
      state.source = "none";
      state.allow = state.allowAll ? null : ALWAYS_OK_FALLBACK.concat(["h264", "vp9.0", "vp9.2"]);
      state.families = [];
      state.devices = probe && Array.isArray(probe.devices) ? probe.devices : [];
      state.probedAt = probe && probe.probed_at ? probe.probed_at : nowSeconds();
      return publishToLocal();
    }

    state.families = catalogue.families;
    state.overrides = prefs.overrides;
    state.probedAt = (probe && probe.probed_at) || nowSeconds();
    state.devices = probe && Array.isArray(probe.devices) ? probe.devices : [];
    state.codecs = probe && probe.codecs ? probe.codecs : {};
    state.source = probe ? "native" : "bundled";
    if (probe) {
      lastProbe = probe;
      state.error = "";
    } else if (!opts.skipProbe) {
      // A missing host is normal (it is optional), but say so in the UI.
      state.error = state.error || "native host unavailable";
    }

    state.allow = state.allowAll ? null : computeEffective(catalogue, probe, prefs);
    return publishToLocal();
  });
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
    return refresh({ force: true }).then(function () {
      return { ok: true, allow: state.allow, source: state.source, error: state.error };
    });
  }

  if (type === "save-prefs") {
    var prefs = {
      allowAll: message.allowAll === true,
      overrides: message.overrides || {}
    };
    return browser.storage.local.set(makeEntry(PREFS, prefs)).then(function () {
      // force: the new prefs must be re-read even if a refresh is in flight.
      return refresh({ force: true, skipProbe: message.keepProbe === true });
    }).then(function () {
      return { ok: true, allow: state.allow, allowAll: state.allowAll };
    });
  }

  return Promise.resolve({ ok: false, error: "unknown message" });
}

// --------------------------------------------------------------------- wiring

browser.runtime.onMessage.addListener(onMessage);

browser.runtime.onStartup.addListener(function () {
  refresh({});
});
browser.runtime.onInstalled.addListener(function () {
  refresh({});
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

refresh({});
