//! The usual user folders (Home, Desktop, Documents, Downloads, Pictures, Music, Videos) get a small symbol on their
//! folder icon. Found by where they really are, not by name: Windows' (or XDG's) own idea of them, plus the same
//! names directly inside Yile's Home folder (Settings > Home folder). A folder's own custom icon always wins.

use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        RwLock,
    },
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Special {
    Home,
    Desktop,
    Documents,
    Downloads,
    Pictures,
    Music,
    Videos,
}

static ON: AtomicBool = AtomicBool::new(true);
static KNOWN: RwLock<Vec<(String, Special)>> = RwLock::new(Vec::new());

/// Comparable form: no trailing separator, and on Windows no case.
fn key(p: &Path) -> String {
    let s = p.to_string_lossy();
    let s = s.trim_end_matches(['\\', '/']);
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s.to_owned()
    }
}

/// Works out the list again (at start, and when the Home folder setting changes). `on`: Settings > "Symbols on the
/// usual folders".
pub fn refresh(on: bool) {
    ON.store(on, Ordering::Relaxed);
    let mut v: Vec<(String, Special)> = Vec::new();
    let mut add = |p: Option<PathBuf>, s: Special| {
        if let Some(p) = p {
            let k = key(&p);
            if !k.is_empty() && !v.iter().any(|(e, _)| *e == k) {
                v.push((k, s));
            }
        }
    };
    let home = crate::places::home_dir();
    add(Some(home.clone()), Special::Home);
    if let Some(u) = directories::UserDirs::new() {
        add(u.desktop_dir().map(Path::to_path_buf), Special::Desktop);
        add(u.document_dir().map(Path::to_path_buf), Special::Documents);
        add(u.download_dir().map(Path::to_path_buf), Special::Downloads);
        add(u.picture_dir().map(Path::to_path_buf), Special::Pictures);
        add(u.audio_dir().map(Path::to_path_buf), Special::Music);
        add(u.video_dir().map(Path::to_path_buf), Special::Videos);
    }
    for (name, s) in [
        ("Desktop", Special::Desktop),
        ("Documents", Special::Documents),
        ("Downloads", Special::Downloads),
        ("Pictures", Special::Pictures),
        ("Music", Special::Music),
        ("Videos", Special::Videos),
    ] {
        add(Some(home.join(name)), s);
    }
    *KNOWN.write().unwrap() = v;
}

/// Which usual folder `dir` is, if any (and the symbols are on).
pub fn of(dir: &Path) -> Option<Special> {
    if !ON.load(Ordering::Relaxed) {
        return None;
    }
    let known = KNOWN.read().unwrap();
    if known.is_empty() {
        return None;
    }
    let k = key(dir);
    known.iter().find(|(e, _)| *e == k).map(|(_, s)| *s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_home_and_its_usual_folders() {
        let home = std::env::temp_dir().join(format!("yile-special-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        crate::places::set_home(&home.to_string_lossy());
        refresh(true);
        assert_eq!(of(&home), Some(Special::Home));
        assert_eq!(of(&home.join("Pictures")), Some(Special::Pictures));
        assert_eq!(of(&home.join("Pictures").join("Sub")), None);
        refresh(false);
        assert_eq!(of(&home), None);
        let _ = std::fs::remove_dir(&home);
    }
}
