/*
 * UFLinux codec filter - options / popup logic.
 * Vanilla DOM, no build step, no external assets. Talks to background.js only
 * through browser.runtime.sendMessage.
 */
"use strict";

(function () {
  var el = {
    status: document.getElementById("status"),
    effective: document.getElementById("effective"),
    source: document.getElementById("source"),
    families: document.getElementById("families"),
    devices: document.getElementById("devices"),
    relax: document.getElementById("relax"),
    modes: Array.prototype.slice.call(document.querySelectorAll("input[name=mode]")),
    clearRelax: document.getElementById("clear-relax"),
    reprobe: document.getElementById("reprobe"),
    probedAt: document.getElementById("probed-at"),
    resetOverrides: document.getElementById("reset-overrides")
  };

  var latest = null; // last state received from the background page
  var overrides = {}; // family -> true | false, absent = auto

  function selectedMode() {
    for (var i = 0; i < el.modes.length; i++) {
      if (el.modes[i].checked) {
        return el.modes[i].value;
      }
    }
    return "adaptive";
  }

  function relaxedFamilies() {
    var out = [];
    var relax = (latest && latest.relax) || {};
    for (var origin in relax) {
      if (!Object.prototype.hasOwnProperty.call(relax, origin)) {
        continue;
      }
      var families = (relax[origin] && relax[origin].families) || [];
      for (var i = 0; i < families.length; i++) {
        if (out.indexOf(families[i]) === -1) {
          out.push(families[i]);
        }
      }
    }
    return out;
  }

  function setStatus(text, isError) {
    el.status.textContent = text || "";
    el.status.className = isError ? "error" : "hint";
  }

  function text(node, value) {
    while (node.firstChild) {
      node.removeChild(node.firstChild);
    }
    node.appendChild(document.createTextNode(value));
  }

  function tag(label, className) {
    var span = document.createElement("span");
    span.className = "tag " + className;
    span.textContent = label;
    return span;
  }

  function row(labelText, className) {
    var span = tag(labelText, className);
    return span;
  }

  function formatWhen(unixSeconds) {
    if (!unixSeconds) {
      return "never";
    }
    var date = new Date(unixSeconds * 1000);
    if (isNaN(date.getTime())) {
      return "unknown";
    }
    return date.toLocaleString();
  }

  // ------------------------------------------------------------------ render

  function renderEffective() {
    if (!latest) {
      return;
    }
    if (latest.allowAll || latest.allow === null) {
      text(el.effective, "all codecs (filtering disabled)");
      return;
    }
    /* What a page is filtered with is the computed list plus whatever adaptive mode
     * has given back, so this line has to show both or it is not the answer to the
     * question the section asks. */
    var list = latest.allow.slice();
    var relaxed = relaxedFamilies();
    for (var i = 0; i < relaxed.length; i++) {
      if (list.indexOf(relaxed[i]) === -1) {
        list.push(relaxed[i]);
      }
    }
    text(el.effective, list.length ? list.sort().join(", ") : "none");
  }

  function renderRelax() {
    var relax = (latest && latest.relax) || {};
    var origins = Object.keys(relax).sort();
    while (el.relax.firstChild) {
      el.relax.removeChild(el.relax.firstChild);
    }
    if (!origins.length) {
      var none = document.createElement("p");
      none.className = "empty";
      none.textContent = latest && latest.mode === "strict"
        ? "Strict mode: no codec is ever given back."
        : "No site has needed a fallback.";
      el.relax.appendChild(none);
      return;
    }
    var list = document.createElement("ul");
    list.className = "relax";
    origins.forEach(function (origin) {
      var entry = relax[origin] || {};
      var item = document.createElement("li");
      var name = document.createElement("span");
      name.className = "mono";
      name.textContent = origin;
      item.appendChild(name);
      var bits = [];
      (entry.families || []).forEach(function (family) {
        bits.push(tag(family, "sw-on"));
      });
      var line = document.createElement("div");
      line.className = "hint mono";
      line.textContent = (entry.reason ? entry.reason + " · " : "") +
        "attempt " + (entry.attempts || 1) + " · until " + formatWhen(entry.until);
      var row = document.createElement("div");
      bits.push(line);
      bits.forEach(function (bit) {
        row.appendChild(bit);
      });
      item.appendChild(row);
      list.appendChild(item);
    });
    el.relax.appendChild(list);
  }

  function renderSource() {
    if (!latest) {
      return;
    }
    var message;
    if (latest.source === "native") {
      message = "Live probe from uflinux_codec_filter_host";
    } else if (latest.source === "snapshot") {
      /* The host has not answered *this* session, or tried and failed: what is being
       * filtered with is the last answer this machine gave, from the same hardware. */
      message = "Last probe from uflinux_codec_filter_host, from an earlier session";
    } else if (latest.source === "skipped") {
      message = "Probe not run";
    } else if (latest.source === "bundled") {
      message = "Built-in defaults - the native probe host was unavailable";
    } else {
      message = "Built-in minimum - neither the probe host nor the bundled catalogue could be read";
    }
    if (latest.error) {
      message += " (" + latest.error + ")";
    }
    text(el.source, message);
    el.probedAt.textContent = "Probed " + formatWhen(latest.probedAt);
  }

  function renderFamilies() {
    if (!latest || !latest.families || !latest.families.length) {
      text(el.families, "No codec catalogue available.");
      return;
    }
    while (el.families.firstChild) {
      el.families.removeChild(el.families.firstChild);
    }

    var hardware = latest.codecs || {};
    var relaxed = relaxedFamilies();

    latest.families.forEach(function (entry) {
      var family = entry.family;
      var box = document.createElement("div");
      box.className = "row";

      var select = document.createElement("select");
      select.dataset.family = family;
      [["", "Auto"], ["yes", "Always allow"], ["no", "Never allow"]]
        .forEach(function (pair) {
          var option = document.createElement("option");
          option.value = pair[0];
          option.textContent = pair[1];
          select.appendChild(option);
        });
      var override = overrides[family];
      select.value = override === true ? "yes" : override === false ? "no" : "";
      select.addEventListener("change", function () {
        if (select.value === "") {
          delete overrides[family];
        } else {
          overrides[family] = select.value === "yes";
        }
        save();
      });

      var name = document.createElement("span");
      name.className = "family-name";
      name.textContent = entry.label || family;

      box.appendChild(select);
      box.appendChild(name);

      if (entry.allow_without_hardware === true) {
        box.appendChild(row("software baseline", "sw"));
      } else if (hardware[family] === true) {
        box.appendChild(row("hardware found", "hw"));
      } else {
        box.appendChild(row("no hardware", "off"));
      }

      var givenBack = relaxed.indexOf(family) !== -1;
      if (givenBack) {
        box.appendChild(row("software fallback", "sw"));
      }

      /* A family adaptive mode gave back is advertised even though the computed list
       * denies it, so it must not be reported as hidden from pages. */
      var allowed = latest.allow === null || latest.allow.indexOf(family) !== -1 ||
        givenBack;
      if (!allowed) {
        box.appendChild(row("hidden from pages", "off"));
      }

      var why = document.createElement("p");
      why.className = "why";
      why.textContent = entry.comment || "";

      var detail = document.createElement("p");
      detail.className = "why mono";
      detail.textContent = "mime " + (entry.mime_prefixes || []).join("|") +
        " · vaapi " + (entry.vaapi_profile || "none") +
        " · v4l2 " + (entry.v4l2_fourcc || "none");

      var wrapper = document.createElement("div");
      wrapper.appendChild(box);
      wrapper.appendChild(why);
      wrapper.appendChild(detail);
      el.families.appendChild(wrapper);
    });
  }

  function renderDevices() {
    var devices = (latest && latest.devices) || [];
    while (el.devices.firstChild) {
      el.devices.removeChild(el.devices.firstChild);
    }
    if (!devices.length) {
      var none = document.createElement("p");
      none.className = "empty";
      none.textContent = "No decode devices were found.";
      el.devices.appendChild(none);
      return;
    }

    var list = document.createElement("ul");
    list.className = "devices";
    devices.forEach(function (device) {
      var item = document.createElement("li");

      var head = document.createElement("div");
      head.appendChild(document.createTextNode(device.name || device.driver || "unknown device"));
      var meta = document.createElement("div");
      meta.className = "mono hint";
      var bits = [];
      if (device.driver) {
        bits.push("driver " + device.driver);
      }
      if (device.node) {
        bits.push(device.node);
      }
      if (device.bus === "pci" && device.pci) {
        bits.push("pci " + device.pci);
      }
      if (device.kind) {
        bits.push("kind " + device.kind);
      }
      meta.textContent = bits.join(" · ");
      item.appendChild(head);
      item.appendChild(meta);

      var codecs = device.codecs || {};
      var table = document.createElement("table");
      Object.keys(codecs).sort().forEach(function (family) {
        var tr = document.createElement("tr");
        var tdName = document.createElement("td");
        tdName.textContent = family;
        var tdVia = document.createElement("td");
        tdVia.className = "mono hint";
        var via = codecs[family];
        tdVia.textContent = Array.isArray(via) ? via.join(", ") : String(via);
        tr.appendChild(tdName);
        tr.appendChild(tdVia);
        table.appendChild(tr);
      });
      if (table.childNodes.length) {
        item.appendChild(table);
      }
      list.appendChild(item);
    });
    el.devices.appendChild(list);
  }

  function renderAll() {
    renderEffective();
    renderSource();
    renderRelax();
    renderFamilies();
    renderDevices();
  }

  // ------------------------------------------------------------------ actions

  function applyState(state) {
    latest = state;
    overrides = state.overrides ? JSON.parse(JSON.stringify(state.overrides)) : {};
    var mode = state.mode || (state.allowAll === true ? "unrestricted" : "adaptive");
    el.modes.forEach(function (radio) {
      radio.checked = radio.value === mode;
    });
    el.clearRelax.disabled = !Object.keys(state.relax || {}).length;
    renderAll();
    setStatus("");
  }

  function fetchState(attempt) {
    return browser.runtime.sendMessage({ type: "get-state" }).then(function (reply) {
      if (!reply || !reply.ok) {
        throw new Error((reply && reply.error) || "no reply");
      }
      applyState(reply.state);
    }, function (err) {
      // The background page can legitimately be a moment behind an install or
      // a browser start-up, so retry a few times before giving up.
      var tries = attempt || 0;
      if (tries < 5) {
        return new Promise(function (resolve) {
          setTimeout(function () {
            resolve(fetchState(tries + 1));
          }, 300);
        });
      }
      setStatus("Could not reach the codec filter background: " +
        ((err && err.message) || err), true);
    });
  }

  function save() {
    var mode = selectedMode();
    setStatus("Saving…");
    return browser.runtime.sendMessage({
      type: "save-prefs",
      mode: mode,
      allowAll: mode === "unrestricted", // What a pre-1.1 background reads.
      overrides: overrides
    }).then(function (reply) {
      if (!reply || !reply.ok) {
        throw new Error((reply && reply.error) || "rejected");
      }
      return fetchState(0);
    }, function (err) {
      setStatus("Could not save: " + ((err && err.message) || err), true);
    });
  }

  el.modes.forEach(function (radio) {
    radio.addEventListener("change", function () {
      if (radio.checked) {
        save();
      }
    });
  });

  el.clearRelax.addEventListener("click", function () {
    setStatus("Forgetting fallbacks…");
    el.clearRelax.disabled = true;
    browser.runtime.sendMessage({ type: "clear-relaxations" }).then(function (reply) {
      if (!reply || !reply.ok) {
        throw new Error((reply && reply.error) || "rejected");
      }
      return fetchState(0);
    }, function (err) {
      el.clearRelax.disabled = false;
      setStatus("Could not forget fallbacks: " + ((err && err.message) || err), true);
    });
  });

  el.reprobe.addEventListener("click", function () {
    setStatus("Probing…");
    el.reprobe.disabled = true;
    browser.runtime.sendMessage({ type: "re-probe" }).then(function (reply) {
      el.reprobe.disabled = false;
      if (!reply || !reply.ok) {
        throw new Error((reply && reply.error) || "rejected");
      }
      return fetchState(0);
    }, function (err) {
      el.reprobe.disabled = false;
      setStatus("Probe failed: " + ((err && err.message) || err), true);
    });
  });

  el.resetOverrides.addEventListener("click", function () {
    overrides = {};
    save();
  });

  fetchState(0);
})();
