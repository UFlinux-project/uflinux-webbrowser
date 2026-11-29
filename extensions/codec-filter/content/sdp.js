/*
 * UFLinux codec filter - SDP munging.
 *
 * MAIN-world, document_start, loaded after content/mediacapabilities.js so it
 * can reuse window.__uflinuxCodecFilterUtil.
 *
 * WebRTC negotiates with an SDP blob, and the only reliable place to edit that
 * blob from an extension that runs in the page's world is
 * RTCPeerConnection.prototype.setLocalDescription / setRemoteDescription: by the
 * time createOffer/createOffer resolves the answer is already built, and a
 * content script cannot intercept the page's own setRemoteDescription arguments
 * any other way (there is no webRequest hook on SDP).
 *
 * Strategy: for every m=video section, drop payload types whose a=rtpmap: names
 * a codec family the machine cannot decode, then remove those payload types from
 * the m= line, from the a=fmtp:/a=rtpmap:/a=rtcp-fb: lines that belong to them,
 * and from any a=fmtp:<pt> x-google-dtx / a=in-range bookkeeping that references
 * them. Removing the payload from the m= line is what actually stops
 * negotiation - the attribute lines are removed so the SDP stays well formed.
 *
 * Audio sections are never touched. If anything goes wrong the original SDP is
 * returned untouched: a broken offer is far worse than an unfiltered one.
 */
(function () {
  "use strict";

  var util = window.__uflinuxCodecFilterUtil;
  if (!util || !window.RTCPeerConnection) {
    return;
  }
  if (window.__uflinuxSdpPatched) {
    return; // Idempotent.
  }
  window.__uflinuxSdpPatched = true;

  var proto = window.RTCPeerConnection.prototype;

  // ---------------------------------------------------------------- SDP parse

  function splitLines(sdp) {
    return String(sdp).split(/\r\n|\r|\n/);
  }

  /*
   * Walk the SDP into sections. Returns an array of
   *   { kind: "audio"|"video"|"application"|null, lines: [...] }
   * where `lines` includes the m= line itself. A section ends at the next m=
   * line or a non-media-level line we do not model (we keep it simple: media
   * sections are delimited by m= lines, which is all we need).
   */
  function sectionise(lines) {
    var sections = [];
    var current = { kind: null, lines: [] };
    for (var i = 0; i < lines.length; i++) {
      var line = lines[i];
      if (line.charAt(0) === "m" && line.charAt(1) === "=") {
        sections.push(current);
        var rest = line.slice(2);
        var sp = rest.indexOf(" ");
        current = {
          kind: (sp === -1 ? rest : rest.slice(0, sp)).toLowerCase(),
          lines: [line]
        };
      } else {
        current.lines.push(line);
      }
    }
    sections.push(current);
    return sections;
  }

  /*
   * Payload types in a media section that must go, keyed by payload number.
   * a=rtpmap: carries the encoding name and a=fmtp: carries the parameters that
   * refine it (VP9's profile-id is the only one that changes our answer), so
   * both are read; everything else is bookkeeping for a payload we rejected.
   */
  function rejectedPayloads(section) {
    var list = window.__uflinuxCodecAllowList;
    var dead = Object.create(null);
    if (list === null) {
      return dead;
    }

    // Pass 1: the fmtp parameters of each payload type, keyed by payload number.
    var params = Object.create(null);
    var i;
    for (i = 0; i < section.lines.length; i++) {
      var fline = section.lines[i];
      if (fline.indexOf("a=fmtp:") !== 0) {
        continue;
      }
      var fcolon = fline.indexOf(":");
      var fspace = fline.indexOf(" ", fcolon);
      var fpayload = fspace === -1 ? fline.slice(fcolon + 1) : fline.slice(fcolon + 1, fspace);
      if (/^\d+$/.test(fpayload)) {
        params[fpayload] = fspace === -1 ? "" : fline.slice(fspace + 1);
      }
    }

    // Pass 2: the rtpmap name decides the family, fmtp can narrow it.
    for (i = 0; i < section.lines.length; i++) {
      var line = section.lines[i];
      if (line.indexOf("a=rtpmap:") !== 0) {
        continue;
      }
      var colon = line.indexOf(":");
      var space = line.indexOf(" ", colon);
      if (space === -1) {
        continue;
      }
      var payload = line.slice(colon + 1, space);
      if (!/^\d+$/.test(payload)) {
        continue;
      }
      // encoding name is up to the next '/', clock rate after it is irrelevant.
      var afterName = line.slice(space + 1);
      var slash = afterName.indexOf("/");
      var name = (slash === -1 ? afterName : afterName.slice(0, slash)).trim();
      var family = util.sdpFamilyForName(name);
      if (family === null) {
        continue;
      }
      if (family === "vp9") {
        // A bare "VP9" rtpmap is profile 0 unless fmtp says otherwise.
        var profile = /\bprofile-id=(\d)/.exec(params[payload] || "");
        if (profile !== null) {
          var n = parseInt(profile[1], 10);
          family = n === 3 ? "vp9.1" : "vp9." + n;
        } else {
          family = "vp9.0";
        }
      }
      if (util.isFamilyAllowed(list, family) === false) {
        dead[payload] = true;
      }
    }
    return dead;
  }

  // Attribute lines that are keyed by payload type and therefore have to
  // disappear together with their payload type.
  var PAYLOAD_ATTRS = { rtpmap: true, fmtp: true, "rtcp-fb": true };

  function filterVideoSection(section) {
    var dead = rejectedPayloads(section);
    if (Object.keys(dead).length === 0) {
      return section.lines;
    }

    var parts = null;
    var formats = null;
    var formatStart = 3; // m=<media> <port> <proto> <fmt list...>
    for (var p = 0; p < section.lines.length; p++) {
      if (section.lines[p].indexOf("m=") === 0) {
        parts = section.lines[p].slice(2).split(" ");
        formats = parts.slice(formatStart).filter(function (pt) {
          return !(pt in dead);
        });
        break;
      }
    }
    if (parts === null || formats === null) {
      return section.lines;
    }
    if (formats.length === 0) {
      /*
       * Every video payload in this section was rejected. Rewriting the m= line
       * to an empty format list would make the SDP malformed, and inventing a
       * payload would be a lie, so leave the section exactly as the page wrote
       * it. The peer then picks a codec the machine may not accelerate, which
       * is the pre-extension behaviour - strictly better than a session failure.
       */
      return section.lines;
    }

    var kept = [];
    for (var i = 0; i < section.lines.length; i++) {
      var line = section.lines[i];

      if (line.indexOf("m=") === 0) {
        kept.push("m=" + parts.slice(0, formatStart).join(" ") + " " + formats.join(" "));
        continue;
      }

      var colon = line.indexOf(":");
      if (line.indexOf("a=") === 0 && colon !== -1) {
        var attr = line.slice(2, colon).toLowerCase();
        if (PAYLOAD_ATTRS[attr]) {
          var value = line.slice(colon + 1);
          var space = value.indexOf(" ");
          var pt = space === -1 ? value : value.slice(0, space);
          if (/^\d+$/.test(pt) && pt in dead) {
            continue;
          }
        }
      }
      kept.push(line);
    }
    return kept;
  }

  /*
   * Returns a filtered copy of `sdp`, or the original string when there is
   * nothing to do or anything unexpected happened.
   */
  function filterSdp(sdp) {
    if (window.__uflinuxCodecAllowList === null) {
      return sdp;
    }
    if (typeof sdp !== "string" || sdp.indexOf("m=video") === -1) {
      return sdp;
    }
    try {
      var lines = splitLines(sdp);
      var sections = sectionise(lines);
      var out = [];
      for (var i = 0; i < sections.length; i++) {
        var section = sections[i];
        if (section.kind === "video") {
          out = out.concat(filterVideoSection(section));
        } else {
          out = out.concat(section.lines);
        }
      }
      var joined = out.join("\r\n");
      // Preserve a trailing newline if the page's SDP had one; libwebrtc is
      // tolerant either way but byte-stable output helps site-side caching.
      if (/\r?\n$/.test(sdp) && !/\r\n$/.test(joined)) {
        joined += "\r\n";
      }
      return joined;
    } catch (err) {
      return sdp;
    }
  }

  // ------------------------------------------------------------------ patching

  function patchDescriptionMethod(name) {
    var original = proto[name];
    if (typeof original !== "function" || original.__uflinuxPatched) {
      return;
    }
    var patched = function (description) {
      var args = arguments;
      try {
        if (description && typeof description === "object" &&
          typeof description.sdp === "string") {
          var filtered = filterSdp(description.sdp);
          if (filtered !== description.sdp) {
            // Copy so the page's own object is not mutated behind its back.
            var copy;
            try {
              copy = new description.constructor(description);
            } catch (err) {
              copy = Object.assign({}, description);
            }
            try {
              copy.sdp = filtered;
              args = [copy].concat(Array.prototype.slice.call(arguments, 1));
            } catch (err) {
              return original.apply(this, arguments);
            }
          }
        }
      } catch (err) {
        args = arguments; // Fall back to the untouched description.
      }
      return original.apply(this, args);
    };
    patched.__uflinuxPatched = true;
    try {
      Object.defineProperty(proto, name, {
        value: patched,
        writable: true,
        configurable: true
      });
    } catch (err) {
      proto[name] = patched;
    }
  }

  patchDescriptionMethod("setLocalDescription");
  patchDescriptionMethod("setRemoteDescription");

  window.__uflinuxSdpFilter = {
    version: 1,
    filterSdp: filterSdp
  };
})();
