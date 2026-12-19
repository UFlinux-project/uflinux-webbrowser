"use strict";

const byId = id => document.getElementById(id);
const modes = ["adaptive", "strict", "unrestricted"];
let origin = "", tabId, state, quality;


function choices(select, keys) {
  select.replaceChildren(...keys.map(k => new Option(tr(k), k)));
}
function row(parent, label, options, value, change, note = "") {
  const item = document.createElement("label");
  item.className = "row";
  const name = document.createElement("span");
  name.textContent = label;
  const status = document.createElement("small");
  status.textContent = note;
  const select = document.createElement("select");
  choices(select, options);
  select.value = value;
  select.onchange = () => run(() => change(select.value));
  item.append(name, status, select);
  parent.append(item);
}

function siteMode(site, mode) {
  return send("site-mode", {origin: site, mode: mode === "inherit" ? "" : mode});
}
function send(type, fields = {}) {
  return browser.runtime.sendMessage({type, ...fields});
}
function save(overrides) {
  return send("save-prefs", {mode: byId("mode").value, overrides});
}
function render() {
  const s = state;
  const detected = ["native", "snapshot"].includes(s.source);
  byId("source").className = detected ? "ok" : "";
  byId("source").textContent = tr(s.source) + (s.probedAt ?
    " · " + new Date(s.probedAt * 1000).toLocaleString() : "");
  byId("devices").textContent = s.devices.map(d =>
    [d.kind.toUpperCase(), d.driver, d.pci || d.node].join(" · ")).join(" / ");
  if (s.error && s.source !== "skipped") {
    /* The host's own words are a protocol string, not a message: a vaInitialize
     * status, or "probe failed", or the name of a node that would not open. Shown
     * verbatim it is untranslated by construction and reads as gibberish to anyone
     * who has not read the C, so it goes to the console for the person who has, and
     * it is already in the copied report; the page says the one thing that is true
     * whatever the host happened to say. */
    console.warn("codec-filter: host reported:", s.error);
    byId("status").textContent = tr("probeError");
  }
  byId("mode").value = s.mode;
  byId("site-mode").value = s.siteMode || "inherit";
  byId("current").hidden = !origin;
  byId("site").textContent = origin;
  const active = s.site.relaxed[origin]?.families || [];
  const allowed = s.site.allowAll ? tr("all") :
    [...new Set([...s.site.allow, ...active])].join(", ") || tr("noneAllowed");
  byId("effective").textContent = tr("active") + " · " + allowed;
  byId("quality").textContent = tr("playback") + " · " + (quality ?
    quality.width + " × " + quality.height + " · " + quality.dropped + "/" +
    quality.total + " " + tr("dropped") : tr("idle"));

  byId("families").replaceChildren();
  for (const {family, allow_without_hardware} of s.families) {
    const current = s.overrides[family];
    const label = {h264:"H.264", av01:"AV1", hevc:"HEVC", theora:"Theora"}[family] ||
      family.toUpperCase();
    const status = s.codecs[family] ? "hardware" :
      allow_without_hardware || active.includes(family) ? "software" : detected ? "missing" : "unknown";
    row(byId("families"), label, ["auto", "yes", "no"],
      current === undefined ? "auto" : current ? "yes" : "no", value => {
        const overrides = {...s.overrides};
        if (value === "auto") delete overrides[family];
        else overrides[family] = value === "yes";
        return save(overrides);
      }, tr(status));
  }
  byId("exceptions").replaceChildren();
  const sites = new Set([...Object.keys(s.sites), ...Object.keys(s.relax)]);
  for (const site of sites) {
    row(byId("exceptions"), site, ["inherit", ...modes], s.sites[site] || "inherit",
      mode => siteMode(site, mode), s.relax[site]?.families.join(", "));
  }
  /* Its own message, not the one that means "no codec is allowed": this is the list
   * of sites that have a rule of their own, and an empty one of those is the normal,
   * healthy state. Reusing the other label here told the user that nothing may play,
   * under a heading about site rules, on a browser filtering nothing per site. */
  if (!sites.size) byId("exceptions").textContent = tr("noSites");
  byId("limits").textContent = s.devices.flatMap(d => (d.profiles || []).map(p => {
    const depths = [8, 10, 12].filter(n => p.depths & (1 << n)).join("/");
    return [d.driver, p.family, p.id === undefined ? "" : "P" + p.id, depths ? depths + " bit" : "",
      p.width && p.height ? p.width + " × " + p.height : tr("unknown")].filter(Boolean).join(" · ");
  })).join("\n") || tr("unknown");
}
async function run(action) {
  byId("status").textContent = "";
  try {
    if (action) await action();
    const result = await send("get-state", {origin});
    if (!result?.ok) throw new Error(tr("failed"));
    state = result.state;
    render();
  } catch (error) {
    byId("status").textContent = error.message;
  }
}
choices(byId("mode"), modes);
choices(byId("site-mode"), ["inherit", ...modes]);
byId("mode").onchange = () => run(() => save(state.overrides));
byId("site-mode").onchange = () => run(() => siteMode(origin, byId("site-mode").value));
byId("retry").onclick = async () => {
  byId("retry").disabled = true;
  await run(() => send("re-probe"));
  byId("retry").disabled = false;
};
byId("open").onclick = () => browser.runtime.openOptionsPage();
byId("reset").onclick = () => run(() => save({}));
byId("clear").onclick = () => run(() => send("clear-relaxations"));
byId("copy").onclick = async () => {
  try {
    const {source, probedAt, devices, codecs, mode, error} = state;
    await navigator.clipboard.writeText(JSON.stringify({
      version: browser.runtime.getManifest().version, source, probedAt, devices, codecs, mode, error, quality, playbackTest
    }, null, 2));
    byId("status").textContent = tr("copied");
  } catch (e) { byId("status").textContent = e.message; }
};
browser.storage.onChanged.addListener(changes => {
  if (changes.probeCache) run();
});
initializeTranslations(byId("display-locale")).catch(() => {
  document.documentElement.lang = browser.i18n.getUILanguage();
}).then(() => {
  document.title = tr("diagnostics");
  document.querySelectorAll("[data-text]").forEach(el => { el.textContent = tr(el.dataset.text); });
  run(async () => {
    const [tab] = await browser.tabs.query({active:true, currentWindow:true});
    if (tab && /^https?:/.test(tab.url)) {
      origin = new URL(tab.url).origin;
      tabId = tab.id;
      quality = await browser.tabs.sendMessage(tabId, {type:"playback-quality"}, {frameId:0}).catch(() => null);
    } else {
      byId("advanced").open = true;
      byId("open").hidden = true;
    }
  });
});

// Exercise the browser decoder independently of the DRM device scan.
// Power efficiency is an estimate. Only playback and frame counters are observed.
let playbackTest;
byId("test").onclick = async () => {
  const button = byId("test");
  const player = byId("sample");
  const h264 = !!state.codecs.h264;
  const codec = h264 ? "H.264" : "VP8";
  const video = h264 ?
    {contentType:'video/mp4; codecs="avc1.64000c"', width:320, height:180, bitrate:200000, framerate:24} :
    {contentType:'video/webm; codecs="vp8"', width:160, height:90, bitrate:100000, framerate:15};
  button.disabled = true;
  player.hidden = false;
  byId("result").textContent = "";
  let timer;
  try {
    const prediction = await navigator.mediaCapabilities?.decodingInfo({type:"file", video}).catch(() => null);
    player.src = h264 ? "check.mp4" : "check.webm";
    await new Promise((resolve, reject) => {
      timer = setTimeout(reject, 15000);
      player.onended = resolve;
      player.onerror = reject;
      player.play().catch(reject);
    });
    const q = player.getVideoPlaybackQuality();
    if (q.totalVideoFrames <= q.droppedVideoFrames) throw new Error();
    playbackTest = {codec, total:q.totalVideoFrames, dropped:q.droppedVideoFrames,
      powerEfficient:prediction?.powerEfficient};
    byId("result").textContent = [codec, playbackTest.dropped + "/" + playbackTest.total +
      " " + tr("dropped"), tr(prediction?.powerEfficient ? "efficient" : "standard")].join(" · ");
  } catch {
    playbackTest = {codec, failed:true};
    byId("result").textContent = codec + " · " + tr("unavailable");
  } finally {
    clearTimeout(timer);
    player.onended = player.onerror = null;
    player.pause();
    player.hidden = true;
    button.disabled = false;
  }
};
