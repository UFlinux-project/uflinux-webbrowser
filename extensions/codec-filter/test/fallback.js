/*
 * UFLinux codec filter - what the software fallback actually decides.
 *
 * content/playback.js runs in a page, so it cannot be exercised from a checkout any
 * other way than this: load it into a vm with a window and a document that answer to
 * a script, fire media events at it, and count what it does.
 *
 * What is pinned down here is mostly the *negatives*. Widening a codec list is easy
 * to get right; knowing when not to is the part that decides whether the feature is
 * felt as "sites that used to fail now work" or as "this browser reloads pages on a
 * whim". So every case that must not act is a check: a throttled background tab, a
 * network error, a DRM session, a preview the site keeps off-screen, a rebuffer. And
 * because a fallback that repeats is a retry loop, acting at most once per element
 * and asking for at most one reload is checked too.
 *
 * Run with `make check-fallback`, or node test/fallback.js from this directory.
 */
const fs = require("fs");
const path = require("path");
const vm = require("vm");

const DIR = __dirname.replace(/\/test$/, "");
const SRC = fs.readFileSync(path.join(DIR, "content", "playback.js"), "utf8");
const CONTRACT_SRC = fs.readFileSync(path.join(DIR, "constants.js"), "utf8");

/* The storage key and the message channel are the shipped ones, read out of the file the
 * scripts themselves read them from: a test that repeats a constant checks its own copy
 * rather than the thing users run. */
const CONTRACT_BOX = {};
CONTRACT_BOX.globalThis = CONTRACT_BOX;
vm.runInNewContext(CONTRACT_SRC, CONTRACT_BOX);
const CONTRACT = CONTRACT_BOX.__uflinuxCodecFilterContract;
const KEY = CONTRACT.storageKey;
const ORIGIN = "https://www.youtube.com";
const CHANNEL = CONTRACT.channel;

function video(o) {
  const overrides = o || {};
  const base = {
    nodeName: "VIDEO",
    isConnected: true,
    paused: false,
    ended: false,
    seeking: false,
    readyState: 4,
    error: null,
    mediaKeys: null,
    videoWidth: 1920,
    videoHeight: 1080,
    duration: 300,
    currentTime: 12,
    frames: 100,
    buffered: { length: 1, start: () => 0, end: () => 99999 },
    getClientRects: () => [{}]
  };
  const element = Object.assign({}, base, overrides);
  element.getVideoPlaybackQuality = () => ({ totalVideoFrames: element.frames });
  return element;
}

function load(opts) {
  const o = opts || {};
  const env = {
    posted: [],
    publishes: 0,
    listeners: {},
    store: Object.assign({}, o.store)
  };

  const win = {
    location: { origin: ORIGIN },
    addEventListener: () => {},
    dispatchEvent: () => true,
    postMessage: (message) => { env.posted.push(message); },
    localStorage: {
      getItem: (key) => (key in env.store ? env.store[key] : null),
      setItem: (key, value) => { env.store[key] = String(value); }
    },
    __uflinuxCodecFilterMode: o.mode === undefined ? "adaptive" : o.mode,
    __uflinuxCodecFilterRelaxed: o.relaxed || [],
    __uflinuxCodecFilterPublish: () => { env.publishes++; },
    __uflinuxCodecFilterUtil: {
      hiddenFamilies: () => (o.hidden || []).slice(),
      starvedContainers: () => (o.starved || []).slice(),
      allowedAnyFamily: () => o.allowedAny === true
    }
  };

  const doc = {
    removeEventListener() {},
    hidden: o.docHidden === true,
    addEventListener: (type, fn) => {
      (env.listeners[type] = env.listeners[type] || []).push(fn);
    }
  };

  const sandbox = {
    window: win,
    document: doc,
    console: { log: () => {} },
    setInterval: () => 1,
    clearInterval: () => {},
    setTimeout: () => 1,
    clearTimeout: () => {},
    Date: Date,
    JSON: JSON,
    Math: Math,
    Object: Object,
    Array: Array,
    String: String,
    Number: Number,
    Boolean: Boolean,
    Error: Error,
    RegExp: RegExp,
    isNaN: isNaN,
    Promise: Promise
  };
  sandbox.globalThis = sandbox;
  vm.createContext(sandbox);
  /* The contract before the monitor, in the order the manifest lists them for this
   * world; without it the monitor refuses to patch anything, which is the point. */
  vm.runInContext(CONTRACT_SRC, sandbox);
  vm.runInContext(SRC, sandbox);

  env.win = win;
  env.tick = () => win.__uflinuxCodecFilterTick();
  env.fire = (type, target) => {
    (env.listeners[type] || []).forEach((fn) => fn({ type: type, target: target }));
  };
  env.posts = (type) => env.posted.filter((m) => m.type === type);
  env.config = () => (env.store[KEY] ? JSON.parse(env.store[KEY]) : null);
  env.relaxed = () => {
    const cfg = env.config();
    const entry = cfg && cfg.relaxed && cfg.relaxed[ORIGIN];
    return entry ? entry.families : null;
  };
  return env;
}

let failures = 0;
function check(label, ok, detail) {
  console.log((ok ? "ok   " : "FAIL ") + label +
    (ok || !detail ? "" : " -> " + JSON.stringify(detail)));
  if (!ok) failures++;
}

function mustNotAct(label, videoOverrides, loadOverrides) {
  const e = load(Object.assign({ hidden: ["av01"] }, loadOverrides || {}));
  const element = video(Object.assign({ frames: 100 }, videoOverrides || {}));
  e.fire("play", element);
  for (let i = 0; i < 8; i++) e.tick();
  check(label, e.posts("fallback").length === 0 && e.posts("reload").length === 0,
    { posts: e.posted, publishes: e.publishes });
}

// 1. A mode that is not adaptive installs nothing at all, so "strict" and
//    "unrestricted" keep exactly the behaviour they had before this existed.
["strict", "unrestricted"].forEach((mode) => {
  const e = load({ mode: mode, hidden: ["av01"], starved: ["video/mp4"] });
  check(mode + " mode installs no playback monitor",
    Object.keys(e.listeners).length === 0);
});

// 2. Nothing hidden means nothing to give back, so a failure is not ours.
let e = load({ hidden: [] });
e.fire("error", video({ error: { code: 4 } }));
check("a failure with no hidden codec is left alone",
  e.posted.length === 0 && e.publishes === 0, e.posted);

// 3. A decode error with a candidate widens, republishes, and reports.
e = load({ hidden: ["av01"] });
const failing = video({ error: { code: 3 } });
e.fire("error", failing);
check("a decode error gives back the codec Firefox approved",
  Array.isArray(e.relaxed()) && e.relaxed().indexOf("av01") !== -1, e.config());
check("the widened list is published to this document at once", e.publishes === 1);
check("the background is asked to remember it",
  e.posts("fallback").length === 1 && e.posts("fallback")[0].families[0] === "av01" &&
    e.posts("fallback")[0].channel === CHANNEL, e.posted);
check("a fallback carries an expiry",
  e.config().relaxed[ORIGIN].until > Math.floor(Date.now() / 1000), e.config());
check("an error does not reload on the spot", e.posts("reload").length === 0);

// 4. A widening must not repeat itself on the same element.
e.fire("error", failing);
e.fire("error", failing);
check("one element is widened once", e.posts("fallback").length === 1, e.posted);

// 5. Still broken after the grace period: one reload, never a second.
for (let i = 0; i < 5; i++) e.tick();
check("a player still broken after the grace period is reloaded once",
  e.posts("reload").length === 1, e.posted);
for (let i = 0; i < 20; i++) e.tick();
check("and never a second time", e.posts("reload").length === 1, e.posted);

// 6. A player that starts presenting again is left alone.
e = load({ hidden: ["av01"] });
const recovered = video({ error: { code: 4 } });
e.fire("error", recovered);
recovered.error = null;
for (let i = 0; i < 10; i++) {
  recovered.frames += 5;
  e.tick();
}
check("a player that recovers is not reloaded", e.posts("reload").length === 0, e.posted);

// 7. A page told "no" to everything it asked about is caught with no media element
//    at all - but only after it has finished asking.
e = load({ hidden: ["av01"], starved: ["video/mp4"] });
e.tick();
e.tick();
check("the container check waits for the page to finish asking",
  e.posts("fallback").length === 0, e.posted);
e.tick();
check("a page denied every codec it asked about gets one back",
  e.posts("fallback").length === 1, e.posted);
check("and is reloaded straight away, since there is no player to wait on",
  e.posts("reload").length === 1, e.posted);

e = load({ hidden: ["av01"], starved: ["video/mp4"], allowedAny: true });
for (let i = 0; i < 8; i++) e.tick();
check("a page that was told yes to something is not assumed broken",
  e.posts("fallback").length === 0, e.posted);

// 8. Frame starvation needs two whole seconds of it, not one.
e = load({ hidden: ["av01"] });
const starved = video({ frames: 100 });
e.fire("play", starved);
e.tick();
e.tick();
check("one second without a presented frame is not a codec failure",
  e.posts("fallback").length === 0, e.posted);
e.tick();
check("two seconds of it with data buffered is", e.posts("fallback").length === 1, e.posted);

// 9. The look-alikes. Each of these produces the same symptoms and is not a codec
//    problem, and acting on any of them is a page reloading for no visible reason.
mustNotAct("a hidden document is throttled, not broken", {}, { docHidden: true });
mustNotAct("a network error is not a codec verdict", { error: { code: 2 } });
mustNotAct("an aborted load is the site changing src", { error: { code: 1 } });
mustNotAct("a DRM session fails for its own reasons", { mediaKeys: {} });
mustNotAct("a preview the site keeps off-screen is left alone",
  { getClientRects: () => [] });
mustNotAct("an element with no video size is not a video failure",
  { videoWidth: 0, videoHeight: 0 });
mustNotAct("an empty buffer is a rebuffer", { buffered: { length: 0, start: () => 0, end: () => 0 } });
mustNotAct("a paused element is not starving", { paused: true });
mustNotAct("an element still looking for metadata is not starving", { readyState: 1 });

// 10. A codec this origin already has back is not offered a second time, and a
//     failure the site caused itself is not a codec failure.
e = load({ hidden: ["av01"], relaxed: ["av01"] });
e.fire("error", video({ error: { code: 4 } }));
check("a codec already given back is not offered again",
  e.posts("fallback").length === 0, e.posted);

e = load({ hidden: ["av01"] });
e.fire("error", { nodeName: "IMG", error: { code: 4 } });
check("a failing image is not a codec failure", e.posts("fallback").length === 0);

// 11. The write is a read-modify-write of the background's payload: the allow-list
//     that was already there has to survive it, or widening would also drop the
//     probe's answer for the rest of the document's life.
e = load({
  hidden: ["hevc"],
  store: { [KEY]: JSON.stringify({ allow: ["h264", "vp8"], allowAll: false, source: "native", probedAt: 1 }) }
});
e.fire("error", video({ error: { code: 3 } }));
const merged = e.config();
check("widening keeps the allow-list it found",
  merged && Array.isArray(merged.allow) && merged.allow.join(",") === "h264,vp8", merged);
check("and adds the fallback beside it",
  merged && merged.relaxed[ORIGIN].families.join(",") === "hevc", merged);

console.log(failures === 0 ? "\nall harness checks passed"
  : "\n" + failures + " harness check(s) failed");
process.exit(failures === 0 ? 0 : 1);
