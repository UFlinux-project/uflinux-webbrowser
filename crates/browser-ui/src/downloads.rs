use super::*;
use browser_engine::{DownloadState as State, SaveRequest, Transfer};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
mod panel;
use browser_core::Download;
pub(super) use panel::Indicator;
fn now() -> i64 {
    glib::real_time() / 1_000_000
}
fn directory(s: &Session) -> PathBuf {
    s.db.get("download-dir")
        .filter(|p| Path::new(p).is_absolute())
        .map(PathBuf::from)
        .or_else(|| glib::user_special_dir(glib::UserDirectory::Downloads))
        .unwrap_or_else(|| glib::home_dir().join("Downloads"))
}
fn retry_url(source: &str, get: bool) -> Option<String> {
    let mut url = web_url(source)?;
    if !get || url.query().is_some() {
        return None;
    }
    url.set_fragment(None);
    Some(url.into())
}
fn fresh() -> Download {
    Download {
        id: glib::uuid_string_random().into(),
        started: now(),
        updated: now(),
        state: "active".into(),
        ..Default::default()
    }
}
type Key = (u64, u32);
struct Entry {
    data: Download,
    unread: bool,
    scope: u64,
    // CEF stops sending download notifications once its host is destroyed.
    host: Option<View>,
    transfer: Option<Transfer>,
    reservation: Option<Reservation>,
    path: PathBuf,
}
#[derive(Default)]
pub(super) struct Downloads(RefCell<BTreeMap<Key, Entry>>);
struct Reservation(PathBuf, u64, u64);
impl Drop for Reservation {
    fn drop(&mut self) {
        if let Ok(m) = self.0.symlink_metadata()
            && m.dev() == self.1
            && m.ino() == self.2
            && m.len() == 0
        {
            let _ = fs::remove_file(&self.0);
        }
    }
}
fn filename(name: &str) -> String {
    Path::new(name)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.starts_with('.'))
        .unwrap_or("download")
        .replace(['\n', '\r', '\\'], "_")
}
fn reserve(dir: &Path, name: &str) -> std::io::Result<Reservation> {
    fs::create_dir_all(dir)?;
    let file = Path::new(name);
    let stem = file.file_stem().unwrap_or_default().to_string_lossy();
    let ext = file
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    for i in 0..10000 {
        let path = if i == 0 {
            dir.join(name)
        } else {
            dir.join(format!("{stem} ({i}){ext}"))
        };
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(f) => {
                let meta = f.metadata()?;
                return Ok(Reservation(path, meta.dev(), meta.ino()));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::ErrorKind::AlreadyExists.into())
}
impl Entry {
    fn state(&self) -> State {
        match self.data.state.as_str() {
            "active" => self.transfer.as_ref().map_or(State::Running, |t| t.state),
            "complete" => State::Complete,
            "cancelled" => State::Cancelled,
            code => State::Interrupted(code.parse().unwrap_or(-1)),
        }
    }
    fn speed(&self) -> i64 {
        self.transfer.as_ref().map_or(0, |t| t.speed.max(0))
    }
}
impl Entry {
    fn archived(mut data: Download) -> Self {
        let path = PathBuf::from(&data.path);
        if data.name.is_empty() {
            data.name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into();
        }
        Self {
            scope: 0,
            path,
            data,
            unread: false,
            host: None,
            transfer: None,
            reservation: None,
        }
    }
}
impl Downloads {
    fn load(&self, recent: Vec<Download>) {
        let mut map = self.0.borrow_mut();
        map.retain(|k, _| k.0 != 0);
        for (i, d) in recent.into_iter().enumerate() {
            if !map.values().any(|e| e.data.id == d.id) {
                map.insert((0, i as u32), Entry::archived(d));
            }
        }
        Self::trim(&mut map);
    }
    fn trim(map: &mut BTreeMap<Key, Entry>) {
        let mut history: Vec<_> = map
            .iter()
            .filter(|(_, e)| e.scope == 0 && e.host.is_none() && !e.unread)
            .map(|(key, e)| (std::cmp::Reverse(e.data.started), *key))
            .collect();
        history.sort_unstable();
        for (_, key) in history.into_iter().skip(6) {
            map.remove(&key);
        }
    }
    pub fn uses(&self, id: u64) -> bool {
        self.0
            .borrow()
            .iter()
            .any(|(k, e)| k.0 == id && e.host.is_some())
    }
    pub fn active(&self, scope: Option<u64>) -> bool {
        self.0
            .borrow()
            .values()
            .any(|e| e.host.is_some() && scope.is_none_or(|s| s == e.scope))
    }
    pub fn discard(&self, db: &Store, scope: Option<u64>) {
        let mut map = self.0.borrow_mut();
        map.retain(|_, e| {
            if scope.is_some_and(|s| s != e.scope) {
                return true;
            }
            if e.scope == 0 && e.host.is_some() && !e.data.path.is_empty() {
                e.data.state = "cancelled".into();
                e.data.updated = now();
                let _ = db.record_download(&e.data);
            }
            if let Some(t) = &e.transfer
                && t.state.active()
            {
                t.cancel()
            }
            false
        });
    }
    pub fn clear_history(&self) {
        self.0
            .borrow_mut()
            .retain(|_, e| e.scope != 0 || e.host.is_some());
    }
}
impl Session {
    pub(super) fn load_recent(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        let revision = self.transfer_revision.get();
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(|| {
                Store::reader(&data_root().join("browser.db"))?.recent_downloads()
            })
            .await;
            if let Some(s) = weak
                .upgrade()
                .filter(|s| s.transfer_revision.get() == revision)
                && let Ok(Ok(recent)) = result
            {
                s.downloads.load(recent);
                s.changed(0);
            }
        });
    }
    pub fn changed(&self, scope: u64) {
        for w in self.windows.borrow().iter().filter(|w| w.scope == scope) {
            w.indicator.schedule(w);
        }
    }
    fn persist(&self, e: &Entry) {
        if e.scope == 0
            && let Err(error) = self.db.record_download(&e.data)
        {
            eprintln!("{error}")
        }
    }
    pub fn transfer(&self, view: u64, scope: u64, host: Option<View>, t: Transfer) {
        let mut map = self.downloads.0.borrow_mut();
        let k = (view, t.id);
        if !map.contains_key(&k) && (host.is_none() || !t.state.active()) {
            return;
        }
        let entry = map.entry(k).or_insert_with(|| Entry {
            data: fresh(),
            unread: false,
            scope,
            host,
            transfer: None,
            reservation: None,
            path: PathBuf::new(),
        });
        if entry
            .transfer
            .as_ref()
            .is_some_and(|old| !old.state.active())
        {
            return;
        }
        if !t.path.is_empty() && (entry.path.as_os_str().is_empty() || t.state == State::Complete) {
            entry.path = PathBuf::from(&t.path)
        }
        let d = &mut entry.data;
        if d.name.is_empty() {
            d.name = t.name.clone()
        }
        d.mime.clone_from(&t.mime);
        d.received = t.received.max(0);
        d.total = t.total.max(0);
        let write = now() - d.updated >= 5 || !t.state.active();
        if write {
            d.updated = now()
        }
        if !t.state.active() {
            entry.unread = matches!(t.state, State::Interrupted(_));
            d.state = match t.state {
                State::Complete if entry.path.is_file() => "complete".into(),
                State::Cancelled => "cancelled".into(),
                State::Interrupted(code) => code.to_string(),
                _ => "-1".into(),
            };
            if t.state == State::Complete {
                d.path = entry.path.to_string_lossy().into_owned();
            }
            entry.host.take();
            if t.state == State::Complete && entry.path.is_file() {
                if let Some(mut r) = entry.reservation.take()
                    && r.0 == entry.path
                {
                    r.0.clear()
                }
            } else {
                entry.reservation.take();
            }
            if let Some(w) = self.windows.borrow().iter().find(|w| w.scope == scope) {
                w.message(&match t.state {
                    State::Complete if entry.path.is_file() => tr("Download complete"),
                    State::Cancelled => tr("Download cancelled"),
                    _ => tr("Download failed"),
                });
            }
        }
        let finished = !t.state.active();
        entry.transfer = Some(t);
        if write {
            self.persist(entry)
        }
        if finished && scope == 0 {
            self.transfer_revision.set(self.transfer_revision.get() + 1);
            Downloads::trim(&mut map);
        }
        drop(map);
        self.changed(scope);
    }
}
impl Window {
    pub fn save(self: &Rc<Self>, v: View, request: SaveRequest) {
        let key = (v.id(), request.id);
        let name = filename(&request.suggested);
        let dir = directory(&self.session);
        let site = web_url(&request.site)
            .or_else(|| web_url(&request.source))
            .map(|u| u.origin().ascii_serialization())
            .unwrap_or_default();
        let source = retry_url(&request.source, request.get).unwrap_or_default();
        self.session
            .downloads
            .0
            .borrow_mut()
            .entry(key)
            .or_insert_with(|| Entry {
                data: fresh(),
                unread: false,
                scope: self.scope,
                host: Some(v),
                transfer: None,
                reservation: None,
                path: PathBuf::new(),
            });
        if let Some(e) = self.session.downloads.0.borrow_mut().get_mut(&key) {
            e.data.name = name.clone();
            e.data.site = site;
            e.data.source = source;
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Some(w) = weak.upgrade() else { return };
            let mut slot = None;
            let path = if w.session.enabled("ask-download", false) {
                let d = gtk::FileDialog::new();
                d.set_title(&tr("Save File"));
                d.set_accept_label(Some(&tr("Save")));
                d.set_initial_name(Some(&name));
                d.set_initial_folder(Some(&gio::File::for_path(dir)));
                match d.save_future(Some(&w.win)).await {
                    Ok(file) => file.path(),
                    Err(e) if e.matches(gtk::DialogError::Dismissed) => {
                        w.session.downloads.0.borrow_mut().remove(&key);
                        w.session.changed(w.scope);
                        return;
                    }
                    Err(_) => None,
                }
            } else {
                match reserve(&dir, &name) {
                    Ok(r) => {
                        let path = r.0.clone();
                        slot = Some(r);
                        Some(path)
                    }
                    Err(e) => {
                        eprintln!("{e}");
                        None
                    }
                }
            };
            let Some(path) = path.filter(|p| p.to_str().is_some()) else {
                w.session.downloads.0.borrow_mut().remove(&key);
                w.session.changed(w.scope);
                w.message(&tr("Could not save this file"));
                return;
            };
            {
                let mut map = w.session.downloads.0.borrow_mut();
                let Some(entry) = map.get_mut(&key) else {
                    return;
                };
                if entry.host.is_none() {
                    return;
                }
                entry.reservation = slot;
                entry.path = path.clone();
                entry.data.path = path.to_string_lossy().into();
                entry.data.name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into();
                w.session.persist(entry);
            }
            w.session.changed(w.scope);
            request.save(&path);
        });
    }
    fn open_download(&self, file: &gio::File, show_in_folder: bool) {
        let win = self.win.clone();
        let launcher = gtk::FileLauncher::new(Some(file));
        glib::spawn_future_local(async move {
            let result = if show_in_folder {
                launcher.open_containing_folder_future(Some(&win)).await
            } else {
                launcher.launch_future(Some(&win)).await
            };
            if let Err(e) = result {
                let d =
                    adw::AlertDialog::new(Some(&tr("Could not open file")), Some(&e.to_string()));
                d.add_response("ok", &tr("OK"));
                d.present(Some(&win));
            }
        });
    }
}
pub(super) fn destination(
    session: &Rc<Session>,
    group: &adw::PreferencesGroup,
    win: &adw::ApplicationWindow,
) {
    let row = adw::ActionRow::builder()
        .title(tr("Download Folder"))
        .subtitle(directory(session).to_string_lossy())
        .use_markup(false)
        .activatable(true)
        .build();
    row.add_suffix(&gtk::Image::from_icon_name("folder-open-symbolic"));
    let parent = win.downgrade();
    let session = session.clone();
    row.connect_activated(move |r| {
        let Some(win) = parent.upgrade() else { return };
        let dialog = gtk::FileDialog::new();
        dialog.set_initial_folder(Some(&gio::File::for_path(directory(&session))));
        let session = session.clone();
        let r = r.clone();
        glib::spawn_future_local(async move {
            if let Ok(folder) = dialog.select_folder_future(Some(&win)).await
                && let Some(path) = folder.path()
                && let Some(p) = path.to_str()
                && session.db.set("download-dir", p).is_ok()
            {
                r.set_subtitle(p)
            }
        });
    });
    group.add(&row);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replay_safe_downloads() {
        for url in [
            "blob:https://example.org/a",
            "https://user@example.com/a",
            "https://example.com/a?token=x",
            "data:text/plain,x",
        ] {
            assert!(retry_url(url, true).is_none())
        }
        assert!(retry_url("https://example.com/a", false).is_none());
        assert_eq!(
            retry_url("https://example.com/a#secret", true).unwrap(),
            "https://example.com/a"
        );
    }
    #[test]
    fn download_names() {
        assert_eq!(filename("../.profile"), "download");
        let d = std::env::temp_dir().join(glib::uuid_string_random().as_str());
        let a = reserve(&d, "a.txt").unwrap();
        let b = reserve(&d, "a.txt").unwrap();
        assert_eq!(b.0.file_name().unwrap(), "a (1).txt");
        fs::write(&a.0, b"existing").unwrap();
        drop((a, b));
        assert_eq!(fs::read(d.join("a.txt")).unwrap(), b"existing");
        fs::remove_dir_all(d).unwrap()
    }
}
