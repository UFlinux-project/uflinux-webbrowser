//! Install a user launcher for an unsandboxed distribution package. Only an
//! opaque identifier crosses the Exec boundary. Site input stays in SQLite.
use browser_core::{Entry, Store, data_root, web_url};
use std::path::PathBuf;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub fn valid(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}
pub fn desktop_id(id: &str) -> String {
    format!("org.uflinux.WebBrowser.App_{id}")
}
fn launcher(id: &str) -> PathBuf {
    glib::user_data_dir()
        .join("applications")
        .join(format!("{}.desktop", desktop_id(id)))
}
pub fn profile(id: &str) -> Option<PathBuf> {
    valid(id).then(|| data_root().join("cef").join(format!("app-{id}")))
}
fn file(id: &str, title: &str) -> glib::KeyFile {
    let key = glib::KeyFile::new();
    for (k, v) in [
        ("Name", title),
        ("Type", "Application"),
        ("Icon", "org.uflinux.WebBrowser"),
        ("Categories", "Network;"),
        ("StartupWMClass", &desktop_id(id)),
        ("Exec", &format!("webbrowser --app {id}")),
    ] {
        key.set_string("Desktop Entry", k, v);
    }
    key
}
pub fn install(db: &Store, e: &Entry) -> Result<String> {
    let uri = web_url(&e.uri).ok_or("invalid URL")?;
    let title: String = e
        .title
        .chars()
        .filter(|c| !c.is_control())
        .take(96)
        .collect();
    let title = if title.trim().is_empty() {
        uri.host_str().unwrap()
    } else {
        title.trim()
    };
    let id = glib::uuid_string_random().replace('-', "");
    let path = launcher(&id);
    std::fs::create_dir_all(path.parent().unwrap())?;
    db.put_app(
        &id,
        &Entry {
            uri: uri.to_string(),
            title: title.to_owned(),
        },
    )?;
    if let Err(error) = file(&id, title).save_to_file(path) {
        db.remove_app(&id)?;
        return Err(error.into());
    }
    Ok(id)
}
pub fn remove(db: &Store, id: &str) -> Result<()> {
    if !valid(id) || !db.apps()?.iter().any(|(i, _)| i == id) {
        return Err("unknown application".into());
    }
    match std::fs::remove_file(launcher(id)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    db.remove_app(id)?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn safe_launcher() {
        let id = "d61d6987f09c47a589666ebed65ec70c";
        assert!(profile("../../Default").is_none());
        let data = file(id, "test\nExec=oops %u").to_data();
        assert_eq!(
            data.lines()
                .filter(|l| l.starts_with("Exec="))
                .collect::<Vec<_>>(),
            [format!("Exec=webbrowser --app {id}")]
        );
    }
}
