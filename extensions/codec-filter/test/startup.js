/*
 * UFLinux codec filter - what a session start actually does.
 *
 * background.js has no runtime that can be run here, so this loads it into a vm
 * context with the WebExtension APIs stubbed and counts the calls. What is pinned
 * down is the number of times the host is spawned and codecs.json is read, because
 * both used to happen three times per start: the script's own body, runtime.onStartup
 * and runtime.onInstalled each ran the whole startup path, and each re-fetched the
 * catalogue. A probe is a forked process that opens every DRM node, so "three" is not
 * free, and on an add-on update the coalescing that hid it did not even apply.
 *
 * Everything else here is the part a stub can prove: the order the answers are
 * published in (a snapshot from the last session has to reach the tabs before the
 * probe answers, or the point of keeping one is lost), and that every failure path
 * still produces an allow-list and an explanation rather than silence.
 *
 * Run with `make check-startup`, or node test/startup.js from this directory.
 */
const fs = require("fs");
const path = require("path");
const vm = require("vm");

const DIR = __dirname.replace(/\/test$/, "");
/* Loaded first, in the same context, in the order the manifest lists the worker's
 * scripts: background.js reads the shared contract at load and refuses to run without
 * it, so a harness that skipped the file would be testing the refusal. */
const CONTRACT = fs.readFileSync(path.join(DIR, "constants.js"), "utf8");
const SRC = fs.readFileSync(path.join(DIR, "background.js"), "utf8");
const CATALOGUE = JSON.parse(fs.readFileSync(path.join(DIR, "codecs.json"), "utf8"));

const NOW = Math.floor(Date.now() / 1000);
const PROBE_OK = {
  devices: [{ driver: "i965", node: "/dev/dri/renderD128" }],
  codecs: { h264: true, vp8: true, "vp9.0": true, av01: true },
  probed_at: NOW
};
const PROBE_FAIL = { devices: [], codecs: {}, probed_at: NOW, error: "no DRM render node" };
const SNAPSHOT = { probed_at: NOW, devices: [{ driver: "i965" }], codecs: { h264: true, hevc: true } };

function load(opts) {
  const o = opts || {};
  const env = {
    native: 0,
    catalogueFetches: 0,
    writes: [],
    reloads: [],
    badge: "",
    onStartupListeners: 0,
    storage: Object.assign({}, o.storage),
    messageListeners: [],
    installedListeners: []
  };

  const browser = {
    storage: {
      local: {
        get: function (keys) {
          const out = {};
          for (const k of [].concat(keys)) {
            if (k in env.storage) out[k] = env.storage[k];
          }
          return Promise.resolve(out);
        },
        set: function (obj) { Object.assign(env.storage, obj); return Promise.resolve(); },
        remove: function (key) { delete env.storage[key]; return Promise.resolve(); }
      }
    },
    runtime: {
      onConnect: { addListener(connect) {
        ["https://www.youtube.com/watch", "https://example.com/"].forEach((url, i) => {
          connect({ name: "codec-config", sender: { url }, onDisconnect: { addListener() {} },
            postMessage(payload) { env.writes.push({ tab: i + 1, payload }); } });
        });
      } },
      getURL: (p) => "moz-extension://x/" + p,
      sendNativeMessage: function (host, request) {
        env.request = request;
        env.nativeHost = host;
        env.native++;
        return o.probeFails ? Promise.reject(new Error("Application not found"))
          : Promise.resolve(o.reply === undefined ? PROBE_OK : o.reply);
      },
      onMessage: { addListener: (f) => env.messageListeners.push(f) },
      onStartup: { addListener: () => { env.onStartupListeners++; } },
      onInstalled: { addListener: (f) => env.installedListeners.push(f) }
    },
    tabs: {
      reload: function (tabId) {
        env.reloads.push(tabId);
        return Promise.resolve();
      },
      onUpdated: { addListener: () => {} },
      onRemoved: { addListener: () => {} }
    },
    browserAction: {
      setBadgeText: (details) => { env.badge = details.text; },
      setBadgeBackgroundColor: () => {},
      setTitle: () => {}
    },
    webRequest: { onCompleted: { addListener: () => {} } }
  };

  const sandbox = {
    browser: browser,
    console: { log: (...a) => { if (process.env.VERBOSE) console.log(...a); } },
    setTimeout: setTimeout,
    clearTimeout: clearTimeout,
    URL,
    Date: Date,
    JSON: JSON,
    Promise: Promise,
    Math: Math,
    Array: Array,
    Object: Object,
    Number: Number,
    String: String,
    Error: Error,
    isNaN: isNaN,
    fetch: function () {
      env.catalogueFetches++;
      return Promise.resolve({
        ok: true,
        json: () => Promise.resolve(o.catalogueGone ? { nope: 1 } : CATALOGUE)
      });
    }
  };
  sandbox.globalThis = sandbox;
  vm.createContext(sandbox);
  vm.runInContext(CONTRACT, sandbox);
  vm.runInContext(SRC, sandbox);
  env.browser = browser;
  return env;
}

async function settle() {
  for (let i = 0; i < 40; i++) {
    await new Promise((r) => setImmediate(r));
  }
}

let failures = 0;
function check(label, ok, detail) {
  console.log((ok ? "ok   " : "FAIL ") + label + (ok || !detail ? "" : " -> " + JSON.stringify(detail)));
  if (!ok) failures++;
}
function allowOf(env, index) {
  const w = env.writes[index === undefined ? env.writes.length - 1 : index];
  return w ? w.payload.allow : null;
}
function stateOf(env) {
  return env.messageListeners[0]({ type: "get-state" }).then((r) => r.state);
}

(async function () {
  // 1. Fresh profile: one probe, one catalogue read, defaults published.
  let e = load({});
  await settle();
  check("fresh start probes exactly once", e.native === 1, e.native);
  check("fresh start reads codecs.json exactly once", e.catalogueFetches === 1, e.catalogueFetches);
  check("fresh start does not listen for onStartup", e.onStartupListeners === 0);
  check("fresh start writes the allow-list to every open tab", e.writes.length === 2, e.writes.length);
  const st = await stateOf(e);
  check("fresh start reports source native", st.source === "native", st.source);
  check("snapshot persisted for the next session", !!e.storage.snapshot, Object.keys(e.storage));

  // 2. Snapshot present: published before the probe answers, and no second probe.
  e = load({ storage: { snapshot: SNAPSHOT } });
  await settle();
  const snapshotWrite = allowOf(e, 0);
  check("snapshot answer is the first thing published",
    !!snapshotWrite && snapshotWrite.indexOf("hevc") !== -1 && snapshotWrite.indexOf("av01") === -1,
    snapshotWrite);
  check("snapshot start still probes exactly once", e.native === 1, e.native);
  const after = allowOf(e);
  check("probe answer replaces the snapshot answer",
    !!after && after.indexOf("av01") !== -1 && after.indexOf("hevc") === -1, after);

  const keyed = {...SNAPSHOT, fingerprint:"abc"};
  e = load({storage:{snapshot:keyed}, reply:{unchanged:true}});
  await settle();
  check("matching device fingerprint reuses snapshot without duplicate frame writes",
    e.request === "cache:abc" && e.writes.length === 2 && e.storage.snapshot.probed_at === keyed.probed_at);
  await e.messageListeners[0]({type:"re-probe"});
  check("manual detection bypasses fingerprint cache", e.request.probe === true);
  e = load({storage:{snapshot:keyed}, reply:{...PROBE_FAIL, fingerprint:"def"}});
  await settle();
  check("a changed device invalidates stale results even if the new scan fails",
    !e.storage.snapshot && (await stateOf(e)).source === "bundled");

  // 3. allow-all on: no probe at all, and the reason is reported rather than hidden.
  e = load({ storage: { prefs: { allowAll: true, overrides: {} } } });
  await settle();
  check("allow-all does not probe", e.native === 0, e.native);
  const skipped = await stateOf(e);
  check("allow-all reports source skipped", skipped.source === "skipped", skipped.source);
  check("allow-all reports why", /allow/.test(skipped.error), skipped.error);
  check("allow-all filters nothing", skipped.allow === null, skipped.allow);
  await e.messageListeners[0]({ type: "save-prefs", allowAll: false, overrides: {} });
  await settle();
  check("turning allow-all off starts the probe", e.native === 1, e.native);
  const afterAllowAll = await stateOf(e);
  check("and the list is computed afterwards",
    !!afterAllowAll.allow && afterAllowAll.allow.length > 0 && afterAllowAll.source === "native",
    { source: afterAllowAll.source, allow: afterAllowAll.allow });

  // 4. Host missing: bundled defaults, and the failure is visible.
  e = load({ probeFails: true });
  await settle();
  const failed = await stateOf(e);
  check("a missing host still probes once", e.native === 1, e.native);
  check("a missing host falls back to the catalogue defaults",
    !!failed.allow && failed.allow.indexOf("av01") === -1 && failed.allow.indexOf("h264") !== -1, failed.allow);
  check("a missing host is reported", /Application not found/.test(failed.error), failed.error);

  // 5. Host missing but a snapshot exists: keep the answer, say the probe failed.
  e = load({ storage: { snapshot: SNAPSHOT }, reply: PROBE_FAIL });
  await settle();
  const kept = await stateOf(e);
  check("a failed probe keeps the snapshot's answer",
    !!kept.allow && kept.allow.indexOf("hevc") !== -1, kept.allow);
  check("and reports this session's failure", /probe failed this session/.test(kept.error), kept.error);

  // 6. Add-on update: no second probe, stale snapshot dropped.
  e = load({ storage: { snapshot: SNAPSHOT }, reply: PROBE_FAIL });
  await settle();
  e.installedListeners[0]({ reason: "update" });
  await settle();
  check("an update does not probe again", e.native === 1, e.native);
  const updated = await stateOf(e);
  check("an update drops a snapshot the new version cannot trust",
    !e.storage.snapshot && updated.source === "bundled" && updated.allow.indexOf("hevc") === -1,
    { snapshot: e.storage.snapshot, source: updated.source, allow: updated.allow });

  // 7. Explicit re-probe: exactly one more probe.
  e = load({});
  await settle();
  await e.messageListeners[0]({ type: "re-probe" });
  await settle();
  check("re-probe spawns exactly one more probe", e.native === 2, e.native);

  // 8. A broken catalogue is fetched once, not once per save.
  e = load({ catalogueGone: true });
  await settle();
  await e.messageListeners[0]({ type: "save-prefs", allowAll: false, overrides: { av01: true } });
  await settle();
  check("codecs.json is not re-fetched on save", e.catalogueFetches === 1, e.catalogueFetches);
  const broken = await stateOf(e);
  check("a broken catalogue still yields a list", broken.allow.length > 0 && broken.source === "none", broken.source);

  // 9. A page reports a codec it needs back. What has to be true: the family is
  //    validated against the catalogue, the decision is per origin, it reaches the
  //    tabs inside the same payload as the allow-list, and switching to strict takes
  //    it away again without forgetting it.
  e = load({});
  await settle();
  const yt = { tab: { id: 1 }, url: "https://www.youtube.com/watch" };
  const accepted = await e.messageListeners[0](
    { type: "playback-fallback", families: ["av01", "av99"], reason: "error" }, yt);
  await settle();
  check("a reported codec is accepted", accepted.accepted === true, accepted);
  check("a family the add-on does not know is dropped",
    accepted.families.join(",") === "av01", accepted.families);
  check("a fallback is stored for the next session",
    !!e.storage.relax && !!e.storage.relax["https://www.youtube.com"], e.storage.relax);
  const relaxedWrite = e.writes[e.writes.length - 1].payload;
  check("a fallback reaches the tabs with the allow-list",
    !!relaxedWrite.relaxed &&
      relaxedWrite.relaxed["https://www.youtube.com"].families[0] === "av01",
    relaxedWrite);
  check("the payload names the mode, so a page cannot guess it",
    relaxedWrite.mode === "adaptive", relaxedWrite.mode);
  check("the badge says software decoding is in use", e.badge === "SW", e.badge);
  const shown = await stateOf(e);
  check("the options page is told about it",
    !!shown.relax && !!shown.relax["https://www.youtube.com"] && shown.mode === "adaptive",
    { relax: shown.relax, mode: shown.mode });

  check("no other site receives this origin or its exceptions",
    !e.writes.some(w => w.tab === 2 && JSON.stringify(w.payload).includes("youtube.com")));
  check("only the affected frame receives a new configuration", e.writes.length === 3);
  const denied = load({storage: {prefs: {mode:"adaptive", overrides:{av01:false}},
    relax: e.storage.relax}});
  await settle();
  const overrideRefused = await denied.messageListeners[0](
    { type:"playback-fallback", families:["av01"] }, yt);
  check("Never allow wins over old and new exceptions", !overrideRefused.accepted &&
    !denied.writes[0].payload.relaxed[yt.url.split("/watch")[0]] &&
    denied.writes[0].payload.blocked.includes("av01"));
  await denied.messageListeners[0]({type:"site-mode", origin:"https://example.com", mode:"unrestricted"});
  check("site choice affects just one site", denied.writes.at(-1).tab === 2 &&
    denied.writes.at(-1).payload.allowAll && !denied.writes[0].payload.allowAll);

  // 10. The reload is the only part a user can notice, so it happens once.
  const first = await e.messageListeners[0]({ type: "playback-reload" }, yt);
  const second = await e.messageListeners[0]({ type: "playback-reload" }, yt);
  check("the tab is reloaded exactly once",
    first.reloaded === true && second.reloaded === false && e.reloads.length === 1,
    { reloads: e.reloads, first: first, second: second });
  const stranger = await e.messageListeners[0](
    { type: "playback-reload" }, { tab: { id: 2 }, url: "https://example.com/" });
  check("a tab whose site earned nothing is never reloaded",
    stranger.reloaded === false && e.reloads.length === 1, stranger);

  await e.messageListeners[0]({ type: "save-prefs", mode: "strict", allowAll: false, overrides: {} });
  await settle();
  const strictWrite = e.writes[e.writes.length - 1].payload;
  check("strict mode publishes no fallbacks",
    Object.keys(strictWrite.relaxed).length === 0, strictWrite.relaxed);
  check("strict mode clears the badge", e.badge === "", e.badge);
  const refused = await e.messageListeners[0](
    { type: "playback-fallback", families: ["hevc"], reason: "error" }, yt);
  check("strict mode refuses a reported failure",
    refused.accepted === false && refused.ignored === "mode", refused);
  check("and an old fallback is still stored, for if the mode comes back",
    !!e.storage.relax["https://www.youtube.com"], Object.keys(e.storage.relax));

  const cleared = await e.messageListeners[0]({ type: "clear-relaxations" });
  await settle();
  check("the options page can forget every fallback",
    cleared.ok === true && !e.storage.relax, Object.keys(e.storage));

  console.log(failures === 0 ? "\nall harness checks passed"
    : "\n" + failures + " harness check(s) failed");
  process.exit(failures === 0 ? 0 : 1);
})();
