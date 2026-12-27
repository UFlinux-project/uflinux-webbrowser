//! The Firefox launcher could share a registry with unrelated Firefox installs.
//! Only inspect direct, seeded children. Never follow a profiles.ini path,
//! environment profile override, or symlink into another directory.
use std::{
    fs, io,
    path::{Path, PathBuf},
};

fn directory(p: &Path) -> bool {
    p.symlink_metadata().is_ok_and(|m| m.is_dir())
}
fn seeded(p: &Path) -> bool {
    let css = p.join("chrome");
    directory(p)
        && directory(&css)
        && ["lock", ".parentlock", "parent.lock"].iter().all(|n| {
            p.join(n)
                .symlink_metadata()
                .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
        })
        && ["userChrome.css", "userContent.css"].iter().any(|name| {
            let file = css.join(name);
            file.symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.len() < 65536)
                && fs::read_to_string(file)
                    .is_ok_and(|s| s.starts_with("/* Seeded by the webbrowser launcher.\n"))
        })
        && css
            .join(".uflinux-theme-seed")
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= 16)
        && fs::read_to_string(css.join(".uflinux-theme-seed"))
            .is_ok_and(|s| matches!(s.trim(), "1" | "2"))
}
fn candidates(root: &Path) -> Vec<PathBuf> {
    if !directory(root) {
        return Vec::new();
    }
    fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| seeded(p))
        .collect()
}
pub fn clean_dedicated(home: &Path, config: &Path) {
    for root in [home.join(".mozilla-webbrowser"), config.join("webbrowser")] {
        for p in candidates(&root) {
            if let Err(err) = fs::remove_dir_all(&p) {
                eprintln!("{}: {err}", p.display());
            }
        }
    }
}
pub fn shared(home: &Path) -> Vec<PathBuf> {
    let mozilla = home.join(".mozilla");
    if directory(&mozilla) {
        candidates(&mozilla.join("firefox"))
    } else {
        vec![]
    }
}
pub fn remove_shared(home: &Path, path: &Path) -> io::Result<()> {
    if !shared(home).contains(&path.to_owned()) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    fs::remove_dir_all(path)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn removal_scope() {
        let home = std::env::temp_dir().join(format!("uflinux-legacy-{}", std::process::id()));
        fs::create_dir(&home).unwrap();
        let config = home.join("config");
        let shared_profile = home.join(".mozilla/firefox/default-release");
        let private = config.join("webbrowser/old");
        for p in [&shared_profile, &private] {
            fs::create_dir_all(p.join("chrome")).unwrap();
            fs::write(
                p.join("chrome/userChrome.css"),
                "/* Seeded by the webbrowser launcher.\n",
            )
            .unwrap();
            fs::write(p.join("chrome/.uflinux-theme-seed"), "2\n").unwrap();
        }
        std::os::unix::fs::symlink(&shared_profile, config.join("webbrowser/link")).unwrap();
        clean_dedicated(&home, &config);
        assert!(!private.exists());
        assert!(shared_profile.exists());
        assert_eq!(shared(&home), std::slice::from_ref(&shared_profile));
        fs::write(shared_profile.join("lock"), "").unwrap();
        assert!(remove_shared(&home, &shared_profile).is_err());
        fs::remove_dir_all(home).unwrap();
    }
}
