"use strict";
// Model a first page, without storage events from its own writes.
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const assert = require("node:assert/strict");
const events = {};
let cached = JSON.stringify({relaxed: {"https://old.example": {}}});
let push;
class Event {
  constructor(type, options) { this.type = type; Object.assign(this, options); }
}
const window = {
  MediaSource: { isTypeSupported: () => true },
  navigator: {mediaCapabilities: {decodingInfo: async () => ({supported:true})}},
  location: {origin:"https://site.example"},
  addEventListener(name, fn) { (events[name] ||= []).push(fn); },
  dispatchEvent(event) { for (const fn of events[event.type] || []) fn(event); },
  localStorage: {
    getItem: () => cached, removeItem: () => { cached = null; },
    setItem(key, value) { cached = value; }
  }
};
const runtime = {
  connect: () => ({onMessage: {addListener(fn) { push = fn; }}}),
  onMessage: {addListener() {}}
};
/* One sandbox for all of them, and constants.js first, as the manifest lists it: the
 * bootstrap and the relay read the contract it defines, and a fresh sandbox per
 * vm.runInNewContext call would give each script its own copy of "the world" instead of
 * the one world they share through `window` and the contract. */
const sandbox = { window, Event, CustomEvent: Event, browser: { runtime } };
vm.runInNewContext(fs.readFileSync(path.join(__dirname, "../constants.js"), "utf8"), sandbox);
for (const name of ["bootstrap", "mediacapabilities", "fallback-relay"]) {
  vm.runInNewContext(
    fs.readFileSync(path.join(__dirname, "../content", name + ".js"), "utf8"), sandbox);
}
const allowed = codec => window.MediaSource.isTypeSupported('video/mp4; codecs="' + codec + '"');
assert.equal(cached, null, "remove legacy multi-site state");
assert(allowed("vp9"));
const cfg = { version:2, mode:"adaptive", allow:["h264","hevc","vp9.3","av01"],
  limits:{
    h264:[{id:100,width:1920,height:1080}],
    hevc:[{id:1}], av01:[{id:0,depths:256}]
  }};
push(cfg);
assert(!allowed("vp09.00.10.08"));
assert(allowed("vp09.03.10.10"));
assert(allowed("avc1.64000c"));
assert(!allowed("avc1.6e001f"));
assert(allowed("hvc1.1.6.L93.B0"));
assert(!allowed("hvc1.2.4.L120.B0"));
assert(allowed("av01.0.08M.08"));
assert(!allowed("av01.0.08M.10"));
assert(!allowed("av01.1.08M.08"));
const decode = width => window.navigator.mediaCapabilities.decodingInfo({
  video:{width, height:1080, contentType:'video/mp4; codecs="avc1.64000c"'}
});
(async () => {
  assert((await decode(1920)).supported);
  assert(!(await decode(3840)).supported);
  window.localStorage.setItem = () => { throw new Error("storage disabled"); };
  push({...cfg, allow:[], blocked:["h264"], relaxed:{
    [window.location.origin]: {families:["h264"], until:Date.now()/1000+60}
  }});
  assert(!allowed("avc1.64000c"));
  assert(!allowed("vp8"));
  push({...cfg, mode:"unrestricted", allowAll:true});
  assert(allowed("avc1.6e001f"));
  console.log("ok: live frame, overrides, storage denial, profiles, depths and sizes");
})().catch(error => { console.error(error); process.exitCode = 1; });
