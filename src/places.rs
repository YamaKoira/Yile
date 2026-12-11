use crate::config;
use directories::UserDirs;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::RwLock;

/// The Home folder chosen in Settings (None: the Windows user folder).
static HOME: RwLock<Option<PathBuf>> = RwLock::new(None);

/// Use `path` as Home (blank = the Windows user folder).
pub fn set_home(path: &str) {
    let path = path.trim();
    *HOME.write().unwrap() = (!path.is_empty()).then(|| PathBuf::from(path));
}

/// The Windows user folder (C:\\Users\\you).
pub fn profile_dir() -> PathBuf {
    UserDirs::new().map(|u| u.home_dir().to_path_buf()).unwrap_or_else(|| PathBuf::from(if cfg!(windows) { "C:\\" } else { "/" }))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PlaceKind {
    Home,
    Desktop,
    Documents,
    Downloads,
    Pictures,
    Music,
    Videos,
}

#[derive(Clone, Debug)]
pub struct Place {
    pub name: &'static str,
    pub path: PathBuf,
    pub kind: PlaceKind,
}

pub fn load_places() -> Vec<Place> {
    let mut out = Vec::new();
    let Some(u) = UserDirs::new() else { return out };
    let mut add = |name: &'static str, path: Option<PathBuf>, kind: PlaceKind| {
        if let Some(p) = path {
            if p.is_dir() && !crate::platform::is_network_path(&p) {
                out.push(Place { name, path: p, kind });
            }
        }
    };
    add("Home", Some(home_dir()), PlaceKind::Home);
    add("Desktop", u.desktop_dir().map(|p| p.to_path_buf()), PlaceKind::Desktop);
    add("Documents", u.document_dir().map(|p| p.to_path_buf()), PlaceKind::Documents);
    add("Downloads", u.download_dir().map(|p| p.to_path_buf()), PlaceKind::Downloads);
    add("Pictures", u.picture_dir().map(|p| p.to_path_buf()), PlaceKind::Pictures);
    add("Music", u.audio_dir().map(|p| p.to_path_buf()), PlaceKind::Music);
    add("Videos", u.video_dir().map(|p| p.to_path_buf()), PlaceKind::Videos);
    out
}

/// Home: the folder chosen in Settings if it exists, otherwise the Windows user folder.
pub fn home_dir() -> PathBuf {
    match HOME.read().unwrap().as_ref() {
        Some(p) if p.is_dir() => p.clone(),
        _ => profile_dir(),
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Bookmark {
    pub name: String,
    pub path: PathBuf,
}

pub fn load_bookmarks() -> Vec<Bookmark> {
    if let Some(list) = config::read_json::<Vec<Bookmark>>("bookmarks.json") {
        return list;
    }
    // Yile 0.0.x stored tab-separated "name<TAB>path" lines.
    let legacy = std::fs::read_to_string(config::config_dir().join("bookmarks.txt")).unwrap_or_default();
    legacy
        .lines()
        .filter_map(|line| {
            let (name, path) = line.split_once('\t')?;
            Some(Bookmark { name: name.to_owned(), path: PathBuf::from(path) })
        })
        .collect()
}

pub fn save_bookmarks(list: &[Bookmark]) {
    config::write_json("bookmarks.json", &list);
}
