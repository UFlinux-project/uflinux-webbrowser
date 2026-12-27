//! Browser-owned state. CEF profiles live separately under the same XDG data root.
pub mod legacy;
use rusqlite::{Connection, Result, params};
use std::path::{Path, PathBuf};
use url::Url;

const DOMAIN: &str = "uflinux-webbrowser";

pub fn locale() {
    gettextrs::setlocale(gettextrs::LocaleCategory::LcAll, "");
    let _ = gettextrs::bindtextdomain(
        DOMAIN,
        std::env::var("UFLINUX_WEBBROWSER_LOCALEDIR").unwrap_or_else(|_| {
            option_env!("LOCALEDIR")
                .unwrap_or("/usr/share/locale")
                .to_owned()
        }),
    );
    let _ = gettextrs::bind_textdomain_codeset(DOMAIN, "UTF-8");
}
pub fn tr(msg: &str) -> String {
    gettextrs::dgettext(DOMAIN, msg)
}
pub fn trn(one: &str, many: &str, n: u32) -> String {
    gettextrs::dngettext(DOMAIN, one, many, n)
}
pub fn trc(context: &str, msg: &str) -> String {
    let k = format!("{context}\x04{msg}");
    let s = tr(&k);
    if s == k { msg.into() } else { s }
}
pub const fn mark(msg: &'static str) -> &'static str {
    msg
}

pub fn data_root() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").expect("HOME")).join(".local/share")
        })
        .join(DOMAIN)
}

pub const DEFAULT_ENGINE: usize = 1;
pub const ENGINES: [(&str, &str); 3] = [
    ("DuckDuckGo", "https://duckduckgo.com/"),
    ("Google", "https://www.google.com/search"),
    ("Bing", "https://www.bing.com/search"),
];

pub fn web_url(s: &str) -> Option<Url> {
    Url::parse(s).ok().filter(|u| {
        matches!(u.scheme(), "http" | "https")
            && u.has_host()
            && u.username().is_empty()
            && u.password().is_none()
    })
}
pub fn address(input: &str, engine: usize) -> Option<Url> {
    let s = input.trim();
    if s.is_empty() || s.chars().any(char::is_control) {
        return None;
    }
    if let Some(u) = web_url(s) {
        return Some(u);
    }
    if !s.contains(char::is_whitespace) {
        let host = s.split('/').next()?;
        if (host.contains('.')
            || host.starts_with('[')
            || host.split(':').next() == Some("localhost"))
            && !s.contains("://")
            && !host.contains('@')
            && let Some(url) = web_url(&format!("https://{s}"))
        {
            return Some(url);
        }
        if Url::parse(s).is_ok() {
            return None;
        }
    }
    let mut url = Url::parse(ENGINES.get(engine).unwrap_or(&ENGINES[DEFAULT_ENGINE]).1).ok()?;
    url.query_pairs_mut().append_pair("q", s);
    Some(url)
}
pub fn local_document(s: &str) -> Option<Url> {
    let path = if let Ok(u) = Url::parse(s) {
        u.to_file_path().ok()?
    } else {
        PathBuf::from(s)
    };
    if !path.is_file() {
        return None;
    }
    Url::from_file_path(path.canonicalize().ok()?).ok()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub uri: String,
    pub title: String,
}

#[derive(Default, Debug, Clone)]
pub struct Download {
    pub id: String,
    pub path: String,
    pub name: String,
    pub site: String,
    pub source: String,
    pub mime: String,
    pub started: i64,
    pub updated: i64,
    pub received: i64,
    pub total: i64,
    pub state: String,
}
/// Cancellation is per read operation. A late cancellation must never interrupt a write.
#[derive(Clone, Default)]
pub struct ReadRequest(std::sync::Arc<std::sync::Mutex<(bool, Option<rusqlite::InterruptHandle>)>>);
impl ReadRequest {
    pub fn cancel(&self) {
        let mut state = self.0.lock().unwrap();
        state.0 = true;
        if let Some(handle) = &state.1 {
            handle.interrupt();
        }
    }
    pub fn reader(&self, path: &Path) -> Result<Store> {
        let store = Store::reader(path)?;
        let mut state = self.0.lock().unwrap();
        if state.0 {
            return Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_INTERRUPT),
                None,
            ));
        }
        state.1 = Some(store.0.get_interrupt_handle());
        Ok(store)
    }
}
#[derive(Default)]
pub struct TransferPage {
    pub rows: Vec<Download>,
    pub next: Option<(i64, i64)>,
    pub completed: bool,
}
pub struct Store(Connection, std::cell::Cell<bool>);
impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let db = Self::bootstrap(path)?;
        db.recover()?;
        db.index()?;
        Ok(db)
    }

    /// The window can read settings and app IDs without scanning old transfers.
    pub fn bootstrap(path: &Path) -> Result<Self> {
        let db = Connection::open(path)?;
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA cache_size=-512;
         CREATE TABLE IF NOT EXISTS pages(uri TEXT PRIMARY KEY, title TEXT NOT NULL, visited INTEGER, favorite INTEGER DEFAULT 0);
         CREATE TABLE IF NOT EXISTS settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS apps(id TEXT PRIMARY KEY, uri TEXT NOT NULL, title TEXT NOT NULL);
         ")?;
        Ok(Self(db, false.into()))
    }

    pub fn reader(path: &Path) -> Result<Self> {
        let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        db.execute_batch("PRAGMA cache_size=-512;")?;
        Ok(Self(db, true.into()))
    }

    pub fn index(&self) -> Result<()> {
        self.0.execute_batch(
            "
         CREATE INDEX IF NOT EXISTS recent ON pages(visited) WHERE visited IS NOT NULL;
         CREATE INDEX IF NOT EXISTS starred ON pages(visited) WHERE favorite=1;
         CREATE INDEX IF NOT EXISTS transfer_time ON transfers(started);",
        )
    }

    // Only the owning session runs crash recovery, never a read worker.
    pub fn recover(&self) -> Result<()> {
        if self.1.get() {
            return Ok(());
        }
        let tx = self.0.unchecked_transaction()?;
        tx.execute_batch("
         CREATE TABLE IF NOT EXISTS downloads(path TEXT PRIMARY KEY, at INTEGER);
         CREATE TABLE IF NOT EXISTS transfers(id TEXT PRIMARY KEY,path TEXT,name TEXT,site TEXT,source TEXT,mime TEXT,started INTEGER,updated INTEGER,received INTEGER,total INTEGER,state TEXT);
         INSERT INTO transfers SELECT lower(hex(randomblob(16))),path,'','','','',at,at,0,0,'complete' FROM downloads;
         DELETE FROM downloads;
         UPDATE transfers SET state='-1' WHERE state='active';
         ")?;
        tx.commit()?;
        self.1.set(true);
        Ok(())
    }
    pub fn set(&self, k: &str, v: &str) -> Result<()> {
        self.0
            .execute("INSERT OR REPLACE INTO settings VALUES(?1,?2)", [k, v])?;
        Ok(())
    }
    pub fn get(&self, k: &str) -> Option<String> {
        self.0
            .query_row("SELECT value FROM settings WHERE key=?1", [k], |r| r.get(0))
            .ok()
    }
    pub fn visit(&self, uri: &str, title: &str) -> Result<()> {
        if web_url(uri).is_none() {
            return Ok(());
        }
        self.0.execute(
            "INSERT INTO pages(uri,title,visited) VALUES(?1,?2,unixepoch())
         ON CONFLICT(uri) DO UPDATE SET title=excluded.title, visited=excluded.visited",
            [uri, title],
        )?;
        Ok(())
    }
    // A cached history navigation can finish before Chromium supplies the title.
    // Updating that title must never restore a cleared history entry.
    pub fn retitle(&self, uri: &str, title: &str) -> Result<()> {
        self.0.execute(
            "UPDATE pages SET title=?2 WHERE uri=?1 AND visited IS NOT NULL AND title<>?2",
            [uri, title],
        )?;
        Ok(())
    }
    pub fn favorite(&self, uri: &str) -> bool {
        self.0
            .query_row("SELECT favorite FROM pages WHERE uri=?1", [uri], |r| {
                r.get(0)
            })
            .unwrap_or(false)
    }
    pub fn toggle(&self, uri: &str, title: &str) -> Result<()> {
        if web_url(uri).is_none() {
            return Ok(());
        }
        self.0.execute(
            "INSERT INTO pages(uri,title,favorite) VALUES(?1,?2,1)
         ON CONFLICT(uri) DO UPDATE SET favorite=1-favorite, title=excluded.title",
            [uri, title],
        )?;
        Ok(())
    }
    pub fn pages(&self, bookmarks: bool, query: &str, limit: usize) -> Result<Vec<Entry>> {
        let entry = |r: &rusqlite::Row<'_>| {
            Ok(Entry {
                uri: r.get(0)?,
                title: r.get(1)?,
            })
        };
        // Walk only the requested prefix in reverse index order, including rowid ties.
        // For substring searches with few matches, retain the sequential scan.
        if query.is_empty() {
            let sql = if bookmarks {
                "SELECT uri,title FROM pages WHERE favorite=1 ORDER BY visited DESC,rowid DESC LIMIT ?1"
            } else {
                "SELECT uri,title FROM pages WHERE visited IS NOT NULL ORDER BY visited DESC,rowid DESC LIMIT ?1"
            };
            return self.0.prepare(sql)?.query_map([limit], entry)?.collect();
        }
        let mut stmt = self.0.prepare(
            "SELECT uri,title FROM pages
          WHERE (CASE WHEN ?1 THEN favorite ELSE visited IS NOT NULL END)
          AND instr(lower(uri||' '||title),lower(?2))>0 ORDER BY visited DESC,rowid DESC LIMIT ?3",
        )?;
        stmt.query_map(params![bookmarks, query, limit], entry)?
            .collect()
    }
    pub fn clear_history(&self) -> Result<()> {
        self.recover()?;
        self.0.execute_batch(
            "BEGIN; DELETE FROM pages WHERE favorite=0; UPDATE pages SET visited=NULL;
        DELETE FROM transfers WHERE state!='active'; DELETE FROM settings WHERE key='session'; COMMIT;",
        )
    }
    pub fn record_download(&self, d: &Download) -> Result<()> {
        self.recover()?;
        self.0.execute(
            "INSERT OR REPLACE INTO transfers VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
            params![
                d.id, d.path, d.name, d.site, d.source, d.mime, d.started, d.updated, d.received,
                d.total, d.state
            ],
        )?;
        Ok(())
    }
    pub fn remove_download(&self, id: &str) -> Result<()> {
        self.recover()?;
        self.0.execute("DELETE FROM transfers WHERE id=?1", [id])?;
        Ok(())
    }
    pub fn downloads(&self) -> Result<Vec<Download>> {
        self.recover()?;
        self.download_list(-1)
    }
    pub fn recent_downloads(&self) -> Result<Vec<Download>> {
        self.download_list(6)
    }
    pub fn clear_completed(&self) -> Result<()> {
        self.recover()?;
        self.0
            .execute("DELETE FROM transfers WHERE state='complete'", [])?;
        Ok(())
    }
    fn download(r: &rusqlite::Row<'_>) -> Result<Download> {
        Ok(Download {
            id: r.get(0)?,
            path: r.get(1)?,
            name: r.get(2)?,
            site: r.get(3)?,
            source: r.get(4)?,
            mime: r.get(5)?,
            started: r.get(6)?,
            updated: r.get(7)?,
            received: r.get(8)?,
            total: r.get(9)?,
            state: r.get(10)?,
        })
    }
    fn download_list(&self, limit: i64) -> Result<Vec<Download>> {
        self.0.prepare("SELECT * FROM transfers WHERE (?1<0 OR state!='active') ORDER BY started DESC,rowid DESC LIMIT ?1")?
            .query_map([limit], Self::download)?.collect()
    }
    /// Keyset pagination keeps ties stable, including migrated downloads.
    pub fn transfer_page(
        &self,
        query: &str,
        failed: Option<bool>,
        cursor: Option<(i64, i64)>,
    ) -> Result<TransferPage> {
        let mut page = TransferPage {
            completed: self.0.query_row(
                "SELECT EXISTS(SELECT 1 FROM transfers WHERE state='complete')",
                [],
                |r| r.get(0),
            )?,
            ..Default::default()
        };
        let mut stmt=self.0.prepare("SELECT *,rowid FROM transfers WHERE (started,rowid)<(?1,?2)
            AND state!='active' AND (?3 IS NULL OR (?3=0 AND state='complete') OR (?3=1 AND state NOT IN ('complete','cancelled')))
            ORDER BY started DESC,rowid DESC")?;
        let (at, row) = cursor.unwrap_or((i64::MAX, i64::MAX));
        let mut rows = stmt.query(params![at, row, failed])?;
        let mut last = None;
        while let Some(r) = rows.next()? {
            let mut item = Self::download(r)?;
            if item.name.is_empty() {
                item.name = Path::new(&item.path)
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into();
            }
            if !query.is_empty()
                && !item.name.to_lowercase().contains(query)
                && !item.site.to_lowercase().contains(query)
            {
                continue;
            }
            if page.rows.len() == 40 {
                page.next = last;
                break;
            }
            last = Some((item.started, r.get(11)?));
            page.rows.push(item);
        }
        Ok(page)
    }
    pub fn put_app(&self, id: &str, e: &Entry) -> Result<()> {
        self.0.execute(
            "INSERT OR REPLACE INTO apps VALUES(?1,?2,?3)",
            [id, &e.uri, &e.title],
        )?;
        Ok(())
    }
    pub fn remove_app(&self, id: &str) -> Result<()> {
        self.0.execute("DELETE FROM apps WHERE id=?1", [id])?;
        Ok(())
    }
    pub fn app(&self, id: &str) -> Result<Entry> {
        self.0
            .query_row("SELECT uri,title FROM apps WHERE id=?1", [id], |r| {
                Ok(Entry {
                    uri: r.get(0)?,
                    title: r.get(1)?,
                })
            })
    }
    pub fn apps(&self) -> Result<Vec<(String, Entry)>> {
        self.0
            .prepare("SELECT id,uri,title FROM apps ORDER BY title")?
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    Entry {
                        uri: r.get(1)?,
                        title: r.get(2)?,
                    },
                ))
            })?
            .collect()
    }
}

pub fn memory_kib(key: &str) -> Option<u64> {
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    info.lines()
        .find_map(|s| s.strip_prefix(key)?.split_whitespace().next()?.parse().ok())
}
fn groups() -> Vec<PathBuf> {
    // A user service can be constrained by any parent slice. A container
    // may instead mount its cgroup as the root of the filesystem.
    let root = Path::new("/sys/fs/cgroup");
    let membership = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
    let relative = membership
        .lines()
        .find_map(|s| s.strip_prefix("0::/"))
        .unwrap_or("");
    let group = if Path::new(relative)
        .components()
        .all(|c| matches!(c, std::path::Component::Normal(_)))
    {
        root.join(relative)
    } else {
        root.to_owned()
    };
    group
        .ancestors()
        .take_while(|dir| dir.starts_with(root))
        .map(Path::to_owned)
        .collect()
}
pub fn constrained() -> bool {
    let limit = groups().into_iter().filter_map(|dir| {
        std::fs::read_to_string(dir.join("memory.max"))
            .ok()?
            .trim()
            .parse::<u64>()
            .ok()
            .map(|bytes| bytes / 1024)
    });
    memory_kib("MemTotal:")
        .into_iter()
        .chain(limit)
        .min()
        .is_some_and(|x| x <= 2 * 1024 * 1024)
}

// Include reclaimable file pages when a parent slice has a finite limit.
pub fn available_kib() -> Option<u64> {
    let limits = groups().into_iter().filter_map(|dir| {
        let read = |name| {
            std::fs::read_to_string(dir.join(name))
                .ok()?
                .trim()
                .parse::<u64>()
                .ok()
        };
        let limit = read("memory.max")?;
        let current = read("memory.current")?;
        let files = std::fs::read_to_string(dir.join("memory.stat"))
            .ok()?
            .lines()
            .find_map(|line| line.strip_prefix("inactive_file ")?.parse::<u64>().ok())?;
        Some(limit.saturating_sub(current.saturating_sub(files)) / 1024)
    });
    limits.chain(memory_kib("MemAvailable:")).min()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn destinations() {
        for engine in [DEFAULT_ENGINE, usize::MAX] {
            assert_eq!(
                address("a b", engine).unwrap().as_str(),
                "https://www.google.com/search?q=a+b"
            );
        }
        assert_eq!(
            address("localhost:8020/x", 0).unwrap().as_str(),
            "https://localhost:8020/x"
        );
        assert_eq!(
            address("uflinux.org", 0).unwrap().as_str(),
            "https://uflinux.org/"
        );
        assert!(
            address("a b&c", 0)
                .unwrap()
                .as_str()
                .ends_with("?q=a+b%26c")
        );
        for bad in [
            "javascript:alert(0)",
            "chrome://settings",
            "data:text/html,test",
            "https://a@b.org",
            "file:///etc/passwd",
        ] {
            assert!(address(bad, 0).is_none(), "{bad}");
        }
    }
    #[test]
    fn download_migration_and_recovery() {
        let path = std::env::temp_dir().join(format!("browser-transfer-{}", std::process::id()));
        Connection::open(&path).unwrap().execute_batch("CREATE TABLE downloads(path TEXT PRIMARY KEY, at INTEGER);INSERT INTO downloads VALUES('/old',1)").unwrap();
        let db = Store::open(&path).unwrap();
        db.record_download(&Download {
            id: "new".into(),
            started: 2,
            state: "active".into(),
            ..Default::default()
        })
        .unwrap();
        drop(db);
        let db = Store::open(&path).unwrap();
        let rows = db.downloads().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].path, "/old");
        assert_eq!(rows[0].state, "-1");
        db.remove_download("new").unwrap();
        assert_eq!(db.downloads().unwrap().len(), 1);
        drop(db);
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn read_workers_never_interrupt_a_live_transfer() {
        let path = std::env::temp_dir().join(format!("browser-reader-{}", std::process::id()));
        let db = Store::bootstrap(&path).unwrap();
        db.record_download(&Download {
            id: "active".into(),
            state: "active".into(),
            ..Default::default()
        })
        .unwrap();
        let request = ReadRequest::default();
        let reader = request.reader(&path).unwrap();
        assert!(reader.recent_downloads().unwrap().is_empty());
        request.cancel();
        assert!(request.reader(&path).is_err());
        db.recover().unwrap();
        assert_eq!(db.downloads().unwrap()[0].state, "active");
        drop(reader);
        drop(db);
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn transfers_page_ties_search_and_bulk_clear() {
        let db = Store::open(Path::new(":memory:")).unwrap();
        for n in 0..95 {
            db.record_download(&Download {
                id: n.to_string(),
                path: format!("/tmp/Řádek-{n}"),
                started: n / 60,
                state: "complete".into(),
                ..Default::default()
            })
            .unwrap();
        }
        let mut ids = Vec::new();
        let mut cursor = None;
        loop {
            let page = db.transfer_page("", None, cursor).unwrap();
            assert!(page.rows.len() <= 40);
            ids.extend(page.rows.into_iter().map(|d| d.id));
            cursor = page.next;
            if cursor.is_none() {
                break;
            }
        }
        assert_eq!(
            ids,
            (0..95).rev().map(|i| i.to_string()).collect::<Vec<_>>()
        );
        assert_eq!(db.recent_downloads().unwrap().len(), 6);
        assert_eq!(
            db.transfer_page("řádek-0", Some(false), None).unwrap().rows[0].id,
            "0"
        );
        for state in ["-1", "active", "cancelled"] {
            db.record_download(&Download {
                id: state.into(),
                state: state.into(),
                ..Default::default()
            })
            .unwrap();
        }
        db.clear_completed().unwrap();
        assert_eq!(db.downloads().unwrap().len(), 3);
        assert_eq!(
            db.transfer_page("", Some(true), None).unwrap().rows.len(),
            1
        );
        assert!(!db.transfer_page("", None, None).unwrap().completed);
    }
    #[test]
    fn recent_pages_keep_ties_and_unvisited_bookmarks() {
        let db = Store::open(Path::new(":memory:")).unwrap();
        db.0.execute_batch(
            "INSERT INTO pages VALUES
            ('https://a.test/', 'Alpha', 4, 1),
            ('https://b.test/', 'Beta', 4, 1),
            ('https://c.test/', 'Other', 5, 0),
            ('https://d.test/', 'Saved', NULL, 1);",
        )
        .unwrap();
        let titles = |bookmarks, query: &str, limit| {
            db.pages(bookmarks, query, limit)
                .unwrap()
                .into_iter()
                .map(|entry| entry.title)
                .collect::<Vec<_>>()
        };
        assert_eq!(titles(false, "", 2), ["Other", "Beta"]);
        assert_eq!(titles(true, "", 3), ["Beta", "Alpha", "Saved"]);
        assert_eq!(titles(false, "ALP", 4), ["Alpha"]);
        assert_eq!(titles(true, "D.TEST", 4), ["Saved"]);
        assert!(titles(false, "saved", 4).is_empty());
        assert!(titles(true, "", 0).is_empty());
        db.clear_history().unwrap();
        assert_eq!(titles(true, "", 4), ["Saved", "Beta", "Alpha"]);
    }
    #[test]
    fn privacy() {
        let db = Store::open(Path::new(":memory:")).unwrap();
        let uri = "https://example.org/";
        db.visit(uri, "one").unwrap();
        db.toggle(uri, "one").unwrap();
        db.retitle(uri, "two").unwrap();
        db.visit("file:///private", "secret").unwrap();
        assert_eq!(db.pages(false, "", 10).unwrap().len(), 1);
        db.clear_history().unwrap();
        db.retitle(uri, "after").unwrap();
        assert!(db.pages(false, "", 10).unwrap().is_empty());
        assert_eq!(db.pages(true, "two", 10).unwrap().len(), 1);
        assert!(db.favorite(uri));
    }
}
