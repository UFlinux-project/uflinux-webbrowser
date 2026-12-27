use super::*;
use flate2::read::GzDecoder;
use std::{
    fs,
    io::{self, Read, Write},
    path::Path,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

pub const BUILT_INS: &[(&str, &str)] = &[
    ("EasyList", "https://easylist.to/easylist/easylist.txt"),
    (
        "EasyPrivacy",
        "https://easylist.to/easylist/easyprivacy.txt",
    ),
    (
        "EasyList Czech and Slovak",
        "https://raw.githubusercontent.com/tomasko126/easylistczechandslovak/master/filters.txt",
    ),
    (
        "EasyList Germany",
        "https://easylist.to/easylistgermany/easylistgermany.txt",
    ),
    (
        "Liste FR",
        "https://easylist-downloads.adblockplus.org/liste_fr.txt",
    ),
];
const OFFLINE: [&[u8]; 2] = [
    include_bytes!("../lists/easylist.txt.gz"),
    include_bytes!("../lists/easyprivacy.txt.gz"),
];
const MAX: usize = 16 * 1024 * 1024;
const INTERVAL: u64 = 4 * 86400;

fn key(url: &str) -> String {
    format!("{:x}", Sha256::digest(url))
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    fs::create_dir_all(path.parent().unwrap())?;
    let tmp = path.with_extension(format!(
        "{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut f = fs::File::create_new(&tmp)?;
    let result = f.write_all(data).and_then(|_| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

#[derive(Default, Serialize, Deserialize)]
pub struct ListStatus {
    pub checked: u64,
    pub updated: u64,
    pub failed: bool,
}
pub fn status(dir: &Path, url: &str) -> ListStatus {
    fs::read(dir.join(key(url)).with_extension("json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn valid(text: &str, minimum: usize) -> bool {
    let s = text.trim_start_matches('\u{feff}').trim_start();
    !s.starts_with(['<', '{'])
        && !s.contains('\0')
        && s.lines()
            .filter(|l| {
                let l = l.trim();
                !l.starts_with('!')
                    && l.contains(['.', '^', '/', '|', '#', '*', '$'])
                    && supported(l)
            })
            .take(minimum)
            .count()
            == minimum
}

fn download(url: &str) -> Option<Vec<u8>> {
    let uri = subscription(url)?;
    let out = Command::new("curl")
        .args([
            "--disable",
            "--proto",
            "=https",
            "--location",
            "--max-redirs",
            "3",
            "--fail",
            "--silent",
            "--connect-timeout",
            "8",
            "--max-time",
            "30",
            "--max-filesize",
            &MAX.to_string(),
            "--",
            &uri,
        ])
        .output()
        .ok()?;
    let min = if BUILT_INS.iter().any(|(_, u)| *u == uri) {
        100
    } else {
        1
    };
    (out.status.success()
        && out.stdout.len() <= MAX
        && valid(std::str::from_utf8(&out.stdout).ok()?, min))
    .then_some(out.stdout)
}

/// Refresh on a worker. A failed transfer never replaces a working list.
pub fn refresh(dir: &Path, config: &Config, manual: bool) -> bool {
    refresh_with(dir, config, manual, download)
}
fn refresh_with(
    dir: &Path,
    config: &Config,
    manual: bool,
    fetch: impl Fn(&str) -> Option<Vec<u8>>,
) -> bool {
    let mut changed = false;
    for url in &config.lists {
        let mut state = status(dir, url);
        let interval = if state.failed { 3600 } else { INTERVAL };
        let time = now();
        if !manual
            && (!config.automatic
                || !config.enabled
                || (state.checked <= time && time - state.checked < interval))
        {
            continue;
        }
        let path = dir.join(key(url));
        state.checked = now();
        state.failed = true;
        if let Some(data) = fetch(url)
            && atomic(&path, &data).is_ok()
        {
            state.failed = false;
            state.updated = state.checked;
            changed = true;
        }
        let _ = atomic(
            &path.with_extension("json"),
            &serde_json::to_vec(&state).unwrap(),
        );
    }
    changed
}

// Only read locally compiled data. Invalidate on engine, rule or list changes.
fn restore(bytes: &[u8], key: &[u8]) -> Option<Blocker> {
    if bytes.get(..32)? != key || bytes.get(32..64)? != &Sha256::digest(bytes.get(64..)?)[..] {
        return None;
    }
    let len = u32::from_le_bytes(bytes.get(64..68)?.try_into().ok()?) as usize;
    let payload = &bytes[68..];
    let generic = serde_json::from_slice(payload.get(..len)?).ok()?;
    let mut engine = Engine::default();
    engine.deserialize(payload.get(len..)?).ok()?;
    Some(Blocker::new(engine, generic))
}
pub fn load(dir: &Path, config: &Config) -> Option<Blocker> {
    if !config.enabled {
        return None;
    }
    let mut sha = Sha256::new();
    sha.update(b"adblock-0.14.0-cache-v1");
    sha.update(Sha256::digest(&config.rules));
    let mut sources = Vec::new();
    for url in &config.lists {
        let data = fs::read(dir.join(key(url)))
            .ok()
            .filter(|b| b.len() <= MAX)
            .and_then(|b| String::from_utf8(b).ok())
            .filter(|s| valid(s, 1));
        if let Some(text) = data {
            sha.update(Sha256::digest(&text));
            sources.push(Ok(text));
        } else if let Some(i) = BUILT_INS[..2].iter().position(|(_, u)| u == url) {
            sha.update(Sha256::digest(OFFLINE[i]));
            sources.push(Err(OFFLINE[i]));
        }
    }
    let digest = sha.finalize();
    let path = dir.join("compiled");
    if let Ok(bytes) = fs::read(&path)
        && let Some(b) = restore(&bytes, &digest)
    {
        return Some(b);
    }
    let mut texts = vec![config.rules.clone()];
    for source in sources {
        texts.push(source.unwrap_or_else(|bytes| {
            let mut s = String::new();
            GzDecoder::new(bytes)
                .read_to_string(&mut s)
                .expect("packaged filter list");
            s
        }));
    }
    let blocker = Blocker::compile(texts);
    let generic = serde_json::to_vec(&blocker.generic).unwrap();
    let mut bytes = digest.to_vec();
    bytes.resize(64, 0);
    bytes.extend((generic.len() as u32).to_le_bytes());
    bytes.extend(generic);
    bytes.extend(blocker.engine.serialize());
    let checksum = Sha256::digest(&bytes[64..]);
    bytes[32..64].copy_from_slice(&checksum);
    let _ = atomic(&path, &bytes);
    Some(blocker)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offline_and_cached_filters_work() {
        let dir = std::env::temp_dir().join(format!("uf-ads-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let config = Config::default();
        for _ in 0..2 {
            let b = load(&dir, &config).unwrap();
            assert!(b.blocks(
                "https://googleads.g.doubleclick.net/pagead/ads",
                "https://example.org",
                "script",
                "GET"
            ));
            assert!(b.blocks(
                "https://www.google-analytics.com/analytics.js",
                "https://example.org",
                "script",
                "GET"
            ));
            assert!(!b.generic.is_empty());
            assert!(dir.join("compiled").exists());
        }
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn update_opt_out_and_fallback() {
        let dir = std::env::temp_dir().join(format!("uf-ads-update-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let url = "https://example.org/list";
        let mut cfg = Config {
            automatic: false,
            lists: BTreeSet::from([url.into()]),
            ..Config::default()
        };
        assert!(!refresh_with(&dir, &cfg, false, |_| panic!(
            "opt-out ignored"
        )));
        assert!(refresh_with(&dir, &cfg, true, |_| Some(
            b"||blocked.test^".to_vec()
        )));
        cfg.automatic = true;
        assert!(!refresh_with(&dir, &cfg, false, |_| panic!(
            "refreshed too early"
        )));
        assert!(!refresh_with(&dir, &cfg, true, |_| None));
        let info = status(&dir, url);
        assert!(info.failed && info.updated > 0);
        assert!(load(&dir, &cfg).unwrap().blocks(
            "https://blocked.test/x",
            "https://example.org",
            "image",
            "GET"
        ));
        fs::write(dir.join("compiled"), b"corrupt").unwrap();
        assert!(load(&dir, &cfg).unwrap().blocks(
            "https://blocked.test/x",
            "https://example.org",
            "image",
            "GET"
        ));
        cfg.lists.clear();
        assert!(!load(&dir, &cfg).unwrap().blocks(
            "https://blocked.test/x",
            "https://example.org",
            "image",
            "GET"
        ));
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn bad_subscriptions_are_rejected() {
        assert!(!valid("<html>error</html>", 1));
        assert!(!valid("! nothing", 1));
        assert!(valid("! Hello\n||example.org^", 1));
        for url in ["file:///etc/hosts", "http://host", "https://u:p@host"] {
            assert!(subscription(url).is_none());
        }
        assert_eq!(
            host("HTTPS://ExAmple.Org.:443/path").as_deref(),
            Some("example.org")
        );
        assert_eq!(invalid_line("! test\nexample.org##+js(foo)"), Some(2));
    }
    #[test]
    fn rule_scope_and_exceptions() {
        let b=Blocker::compile(vec!["||ads.test^$script,third-party\n@@||ads.test/allow.js\n##.banner\nsite.test#@#.banner\nsite.test##.local\nsite.test##+js(foo)".into()]);
        let site = "https://site.test";
        assert!(b.blocks("https://ads.test/a", site, "script", "GET"));
        assert!(!b.blocks("https://ads.test/allow.js", site, "script", "GET"));
        assert!(!b.blocks("https://ads.test/a", site, "image", "GET"));
        assert!(!b.blocks("https://ads.test/a", site, "document", "GET"));
        assert!(!b.stylesheet(site).contains(".banner"));
        assert!(b.stylesheet(site).contains(".local"));
        assert!(!b.stylesheet(site).contains("foo"));
        assert!(b.stylesheet("https://other.test").contains(".banner"));
    }
}
