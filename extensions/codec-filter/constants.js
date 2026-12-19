/*
 * The values more than one script needs, in one file, loaded before every script that
 * reads it: the manifest lists it before background.js in the worker, and first in each
 * content-script world's list.
 *
 * There is no cheaper way to say "the same thing" in this add-on. The content scripts are
 * classic scripts in the page's own realm, where an ES module is a global the page can
 * see and rewrite and `import()` is asynchronous, which is too late for a document that
 * is filtered at document_start; the worker is a third realm that shares nothing with
 * either world except messages. So what the three have in common is one script, run
 * first, and the values are frozen because page code runs in the same realm as the copy
 * the MAIN world reads.
 *
 * `make check-xpi` compares defaultAllowList against codecs.json - which is where the
 * list is decided, this file being a copy of that decision and not a second opinion on
 * it - and fails if any other shipped script names one of these values a second time.
 */
(function (root) {
  "use strict";

  root.__uflinuxCodecFilterContract = Object.freeze({
    /* The localStorage key the configuration travels in. The bootstrap reads it, the
     * playback monitor writes an earned fallback into it, the relay writes the worker's
     * answer into it, and the tests read it back. A second copy of this string is a
     * fallback that writes a key nobody reads. */
    storageKey: "uflinux.codecfilter.allow",

    /* The postMessage channel from the page's world to the relay. A site can post the
     * same shape itself; the worker validates everything that arrives through it. */
    channel: "__uflinuxCodecFilter",

    /* What a document is filtered with before the probe has answered: every family
     * codecs.json marks default_allowed or allow_without_hardware. No AV1, no HEVC, no
     * VP9.1 - those need hardware, and a document that has not seen the probe result has
     * no evidence of any. */
    defaultAllowList: Object.freeze(["h264", "vp8", "vp9.0", "vp9.2", "theora"]),

    /* How long a site keeps a codec it earned back. The worker expires its own copy with
     * this and the monitor stamps it into the document's copy; a relaxation that lived
     * longer in one of the two is a codec the next navigation takes away again. */
    relaxTtlSeconds: 14 * 86400
  });
})(globalThis);
