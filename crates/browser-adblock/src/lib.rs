//! Shared request and cosmetic filtering. No GTK, CEF, or browsing history here.
use adblock::{
    Engine,
    lists::{FilterSet, ParseOptions, parse_filter},
    request::Request,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use url::Url;

mod lists;
pub mod youtube;
pub use lists::{BUILT_INS, ListStatus, load, refresh, status};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub enabled: bool,
    pub cosmetic: bool,
    pub automatic: bool,
    pub lists: BTreeSet<String>,
    pub custom: BTreeSet<String>,
    pub rules: String,
    pub exceptions: BTreeSet<String>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: true,
            cosmetic: true,
            automatic: true,
            lists: BUILT_INS[..2].iter().map(|(_, u)| u.to_string()).collect(),
            custom: Default::default(),
            rules: String::new(),
            exceptions: Default::default(),
        }
    }
}

pub fn subscription(text: &str) -> Option<String> {
    let url = Url::parse(text.trim()).ok()?;
    (url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && url.as_str().len() <= 2048)
        .then(|| url.into())
}

pub fn host(text: &str) -> Option<String> {
    let text = text.trim();
    let url = if text.contains("://") {
        Url::parse(text)
    } else {
        Url::parse(&format!("https://{text}"))
    }
    .ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    let h = url.host_str()?.trim_end_matches('.');
    (!h.is_empty() && !h.contains('*')).then(|| h.to_owned())
}

fn supported(line: &str) -> bool {
    !["##+js(", "#%#", "#$#", ":style(", ":remove(", "#?#", "##^"]
        .iter()
        .any(|s| line.contains(s))
        && parse_filter(line, false, ParseOptions::default()).is_ok()
}
pub fn invalid_line(text: &str) -> Option<usize> {
    text.lines().enumerate().find_map(|(i, l)| {
        let l = l.trim();
        (!l.is_empty()
            && !l.starts_with('!')
            && !(l.starts_with("[Adblock") && l.ends_with(']'))
            && !supported(l))
        .then_some(i + 1)
    })
}

pub struct Blocker {
    engine: Engine,
    generic: Vec<String>,
    generic_css: String,
}

fn css<'a>(selectors: impl IntoIterator<Item = &'a String>) -> String {
    const HIDE: &str = "{display:none!important}\n";
    let mut css = String::new();
    let mut simple = String::new();
    let mut grouped = 0;
    for s in selectors {
        // Only CSS selectors, never declarations, imports, scriptlets or procedural actions.
        if s.contains(['{', '}', '@', ';']) || s.contains("/*") || s.len() > 4096 {
            continue;
        }
        // Group the thousands of simple class/id selectors into bounded
        // comma lists. Keep complex selectors separate so unsupported CSS
        // syntax cannot invalidate an unrelated selector.
        if let Some(name) = s.strip_prefix(['.', '#'])
            && name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            if grouped > 0 {
                simple.push(',');
            }
            simple.push_str(s);
            grouped += 1;
            if grouped == 128 {
                simple.push_str(HIDE);
                grouped = 0;
            }
        } else {
            css.push_str(s);
            css.push_str(HIDE);
        }
    }
    if grouped > 0 {
        simple.push_str(HIDE);
    }
    css.push_str(&simple);
    css
}

impl Blocker {
    fn new(engine: Engine, generic: Vec<String>) -> Self {
        let generic_css = css(&generic);
        Self {
            engine,
            generic,
            generic_css,
        }
    }
    fn compile(texts: Vec<String>) -> Self {
        let mut set = FilterSet::new(false);
        let mut classes = BTreeSet::new();
        let mut ids = BTreeSet::new();
        for text in texts {
            // Ask the engine for eligible generic selectors once. No DOM scraping
            // or mutation observers are needed when elements appear after load.
            for line in text.lines().filter_map(|s| s.trim().strip_prefix("##")) {
                let (out, tail) = if let Some(s) = line.strip_prefix('.') {
                    (&mut classes, s)
                } else if let Some(s) = line.strip_prefix('#') {
                    (&mut ids, s)
                } else {
                    continue;
                };
                let key = tail
                    .split(|c: char| !(c.is_alphanumeric() || matches!(c, '-' | '_')))
                    .next()
                    .unwrap_or("");
                if !key.is_empty() {
                    out.insert(key.to_owned());
                }
            }
            set.add_filter_list(text, ParseOptions::default());
        }
        let engine = Engine::new_with_filter_set(set);
        let generic = engine.hidden_class_id_selectors(classes, ids, &Default::default());
        Self::new(engine, generic)
    }
    pub fn blocks(&self, url: &str, source: &str, kind: &str, method: &str) -> bool {
        if kind == "document"
            || !(url.starts_with("https://")
                || url.starts_with("http://")
                || url.starts_with("wss://")
                || url.starts_with("ws://"))
        {
            return false;
        }
        Request::new(url, source, kind, method)
            .is_ok_and(|r| self.engine.check_network_request(&r).should_block())
    }
    pub fn stylesheet(&self, url: &str) -> String {
        let r = self.engine.url_cosmetic_resources(url);
        let mut out = css(&r.hide_selectors);
        if !r.generichide {
            if r.exceptions.is_empty() {
                out.push_str(&self.generic_css)
            } else {
                out.push_str(&css(self
                    .generic
                    .iter()
                    .filter(|s| !r.exceptions.contains(*s))))
            }
        }
        out
    }
}
