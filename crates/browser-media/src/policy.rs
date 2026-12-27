use super::*;
use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, Instant};

fn parameter<'a>(mime: &'a str, name: &str) -> Option<&'a str> {
    mime.split(';').skip(1).find_map(|s| {
        let (key, value) = s.split_once('=')?;
        (key.trim() == name).then(|| value.trim().trim_matches(['"', '\'']))
    })
}
struct Codec {
    family: &'static str,
    id: Option<u32>,
    depth: Option<u32>,
}
fn codec(token: &str, mime: &str) -> Option<Codec> {
    let mut fields = token.trim().split('.');
    let brand = fields.next()?;
    let profile = fields.next().unwrap_or("");
    let level = fields.next().unwrap_or("");
    let mut depth = None;
    let mut id = None;
    let family = match brand {
        "avc1" | "avc2" | "avc3" | "avc4" | "avcp" | "avc5" | "avc7" | "avc8" | "avcb" | "avcm"
        | "avcs" | "h264" | "savp" => {
            let p = parameter(mime, "profile-level-id").unwrap_or(profile);
            if p.len() == 6 && p.bytes().all(|b| b.is_ascii_hexdigit()) {
                id = u32::from_str_radix(&p[..2], 16).ok();
            }
            "h264"
        }
        "hev1" | "hvc1" | "hvc2" | "hev2" | "dvh1" | "dvhe" | "h265" | "hevc" => {
            id = parameter(mime, "profile-id")
                .unwrap_or(profile)
                .trim_start_matches(['a', 'b', 'c'])
                .parse()
                .ok()
                .filter(|n| matches!(n, 1..=4));
            "hevc"
        }
        "av01" | "av02" | "av1" => {
            id = parameter(mime, "profile")
                .unwrap_or(profile)
                .parse()
                .ok()
                .filter(|n| *n <= 2);
            depth = fields.next().and_then(|s| s.parse().ok());
            "av01"
        }
        "vp8" | "vp08" => "vp8",
        "vp9" | "vp09" => {
            depth = fields.next().and_then(|s| s.parse().ok());
            let p = [parameter(mime, "profile-id").unwrap_or(profile), level]
                .into_iter()
                .filter_map(|s| s.parse::<usize>().ok())
                .find(|n| *n < 4);
            p.map_or("vp9", |n| ["vp9.0", "vp9.1", "vp9.2", "vp9.3"][n])
        }
        "thea" | "theora" => "theora",
        _ => return None,
    };
    Some(Codec { family, id, depth })
}

impl Policy {
    pub fn filtered(&self, origin: &str) -> bool {
        (origin.starts_with("https://") || origin.starts_with("http://"))
            && self.sites.get(origin).copied().unwrap_or(self.mode) < 2
    }
    fn supports(&self, c: &Codec, w: u32, h: u32) -> bool {
        if !self.allow.iter().any(|a| {
            a == c.family
                || (a == "vp9" && c.family.starts_with("vp9."))
                || (c.family == "vp9" && a.starts_with("vp9."))
        }) {
            return false;
        }
        self.limits.get(c.family).is_none_or(|profiles| {
            profiles.is_empty()
                || profiles.iter().any(|p| {
                    let within = |key: &str, n: u32| {
                        p[key]
                            .as_u64()
                            .is_none_or(|max| max == 0 || u64::from(n) <= max)
                    };
                    c.id.is_none_or(|id| p["id"].as_u64().is_none_or(|v| v == u64::from(id)))
                        && c.depth.is_none_or(|d| {
                            !matches!(d, 8 | 10 | 12)
                                || p["depths"]
                                    .as_u64()
                                    .is_none_or(|mask| mask == 0 || mask & (1 << d) != 0)
                        })
                        && within("width", w)
                        && within("height", h)
                })
        })
    }
}

/// Denials and progress belong to the document that observed them. A recovery
/// is carried across reloads only in this tab, for this origin and renderer.
#[derive(Default)]
pub struct Document {
    denied: BTreeSet<&'static str>,
    last_denial: Option<Instant>,
    stall: Option<(u64, f64, Instant, Instant)>,
}
pub struct Tab {
    pub policy: Policy,
    relaxed: HashMap<String, BTreeSet<&'static str>>,
}
impl Tab {
    pub fn new(policy: Policy) -> Self {
        Self {
            policy,
            relaxed: Default::default(),
        }
    }
    fn denied(&self, origin: &str, mime: &str, width: u32, height: u32) -> Option<&'static str> {
        if !self.policy.filtered(origin) {
            return None;
        }
        let mime = mime.to_ascii_lowercase();
        let kind = mime.split(';').next()?.trim();
        if kind.starts_with("audio/") {
            return None;
        }
        let tokens = parameter(&mime, "codecs").or_else(|| kind.strip_prefix("video/"))?;
        tokens
            .split(',')
            .filter_map(|token| codec(token, &mime))
            .find(|c| {
                !self
                    .relaxed
                    .get(origin)
                    .is_some_and(|s| s.contains(c.family))
                    && !self.policy.supports(c, width, height)
            })
            .map(|c| c.family)
    }
    pub fn reject(
        &self,
        doc: &mut Document,
        origin: &str,
        mime: &str,
        width: u32,
        height: u32,
    ) -> bool {
        if let Some(f) = self.denied(origin, mime, width, height) {
            doc.denied.insert(f);
            doc.last_denial = Some(Instant::now());
            true
        } else {
            false
        }
    }
    pub fn failure(&mut self, doc: &mut Document, origin: &str) -> bool {
        if self
            .policy
            .sites
            .get(origin)
            .copied()
            .unwrap_or(self.policy.mode)
            != 0
            || self.relaxed.contains_key(origin)
            || doc.denied.is_empty()
            || doc
                .last_denial
                .is_none_or(|t| t.elapsed() > Duration::from_secs(90))
        {
            return false;
        }
        self.relaxed
            .insert(origin.to_owned(), std::mem::take(&mut doc.denied));
        true
    }
    pub fn progress(
        &mut self,
        doc: &mut Document,
        origin: &str,
        element: u64,
        position: f64,
    ) -> bool {
        doc.progress(element, position, Instant::now()) && self.failure(doc, origin)
    }
    /// Modify local offers/answers only. Do not remove the last primary
    /// codec, touch audio or rewrite unmapped payloads.
    pub fn sdp(&self, origin: &str, sdp: &str) -> Option<String> {
        if !self.policy.filtered(origin) {
            return None;
        }
        let nl = if sdp.contains("\r\n") { "\r\n" } else { "\n" };
        let mut lines = Vec::new();
        let all: Vec<_> = sdp.lines().collect();
        let mut i = 0;
        let mut changed = false;
        while i < all.len() {
            let line = all[i];
            i += 1;
            if !line.starts_with("m=video ") {
                lines.push(line.to_string());
                continue;
            }
            let start = i;
            while i < all.len() && !all[i].starts_with("m=") {
                i += 1;
            }
            let section = &all[start..i];
            let payload = |s: &str| {
                s.split_once(':')?
                    .1
                    .split_whitespace()
                    .next()
                    .and_then(|n| n.parse::<u8>().ok())
            };
            let mut drop = BTreeSet::new();
            let mut keep = false;
            for l in section.iter().filter(|l| l.starts_with("a=rtpmap:")) {
                let pt = payload(l)?;
                let name = l
                    .split_whitespace()
                    .nth(1)?
                    .split('/')
                    .next()?
                    .to_ascii_lowercase();
                if matches!(name.as_str(), "rtx" | "red" | "ulpfec" | "flexfec-03") {
                    continue;
                }
                let fmtp = section
                    .iter()
                    .find(|f| f.starts_with("a=fmtp:") && payload(f) == Some(pt))
                    .and_then(|f| f.split_once(' '))
                    .map_or("", |(_, p)| p);
                if self
                    .denied(origin, &format!("video/{name};{fmtp}"), 0, 0)
                    .is_some()
                {
                    drop.insert(pt);
                } else {
                    keep = true;
                }
            }
            if drop.is_empty() || !keep {
                lines.push(line.to_string());
                lines.extend(section.iter().map(|s| s.to_string()));
                continue;
            }
            for l in section.iter().filter(|l| l.starts_with("a=fmtp:")) {
                if let Some(pt) = payload(l)
                    && let Some(base) = l
                        .split([' ', ';'])
                        .find_map(|p| p.strip_prefix("apt=")?.parse::<u8>().ok())
                    && drop.contains(&base)
                {
                    drop.insert(pt);
                }
            }
            let mut tokens: Vec<_> = line.split_whitespace().collect();
            if tokens.len() < 4 {
                return None;
            }
            let mut header = tokens.drain(..3).collect::<Vec<_>>();
            header.extend(
                tokens
                    .into_iter()
                    .filter(|p| !p.parse::<u8>().is_ok_and(|pt| drop.contains(&pt))),
            );
            if header.len() <= 3 {
                return None;
            }
            changed = true;
            lines.push(header.join(" "));
            for l in section {
                if ["a=rtpmap:", "a=rtcp-fb:", "a=fmtp:"]
                    .iter()
                    .any(|p| l.starts_with(p))
                    && payload(l).is_some_and(|pt| drop.contains(&pt))
                {
                    continue;
                }
                lines.push(l.to_string());
            }
        }
        changed.then(|| lines.join(nl) + if sdp.ends_with('\n') { nl } else { "" })
    }
}
impl Document {
    fn progress(&mut self, element: u64, position: f64, now: Instant) -> bool {
        if !position.is_finite() || position < 0. || self.denied.is_empty() {
            self.stall = None;
            return false;
        }
        if let Some((id, last, start, prev)) = self.stall
            && id == element
            && (last - position).abs() < 0.001
            && now.duration_since(prev) < Duration::from_secs(2)
        {
            self.stall = Some((id, last, start, now));
            return now.duration_since(start) >= Duration::from_secs(12);
        }
        self.stall = Some((element, position, now, now));
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SITE: &str = "https://news.test";
    fn tab() -> Tab {
        let mut p = Policy::from_devices(
            &json!({"devices":[{"kind":"v4l2-mem2m","codecs":{"h264":[],"vp9.0":[],"av01":[]},"profiles":[{"family":"h264","id":100,"width":1920,"height":1080},{"family":"av01","id":0,"depths":256}]}]}),
        );
        p.sites.insert("https://off.test".into(), 2);
        p.sites.insert("https://strict.test".into(), 1);
        Tab::new(p)
    }
    #[test]
    fn constraints() {
        let t = tab();
        for m in [
            "video/webm; codecs=\"vp09.02.51.10\"",
            "video/mp4;codecs=av01.0.08M.10",
            "video/h265",
            "video/VP9;profile-id=2",
            "video/mp4;codecs=avc1.42E01E",
        ] {
            assert!(t.denied(SITE, m, 0, 0).is_some(), "{m}");
            assert!(t.denied("https://off.test", m, 0, 0).is_none());
        }
        for m in [
            "video/mp4;codecs=\"avc1.640028,mp4a.40.2\"",
            "video/x-mystery",
            "video/VP9",
            "video/VP8",
            "audio/mp4;codecs=av01",
            "video/webm;xcodecs=hevc",
            "video/mp4;codecs=av01.0.08M.08",
        ] {
            assert!(t.denied(SITE, m, 1920, 1080).is_none(), "{m}");
        }
        assert!(
            t.denied(SITE, "video/mp4;codecs=avc1.640028", 3840, 2160)
                .is_some()
        );
    }
    #[test]
    fn adaptive_only_after_denial() {
        let mut t = tab();
        let mut d = Document::default();
        assert!(!t.failure(&mut d, SITE));
        assert!(t.reject(&mut d, SITE, "video/H265", 0, 0));
        assert!(!t.failure(&mut d, "https://strict.test"));
        assert!(t.failure(&mut d, SITE));
        assert!(!t.reject(&mut d, SITE, "video/H265", 0, 0));
        assert!(t.reject(&mut d, SITE, "video/VP9;profile-id=2", 0, 0));
        assert!(!t.failure(&mut d, SITE));
        assert!(t.reject(&mut d, "https://other.test", "video/H265", 0, 0));
    }
    #[test]
    fn stalled_video_requires_continuous_evidence() {
        let mut d = Document::default();
        d.denied.insert("av01");
        let start = Instant::now();
        for i in 0..=12 {
            assert_eq!(d.progress(1, 2., start + Duration::from_secs(i)), i == 12);
        }
        assert!(!d.progress(1, 2., start + Duration::from_secs(15)));
        assert!(!d.progress(1, -1., start + Duration::from_secs(16)));
    }
    #[test]
    fn local_video_sdp_prunes_dependent_rtx() {
        let t = tab();
        let s = "v=0\r\nm=video 9 RTP/SAVPF 96 97 98\r\na=rtpmap:96 VP8/90000\r\na=rtpmap:97 H265/90000\r\na=rtpmap:98 rtx/90000\r\na=fmtp:98 apt=97\r\na=rtcp-fb:97 nack\r\nm=audio 9 RTP/SAVPF 97\r\na=rtpmap:97 opus/48000/2\r\n";
        let out = t.sdp(SITE, s).unwrap();
        assert!(
            out.contains("SAVPF 96\r\n")
                && !out.contains("H265")
                && !out.contains("rtx")
                && out.contains("97 opus")
        );
        assert!(t.sdp(SITE, &s.replace("VP8", "H265")).is_none());
    }
}
