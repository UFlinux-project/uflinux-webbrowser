//! YouTube delivers the video and the instructions to insert ads together.
//! Filter the player metadata before the first script or SPA navigation reads it.
use url::Url;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Target {
    Document,
    Player,
}
impl Target {
    pub fn from_url(url: &str, document: bool) -> Option<Self> {
        if !url.contains("youtube") {
            return None;
        }
        let u = Url::parse(url).ok()?;
        if u.scheme() != "https" || u.port().is_some() {
            return None;
        }
        let host = u.host_str()?;
        let site = matches!(
            host,
            "youtube.com"
                | "www.youtube.com"
                | "m.youtube.com"
                | "music.youtube.com"
                | "www.youtube-nocookie.com"
                | "youtube-nocookie.com"
        );
        if document {
            let path = u.path();
            return (site
                && (matches!(path, "/" | "/watch" | "/watch/" | "/shorts" | "/tv")
                    || ["/embed/", "/live/", "/shorts/"]
                        .iter()
                        .any(|p| path.starts_with(p))))
            .then_some(Self::Document);
        }
        let endpoint = u
            .path()
            .strip_prefix("/youtubei/v1/")?
            .trim_end_matches('/');
        ((site || host == "youtubei.googleapis.com")
            && matches!(
                endpoint,
                "player"
                    | "next"
                    | "get_watch"
                    | "reel/reel_item_watch"
                    | "reel/reel_watch_sequence"
            ))
        .then_some(Self::Player)
    }
    pub fn accepts(self, mime: &str) -> bool {
        let mime = mime.split(';').next().unwrap_or("").trim();
        match self {
            Self::Document => mime.eq_ignore_ascii_case("text/html"),
            Self::Player => {
                mime.eq_ignore_ascii_case("application/json")
                    || mime.eq_ignore_ascii_case("text/plain")
            }
        }
    }
}

// Change the first character of exact JSON property names to '_' so the
// player ignores them. Keep response length, encoding, signed playback URLs,
// subtitles and surrounding JavaScript byte-for-byte intact.
const KEYS: &[&[u8]] = &[
    b"adPlacements",
    b"adSlots",
    b"playerAds",
    b"adBreakHeartbeatParams",
    b"adBreakParams",
];
const LOOKAHEAD: usize = 64;

fn ad_key(buf: &[u8]) -> bool {
    if !matches!(buf.get(1), Some(b'a' | b'p')) {
        return false;
    }
    KEYS.iter().any(|name| {
        let Some(rest) = buf[1..]
            .strip_prefix(*name)
            .and_then(|b| b.strip_prefix(b"\""))
        else {
            return false;
        };
        rest.trim_ascii_start().starts_with(b":")
    })
}

#[derive(Default)]
pub struct Filter {
    buf: Vec<u8>,
    previous: u8,
}
impl Filter {
    /// Consume a bounded chunk, retaining only enough lookahead for a key
    /// split between input buffers. Empty input flushes the last fragment.
    pub fn process(&mut self, input: &[u8], output: &mut [u8]) -> (usize, usize) {
        let eof = input.is_empty();
        // Leave one output byte spare when more input is expected. Filling
        // CEF's buffer with NEED_MORE_DATA prompts an early empty-input call.
        let capacity = output.len().saturating_sub(1).clamp(1, 16384);
        let read = input.len().min(capacity + LOOKAHEAD - self.buf.len());
        self.buf.extend_from_slice(&input[..read]);
        let written = if eof {
            self.buf.len().min(output.len())
        } else {
            self.buf.len().saturating_sub(LOOKAHEAD)
        };
        for i in 0..written {
            let c = self.buf[i];
            if c == b'"'
                && matches!(self.previous, b'{' | b',')
                && ad_key(&self.buf[i..self.buf.len().min(i + LOOKAHEAD)])
            {
                self.buf[i + 1] = b'_';
            }
            if !c.is_ascii_whitespace() {
                self.previous = c;
            }
        }
        output[..written].copy_from_slice(&self.buf[..written]);
        self.buf.drain(..written);
        (read, written)
    }
    pub fn pending(&self) -> bool {
        !self.buf.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restrict_hosts_paths_and_types() {
        for u in [
            "https://www.youtube.com/watch?v=foo",
            "https://m.youtube.com/shorts/12",
            "https://www.youtube-nocookie.com/embed/123",
        ] {
            assert_eq!(Target::from_url(u, true), Some(Target::Document));
        }
        for u in [
            "https://www.youtube.com/youtubei/v1/player?prettyPrint=false",
            "https://youtubei.googleapis.com/youtubei/v1/next",
        ] {
            assert_eq!(Target::from_url(u, false), Some(Target::Player));
        }
        for u in [
            "https://www.youtube.com.evil.test/watch",
            "https://notyoutube.com/watch",
            "https://www.youtube.com@y.example/watch",
            "https://r1.googlevideo.com/videoplayback",
            "https://www.youtube.com/youtubei/v1/player/ad_break",
            "https://www.youtube.com/s/player/base.js",
            "https://www.youtube.com/api/timedtext",
        ] {
            for document in [true, false] {
                assert_eq!(Target::from_url(u, document), None);
            }
        }
        assert!(!Target::Player.accepts("video/mp4"));
        assert!(!Target::Document.accepts("application/javascript"));
        assert!(Target::Player.accepts("application/json; charset=utf-8"));
    }

    fn filtered(data: &[u8], chunk: usize, capacity: usize) -> Vec<u8> {
        let mut f = Filter::default();
        let mut result = Vec::new();
        let mut out = vec![0; capacity];
        for mut input in data.chunks(chunk) {
            while !input.is_empty() {
                let (read, written) = f.process(input, &mut out);
                assert!(written > 0 || read == input.len());
                input = &input[read..];
                result.extend_from_slice(&out[..written]);
            }
        }
        while f.pending() {
            let (_, written) = f.process(&[], &mut out);
            assert!(written > 0);
            result.extend_from_slice(&out[..written]);
        }
        result
    }
    #[test]
    fn preserves_player_and_metadata_across_chunks() {
        let src=br#"{"playerResponse":{"adPlacements":[{"adPlacementRenderer":{}}],"adBreakHeartbeatParams" : "test","playerAds":[],"adSlots":[1],"adBreakParams":"id","videoDetails":{"title":"adSlots","description":"{\"adPlacements\":[0]}","adSlotsOther":1},"streamingData":{"url":"https://r1.googlevideo.com/videoplayback?sig=abc"}}}"#;
        for chunk in [1, 2, 7, 23, 63, 64, 65, 317, 65536] {
            for cap in [2, 17, 1024, 65536] {
                let out = filtered(src, chunk, cap);
                assert_eq!(out.len(), src.len());
                let json: serde_json::Value = serde_json::from_slice(&out).unwrap();
                let orig: serde_json::Value = serde_json::from_slice(src).unwrap();
                for key in ["videoDetails", "streamingData"] {
                    assert_eq!(json["playerResponse"][key], orig["playerResponse"][key]);
                }
                for name in KEYS {
                    assert!(
                        json["playerResponse"]
                            .get(str::from_utf8(name).unwrap())
                            .is_none()
                    );
                }
            }
        }
    }
    #[test]
    fn initial_html_and_eof() {
        let page=br#"<script>var ytInitialPlayerResponse = {"adPlacements":[1],"videoDetails":{"videoId":"1"}};</script>"#;
        let mut expected = page.to_vec();
        expected[page.iter().position(|&b| b == b'{').unwrap() + 2] = b'_';
        assert_eq!(filtered(page, 4, 1024), expected);
        for text in ["", "{", "{\"", "{\"adSlots\"", "{\"adSlots\":null}"] {
            let out = filtered(text.as_bytes(), 1, 1024);
            assert_eq!(out.len(), text.len());
        }
    }
}
