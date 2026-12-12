/*
 * UFLinux codec filter - codec capability patching.
 *
 * MAIN-world, document_start. Rewrites the "can you play this?" answers the web
 * platform gives out so that a site which asks "is video/mp4; codecs=av01...
 * supported?" gets "no" on a machine whose GPU cannot decode AV1, and the site
 * therefore picks an H.264 or VP9 source instead of a stuttering software path.
 *
 * The decision list comes from window.__uflinuxCodecAllowList, published by
 * content/bootstrap.js:
 *   null           -> filtering disabled (no probe data, or the options page
 *                     escape hatch). Every answer is the platform's own.
 *   array of string -> the codec families to keep visible.
 *
 * Everything here fails open: a mime string we cannot parse is never filtered,
 * and a patch that cannot be installed is skipped rather than thrown.
 */
(function () {
  "use strict";

  var NS = "__uflinuxCodecFilterUtil";
  if (window[NS]) {
    return; // Idempotent: content scripts can be injected more than once.
  }

  // ---------------------------------------------------------------- families

  /*
   * RFC 6381 brand prefix (first dot-separated field of a codecs= entry, always
   * four lowercase characters) -> codec family. Anything not listed here is
   * either an audio codec or a family we do not filter, and its answer is left
   * untouched.
   */
  var PREFIX_TO_FAMILY = {
    // H.264 / AVC. avc1 is the one in the wild; the rest are registered
    // compatible brands that mean "some flavour of H.264".
    avc1: "h264", avc2: "h264", avc3: "h264", avc4: "h264", avcp: "h264",
    avc5: "h264", avc7: "h264", avc8: "h264", avcb: "h264", avcm: "h264",
    avcs: "h264", h264: "h264",
    // VP8
    vp08: "vp8", vp8: "vp8",
    // VP9 - the profile lives in the codec string, see familyForCodec().
    vp09: "vp9", vp9: "vp9",
    // AV1
    av01: "av01", av02: "av01",
    // HEVC / H.265
    hvc1: "hevc", hev1: "hevc", hvc2: "hevc", hev2: "hevc",
    dvh1: "hevc", dvhe: "hevc", h265: "hevc",
    // Theora (Ogg)
    thea: "theora", theora: "theora"
  };

  /*
   * SDP / WebRTC codec clock-name -> family. Kept separate from the brand map
   * because SDP spells codecs "H264", "VP9", "AV1", not "avc1"/"vp09"/"av01".
   */
  var SDP_NAME_TO_FAMILY = {
    h264: "h264", savp: "h264",
    vp8: "vp8",
    vp9: "vp9",
    av1: "av01",
    h265: "hevc", hevc: "hevc"
  };

  function allowList() {
    var list = window.__uflinuxCodecAllowList;
    return Array.isArray(list) ? list : null;
  }

  function isFamilyAllowed(list, family) {
    if (!family) {
      return true; // Unknown family: fail open.
    }
    if (list.indexOf(family) !== -1) {
      return true;
    }
    if (family === "vp9") {
      // A bare "vp9" (WebM container, or SDP) carries no profile. It is
      // acceptable if any VP9 profile is allowed.
      return list.indexOf("vp9.0") !== -1 || list.indexOf("vp9.1") !== -1 ||
        list.indexOf("vp9.2") !== -1 || list.indexOf("vp9.3") !== -1;
    }
    if (family.indexOf("vp9.") === 0) {
      // Symmetrically, a hand-written bare "vp9" in the allow-list covers every
      // profile. The probe and codecs.json always spell profiles out.
      return list.indexOf("vp9") !== -1;
    }
    return false;
  }

  /*
   * vp09.<profile>.<level>.<bitdepth>[...] per RFC 6381, e.g.
   * "vp09.00.10.08.08.006.00.0.0". Returns "vp9.0" through "vp9.3", or "vp9"
   * when the profile cannot be read.
   *
   * The profile is the second dot-separated field. Some encoders emit the
   * profile after the level instead, so a second field that cannot be a profile
   * (valid profiles are 0-3) makes us look one field further along before
   * giving up.
   */
  function vp9Family(fields) {
    for (var i = 1; i <= 2 && i < fields.length; i++) {
      var n = parseInt(fields[i], 10);
      if (n >= 0 && n <= 3) {
        return "vp9." + n;
      }

    }
    return "vp9";
  }

  /*
   * One entry of a codecs= list ("avc1.42E01E", "vp09.00.10.08", "opus") to
   * { family, allow }. family is null for codecs we do not know or do not
   * filter, which callers must treat as "no opinion".
   */
  // Apply only explicit constraints. Unknown profiles, bit depths and frame
  // sizes remain the browser's decision. A site fallback skips hardware limits.
  function withinLimits(family, fields, video) {
    const limits = window.__uflinuxCodecLimits?.[family];
    if (!limits?.length || window.__uflinuxCodecFilterRelaxed?.includes(family)) return true;
    let id, depth;
    if (family === "h264" && /^[0-9a-f]{6}$/.test(fields[1])) {
      id = parseInt(fields[1].slice(0, 2), 16);
    } else if (family === "hevc" && /^[abc]?[1-4]$/.test(fields[1])) {
      id = Number(fields[1].slice(-1));
    } else if (family === "av01" || family.startsWith("vp9.")) {
      if (family === "av01" && /^[0-2]$/.test(fields[1])) id = Number(fields[1]);
      depth = Number(fields[3]);
    }
    return limits.some(p =>
      (id === undefined || p.id === undefined || p.id === id) &&
      (!p.depths || ![8, 10, 12].includes(depth) || (p.depths & (1 << depth))) &&
      (!video || ((!p.width || !video.width || video.width <= p.width) &&
                  (!p.height || !video.height || video.height <= p.height))));
  }

  function classifyCodec(token, video) {
    var clean = token.trim();
    if (clean.length === 0) {
      return { family: null, allow: true };
    }
    var fields = clean.toLowerCase().split(".");
    var prefix = fields[0].replace(/[^a-z0-9]/g, "");
    var family = Object.prototype.hasOwnProperty.call(PREFIX_TO_FAMILY, prefix)
      ? PREFIX_TO_FAMILY[prefix]
      : null;
    if (family === null) {
      return { family: null, allow: true };
    }
    if (family === "vp9") {
      family = vp9Family(fields);
    }
    var list = allowList();
    return { family, allow: list === null || (isFamilyAllowed(list, family) && withinLimits(family, fields, video)) };
  }

  /*
   * Extract the codecs= parameter value from a mime string, honouring quotes:
   *   'video/mp4; codecs="avc1.42E01E,mp4a.40.2"'  -> 'avc1.42E01E,mp4a.40.2'
   *   'video/webm;codecs=vp9'                      -> 'vp9'
   * Returns null when there is no codecs= parameter at all.
   */
  // The leading (^|[;,]|\s) keeps "xcodecs=" and "video/mp4codecs=" from
  // matching, and the two alternatives pick quoted vs unquoted values.
  var CODECS_PARAM = /(?:^|[;,])\s*codecs\s*=\s*(?:"([^"]*)"|'([^']*)'|([^;]*))/i;

  function codecParamOf(mime) {
    var match = CODECS_PARAM.exec(String(mime));
    if (!match) {
      return null;
    }
    var value = match[1] !== undefined ? match[1]
      : match[2] !== undefined ? match[2]
        : match[3];
    return value === undefined ? null : value.trim();
  }

  // ------------------------------------------------------------ query accounting

  /*
   * Every capability question a page asks is recorded, and the recording is what
   * makes a software fallback possible at all: noteQuery() runs with the platform's
   * own answer in hand, so the extension can tell "Firefox cannot decode AV1" apart
   * from "Firefox could, and we said no". Only the second one is a fallback
   * candidate, and the difference is not recoverable after the answer is given.
   *
   * hidden: family -> {asks, strong}. `strong` counts the answers that mean the
   * platform can genuinely decode it - isTypeSupported(true), canPlayType("probably"),
   * decodingInfo({supported:true}), a codec present in getCapabilities() - and only
   * those make a family a candidate. A bare "maybe" is the platform hedging, and
   * re-advertising on a hedge is how a compatibility shim starts causing failures
   * rather than fixing them.
   *
   * containers: container type -> {denied, allowed, hidden}. A container that got
   * nothing but our denials, where at least one of those was something the platform
   * would have played, is a page that has already decided this browser cannot play
   * its video. That is visible before any media element exists, which is the only
   * failure class the patch layer can catch on its own.
   */
  var hidden = {};
  var containers = {};
  var allowedAnyFamily = false;

  function hasOwn(owner, key) {
    return Object.prototype.hasOwnProperty.call(owner, key);
  }

  function countKeys(obj) {
    var n = 0;
    for (var key in obj) {
      if (hasOwn(obj, key)) {
        n++;
      }
    }
    return n;
  }

  function noteHidden(family, strength) {
    var record = hasOwn(hidden, family) ? hidden[family]
      : (hidden[family] = { asks: 0, strong: 0 });
    record.asks++;
    if (strength === "strong") {
      record.strong++;
    }
  }

  function containerOf(mime) {
    var text = String(mime);
    var semi = text.indexOf(";");
    return (semi === -1 ? text : text.slice(0, semi)).trim().toLowerCase();
  }

  /* `strength` is what the *platform* said, before any patching: "strong", "weak"
   * ("maybe") or "no" (it refused on its own). */
  function noteQuery(mime, strength, video) {
    if (allowList() === null || typeof mime !== "string" || mime.length === 0) {
      return;
    }
    var codecs = codecParamOf(mime);
    if (codecs === null) {
      return;
    }
    var tokens = codecs.split(",");
    var denied = null;
    var allowed = null;
    for (var i = 0; i < tokens.length; i++) {
      var entry = classifyCodec(tokens[i], video);
      if (entry.family === null) {
        continue; // Audio, or a family this extension does not touch.
      }
      if (entry.allow) {
        allowed = allowed || {};
        allowed[entry.family] = 1;
        allowedAnyFamily = true;
      } else {
        denied = denied || {};
        denied[entry.family] = 1;
        noteHidden(entry.family, strength);
      }
    }
    if (!denied && !allowed) {
      return;
    }
    var key = containerOf(mime);
    var state = hasOwn(containers, key) ? containers[key]
      : (containers[key] = { denied: {}, allowed: {}, hidden: false });
    var family;
    for (family in denied) {
      if (hasOwn(denied, family)) {
        state.denied[family] = 1;
        /* The platform may have approved this family on an earlier question even if
         * it hedged on this one, so the flag asks the record rather than the
         * argument. */
        if (hasOwn(hidden, family) && hidden[family].strong > 0) {
          state.hidden = true;
        }
      }
    }
    for (family in allowed) {
      if (hasOwn(allowed, family)) {
        state.allowed[family] = 1;
      }
    }
  }

  // ------------------------------------------------------------- fallback reports

  function hiddenFamilies() {
    var out = [];
    for (var family in hidden) {
      if (hasOwn(hidden, family) && hidden[family].strong > 0) {
        out.push(family);
      }
    }
    return out;
  }

  /* Containers where the page was told nothing but "no", at least one of those "no"
   * was ours, and the platform would have said yes. */
  function starvedContainers() {
    var out = [];
    for (var key in containers) {
      if (!hasOwn(containers, key)) {
        continue;
      }
      var state = containers[key];
      if (state.hidden && countKeys(state.denied) > 0 && countKeys(state.allowed) === 0) {
        out.push(key);
      }
    }
    return out;
  }

  /*
   * The heart of the extension: given a mime string, decide whether the page
   * may be told "yes".
   *   true  -> allowed, or no opinion (caller keeps the platform's answer)
   *   false -> at least one video codec in the string is not hardware-decodable
   */
  function mimeAllowed(mime, video) {
    var list = allowList();
    if (list === null) {
      return true; // Filtering disabled.
    }
    if (typeof mime !== "string" || mime.length === 0) {
      return true;
    }
    var codecs = codecParamOf(mime);
    if (codecs === null) {
      // No codecs= parameter: the container alone tells us nothing useful.
      return true;
    }
    var tokens = codecs.split(",");
    for (var i = 0; i < tokens.length; i++) {
      if (classifyCodec(tokens[i], video).allow === false) {
        return false;
      }
    }
    return true;
  }

  // ------------------------------------------------------------------ patching

  function patchStatic(owner, name, filter) {
    if (!owner || typeof owner[name] !== "function") {
      return false;
    }
    var original = owner[name];
    if (original.__uflinuxPatched) {
      return true;
    }
    var patched = function () {
      // No try/catch around the original call: a platform exception (e.g.
      // TypeError for a wrong `this`) must reach the page unchanged.
      var answer = original.apply(this === window ? owner : this, arguments);
      try {
        return filter(answer, arguments);
      } catch (err) {
        return answer; // Never let the filter itself break a call.
      }
    };
    patched.__uflinuxPatched = true;
    try {
      Object.defineProperty(owner, name, {
        value: patched,
        writable: true,
        configurable: true,
        enumerable: true
      });
    } catch (err) {
      owner[name] = patched;
    }
    return true;
  }

  function mimeFilter(answer, args) {
    /* Recorded before the decision, with the platform's answer as given: this is the
     * one place that knows both halves of "Firefox said yes, we said no". */
    noteQuery(args[0], answer === true || answer === "probably" ? "strong"
      : answer === "maybe" ? "weak" : "no");
    if (answer === false || answer === "" || answer === "no") {
      return answer; // Already unsupported; nothing to do.
    }
    return mimeAllowed(args[0]) ? answer : (answer === "maybe" || answer === "probably" ? "" : false);
  }

  // MediaSource.isTypeSupported / ManagedMediaSource.isTypeSupported -> boolean
  patchStatic(window.MediaSource, "isTypeSupported", mimeFilter);
  patchStatic(window.ManagedMediaSource, "isTypeSupported", mimeFilter);

  // HTMLMediaElement.prototype.canPlayType -> "" | "maybe" | "probably"
  patchStatic(
    window.HTMLMediaElement && window.HTMLMediaElement.prototype,
    "canPlayType",
    mimeFilter
  );

  /*
   * RTCRtpSender.getCapabilities("video") / RTCRtpReceiver.getCapabilities(...)
   * -> RTCRtpCapabilities. Drop the video codec entries the hardware cannot
   * decode so that SDP negotiation never picks them. The codecs array is a fresh
   * plain array on every call, so filtering it in place keeps the returned
   * object's identity and prototype intact.
   */
  function capabilitiesFilter(answer, args) {
    if (args.length > 0 && String(args[0]).toLowerCase() !== "video") {
      return answer;
    }
    var list = allowList();
    if (list === null || !answer || !Array.isArray(answer.codecs)) {
      return answer;
    }
    for (var i = answer.codecs.length - 1; i >= 0; i--) {
      var entry = answer.codecs[i];
      if (!entry || typeof entry.mimeType !== "string") {
        continue;
      }
      var slash = entry.mimeType.indexOf("/");
      var top = (slash === -1 ? entry.mimeType : entry.mimeType.slice(0, slash))
        .toLowerCase();
      if (top !== "video") {
        continue; // Audio codecs are never filtered.
      }
      var sub = (slash === -1 ? "" : entry.mimeType.slice(slash + 1))
        .toLowerCase().trim();
      var family = Object.prototype.hasOwnProperty.call(SDP_NAME_TO_FAMILY, sub)
        ? SDP_NAME_TO_FAMILY[sub]
        : null;
      if (family === "vp9") {
        // RTCRtpCodecCapability.sdpFmtpLine carries "profile-id=N", which is the
        // only thing that distinguishes the VP9 entries in the list.
        var profile = entry.sdpFmtpLine && /\bprofile-id=(\d)/.exec(entry.sdpFmtpLine);
        if (profile) {
          var n = parseInt(profile[1], 10);
          family = "vp9." + n;
        }
      }
      if (family !== null && !isFamilyAllowed(list, family)) {
        answer.codecs.splice(i, 1);
        /* A codec in the platform's own capability list is the strongest possible
         * "Firefox can decode this", so a spliced entry is always a candidate. */
        noteHidden(family, "strong");
      }
    }
    return answer;
  }

  patchStatic(window.RTCRtpSender, "getCapabilities", capabilitiesFilter);
  patchStatic(window.RTCRtpReceiver, "getCapabilities", capabilitiesFilter);

  /*
   * navigator.mediaCapabilities.decodingInfo() - the promise-based sibling of the
   * four synchronous checks above, and the one a 2026-era web player asks when it
   * decides which stream to fetch: it returns {supported, smooth, powerEfficient},
   * and "smooth + powerEfficient" is how a player concludes that an AV1 variant is
   * a good idea on a machine whose CPU cannot sustain it.
   *
   * Leaving it unpatched is a hole, not a gap: the page can be told "no" by
   * canPlayType and "yes, smoothly" here, and the answer it acts on is the one it
   * asked last. The descriptor carries the same codecs= string in video.contentType,
   * so the same mimeAllowed() decides, and the same false answer is returned in the
   * shape the spec defines for an unsupported configuration.
   *
   * Audio-only descriptors and a null allow-list pass through untouched.
   */
  function decodingInfoFilter(answer, args) {
    var list = allowList();
    if (list === null || !answer || typeof answer.then !== "function") {
      return answer;
    }
    var descriptor = args[0];
    var video = descriptor && descriptor.video;
    if (!video || typeof video.contentType !== "string" ||
        video.contentType.length === 0) {
      return answer;
    }
    if (mimeAllowed(video.contentType, video)) {
      /* Every video family in the string survived the filter, so all this can
       * record is that the container got a yes - which is what decides whether a
       * page has anything to serve. The platform's own verdict is still in flight
       * here, so nothing stronger can be claimed. */
      noteQuery(video.contentType, "weak", video);
      return answer;
    }
    return answer.then(function (info) {
      noteQuery(video.contentType, info && info.supported !== false ? "strong" : "no", video);
      if (!info || info.supported === false) {
        return info; // Already unsupported by the platform itself.
      }
      /* A fresh object rather than mutating the MediaCapabilitiesDecodingInfo the
       * platform returned: it is a WebIDL instance and a site may hold on to it. */
      var denied = {
        supported: false,
        smooth: false,
        powerEfficient: false
      };
      if (info.keySystemStatus !== undefined) {
        denied.keySystemStatus = info.keySystemStatus;
      }
      return denied;
    });
  }

  patchStatic(
    window.navigator && window.navigator.mediaCapabilities,
    "decodingInfo",
    decodingInfoFilter
  );

  // --------------------------------------------------------------- public bits

  window[NS] = {
    version: 2,
    mimeAllowed: mimeAllowed,
    classifyCodec: classifyCodec,
    codecParamOf: codecParamOf,
    isFamilyAllowed: isFamilyAllowed,
    /* What content/playback.js asks to decide a fallback: which families the
     * platform approved and we hid, which containers got nothing but our denials,
     * and whether the page was told yes to anything at all. */
    hiddenFamilies: hiddenFamilies,
    starvedContainers: starvedContainers,
    allowedAnyFamily: function () {
      return allowedAnyFamily;
    },
    noteHidden: noteHidden,
    hiddenRecord: function () {
      return JSON.parse(JSON.stringify(hidden));
    },
    sdpFamilyForName: function (name) {
      var key = String(name).toLowerCase().trim();
      return Object.prototype.hasOwnProperty.call(SDP_NAME_TO_FAMILY, key)
        ? SDP_NAME_TO_FAMILY[key]
        : null;
    }
  };
})();
