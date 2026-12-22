//! Custom folder icons. A folder can have two pictures: "Normal" and "Has loose files" (used when it has files
//! directly inside; with only Normal set, that look is Normal plus a small paper badge).
//!
//! Two places to keep them, chosen per set:
//! - **In the folder** (default): `<folder>\.ycore\folder-icon.png` and `folder-icon-loose.png`. The hidden `.ycore`
//!   folder travels with the folder when it is moved, copied or renamed, by anything.
//! - **On the drive**: `<drive>\.ycore\icons\` holds the pictures (named by a hash of their bytes, so one picture used
//!   on many folders is stored once) and `index.json`, which maps drive-relative folder paths to them. The system
//!   drive and network folders use `%LOCALAPPDATA%\Yama\Yile\data\icons` with full paths instead. Yile keeps the
//!   index up to date when it renames or moves folders itself; "Clean up" in Settings drops folders that are gone.
//!
//! A folder can also have a name colour (one of [`COLORS`]), kept the same two ways: `folder-color` (the preset's
//! key as text) in its own `.ycore`, or `color` in its drive index entry.
//!
//! If a folder has both, its own wins. Pictures are stored as PNG copies at most 256 px (an .ico's largest size, a
//! GIF's first frame). Nothing is written for Explorer (no desktop.ini).
//!
//! Looking up and decoding happen on one background thread, like the loose-files check, so the UI never waits on the
//! disk; it shows the built-in icon until the answer is in.

use eframe::egui::{Color32, ColorImage, Context, TextureFilter, TextureHandle, TextureId, TextureOptions, Vec2};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Component, Path, PathBuf},
    sync::{
        mpsc::{channel, Sender},
        Arc, Mutex, OnceLock,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub const ICON_PX: u32 = 256;
const OWN_NORMAL: &str = "folder-icon.png";
const OWN_LOOSE: &str = "folder-icon-loose.png";
const INDEX: &str = "index.json";
const OWN_COLOR: &str = "folder-color";
/// Which icon library picture the icon came from (e.g. `Yile/Art.png`), so a coloured folder can use its colour
/// (a tinted copy, or a variant file like `Yile/Art.red.png` when there is one).
const OWN_LIB: &str = "folder-icon-lib";

/// Folder name colours: (key as stored, name in menus, colour). All light enough to read on the dark background.
pub const COLORS: &[(&str, &str, [u8; 3])] = &[
    ("red", "Red", [248, 113, 113]),
    ("orange", "Orange", [251, 146, 60]),
    ("yellow", "Yellow", [250, 204, 21]),
    ("green", "Green", [74, 222, 128]),
    ("teal", "Teal", [45, 212, 191]),
    ("blue", "Blue", [96, 165, 250]),
    ("purple", "Purple", [192, 132, 252]),
    ("pink", "Pink", [244, 114, 182]),
];

/// The colour of a stored key (unknown keys: none).
pub fn color_of(key: &str) -> Option<Color32> {
    COLORS.iter().find(|(k, _, _)| *k == key).map(|(_, _, [r, g, b])| Color32::from_rgb(*r, *g, *b))
}
/// How long a sidebar folder's answer is trusted before it is looked up again.
const RECHECK: Duration = Duration::from_secs(30);

/// The picture formats offered when choosing one.
pub const PICTURE_EXTS: &[&str] = &["png", "jpg", "jpeg", "ico", "gif", "webp", "bmp"];

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Storage {
    /// In a hidden `.ycore` folder inside the folder itself.
    #[default]
    Folder,
    /// In the drive's (or Yile's) icon index.
    Drive,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Slot {
    Normal,
    Loose,
}

impl Slot {
    fn own_name(self) -> &'static str {
        match self {
            Slot::Normal => OWN_NORMAL,
            Slot::Loose => OWN_LOOSE,
        }
    }
}

// ---- where things are kept -----------------------------------------------------------------------------------

fn local_store() -> PathBuf {
    if cfg!(test) {
        return std::env::temp_dir().join(format!("yile-icons-test-{}", std::process::id()));
    }
    directories::ProjectDirs::from("", "Yama", "Yile").map(|d| d.data_local_dir().join("icons")).unwrap_or_else(|| std::env::temp_dir().join("yile-icons"))
}

fn own_dir(dir: &Path) -> PathBuf {
    dir.join(crate::ycore::NAME)
}

/// Index keys: Windows paths compare without case.
fn key_part(s: &str) -> String {
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s.to_owned()
    }
}

/// Where `dir`'s drive-managed icons live, and its key and stored path there.
/// On a non-system local drive: `<drive>\.ycore\icons` with the drive-relative path. Otherwise Yile's own data
/// folder with the full path.
fn store_for(dir: &Path) -> (PathBuf, String, String) {
    if !crate::platform::is_network_path(dir) {
        if let Some(root) = crate::ycore::drive_root(dir) {
            let below = dir.strip_prefix(&root).unwrap_or(dir);
            let rel: Vec<String> = below.components().filter_map(|c| if let Component::Normal(n) = c { Some(n.to_string_lossy().into_owned()) } else { None }).collect();
            let stored = rel.join(std::path::MAIN_SEPARATOR_STR);
            return (root.join(crate::ycore::NAME).join("icons"), key_part(&rel.join("/")), stored);
        }
    }
    let parts: Vec<String> = dir
        .components()
        .filter_map(|c| match c {
            Component::Prefix(p) => Some(p.as_os_str().to_string_lossy().into_owned()),
            Component::Normal(n) => Some(n.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    (local_store(), key_part(&parts.join("/")), dir.to_string_lossy().into_owned())
}

// ---- default icons (every folder without its own) -----------------------------------------------------------

fn defaults_dir() -> PathBuf {
    local_store().join("defaults")
}

/// The default pictures (Settings > Default folder icons): used by folders that have none of their own.
pub fn default_files() -> [Option<PathBuf>; 2] {
    let d = defaults_dir();
    [Slot::Normal, Slot::Loose].map(|s| Some(d.join(s.own_name())).filter(|p| p.is_file()))
}

/// Sets or clears the default pictures (`Keep` leaves a slot alone).
pub fn set_defaults(normal: &Change, loose: &Change) -> Result<(), String> {
    let d = defaults_dir();
    for (slot, change) in [(Slot::Normal, normal), (Slot::Loose, loose)] {
        let file = d.join(slot.own_name());
        match change {
            Change::Keep => {}
            Change::Clear => {
                if file.exists() {
                    std::fs::remove_file(&file).map_err(|e| format!("Couldn't remove {}: {e}", file.display()))?;
                }
            }
            Change::Set(b) => {
                std::fs::create_dir_all(&d).map_err(|e| format!("Couldn't create {}: {e}", d.display()))?;
                std::fs::write(&file, b.as_slice()).map_err(|e| format!("Couldn't save {}: {e}", file.display()))?;
            }
        }
    }
    reload_defaults();
    Ok(())
}

/// Where drive-managed icons of `dir` would go, for showing to the person.
pub fn drive_place(dir: &Path) -> String {
    let (store, _, _) = store_for(dir);
    if store == local_store() {
        format!("Yile's data folder ({})", store.display())
    } else {
        store.display().to_string()
    }
}

/// The folder a drive store belongs to (`X:\` for `X:\.ycore\icons`), or None for Yile's own store (full paths).
fn store_root(store: &Path) -> Option<PathBuf> {
    if store == local_store() {
        return None;
    }
    store.parent().and_then(Path::parent).map(Path::to_path_buf)
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
struct IndexEntry {
    /// The folder as it was spelled: drive-relative in a drive store, full in Yile's own.
    path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    normal: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    loose: Option<String>,
    /// Name colour (a [`COLORS`] key).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    color: Option<String>,
    /// The icon library picture the icon came from ([`OWN_LIB`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lib: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
struct Index {
    version: u32,
    folders: BTreeMap<String, IndexEntry>,
}

/// For showing: an index that can't be read just means no icons for now.
fn read_index(store: &Path) -> Index {
    std::fs::read_to_string(store.join(INDEX)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// The index file's name while it's being changed, shared by all Yile windows (separate programs).
const INDEX_LOCK_FILE: &str = ".index.lock";

/// Held while a store's index is read, changed and written: by this window's threads and, through a lock file the
/// system lets go of by itself, by every other Yile window.
struct IndexGuard {
    _here: std::sync::MutexGuard<'static, ()>,
    _files: Vec<std::fs::File>,
}

/// Locks the index of every store in `stores` that exists. (In order, so two windows never wait for each other.)
fn lock_indexes(stores: &[&Path]) -> IndexGuard {
    let here = INDEX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut stores = stores.to_vec();
    stores.sort();
    stores.dedup();
    let open = |s: &&Path| std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(s.join(INDEX_LOCK_FILE)).ok();
    let files = stores.iter().filter(|s| s.is_dir()).filter_map(open).filter(|f| f.lock().is_ok()).collect();
    IndexGuard { _here: here, _files: files }
}

/// For changing the index. Err when it's there but can't be read: writing one back then would forget every folder's
/// icon and delete the pictures. A damaged one is set aside, not written over.
fn index_for_change(store: &Path) -> Result<Index, String> {
    let path = store.join(INDEX);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Index::default()),
        Err(e) => return Err(format!("Couldn't read the icon index in {}: {e}", store.display())),
    };
    match serde_json::from_str(&text) {
        Ok(i) => Ok(i),
        Err(e) => {
            let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            let _ = std::fs::rename(&path, store.join(format!("index.damaged-{secs}.json")));
            Err(format!("The icon index in {} was damaged ({e}). It's set aside there; try again to start a new one.", store.display()))
        }
    }
}

/// Writes the index (next to it, then renamed) and deletes pictures no folder uses any more.
fn write_index(store: &Path, index: &Index) -> Result<(), String> {
    let fresh_yuva = store.parent().filter(|p| p.file_name().is_some_and(|n| n == crate::ycore::NAME) && !p.exists()).map(Path::to_path_buf);
    std::fs::create_dir_all(store).map_err(|e| format!("Couldn't create {}: {e}", store.display()))?;
    if let Some(y) = fresh_yuva {
        crate::platform::hide_path(&y);
    }
    let text = serde_json::to_string_pretty(&Index { version: 1, folders: index.folders.clone() }).map_err(|e| e.to_string())?;
    let tmp = store.join(format!("{INDEX}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, text).and_then(|_| crate::config::replace_file(&tmp, &store.join(INDEX))).map_err(|e| format!("Couldn't save the icon index in {}: {e}", store.display()))?;
    // While a set-aside damaged index is around, unknown pictures may still be its: they stay.
    let damaged = std::fs::read_dir(store).is_ok_and(|rd| rd.flatten().any(|e| e.file_name().to_string_lossy().starts_with("index.damaged-")));
    if damaged {
        return Ok(());
    }
    let used: HashSet<&String> = index.folders.values().flat_map(|e| e.normal.iter().chain(e.loose.iter())).collect();
    if let Ok(rd) = std::fs::read_dir(store) {
        for item in rd.flatten() {
            let name = item.file_name().to_string_lossy().into_owned();
            if name.ends_with(".png") && !used.contains(&name) {
                let _ = std::fs::remove_file(item.path());
            }
        }
    }
    Ok(())
}

/// Index files are changed by one thing at a time.
static INDEX_LOCK: Mutex<()> = Mutex::new(());

fn fnv(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

// ---- reading what a folder has ---------------------------------------------------------------------------------

/// The folder's own pictures, if it has any (then they're all that counts).
fn own_files(dir: &Path) -> Option<[Option<PathBuf>; 2]> {
    let own = own_dir(dir);
    let n = own.join(OWN_NORMAL);
    let l = own.join(OWN_LOOSE);
    let (hn, hl) = (n.is_file(), l.is_file());
    (hn || hl).then(|| [hn.then_some(n), hl.then_some(l)])
}

fn drive_files(index: &Index, store: &Path, key: &str) -> Option<[Option<PathBuf>; 2]> {
    let e = index.folders.get(key)?;
    let f = |name: Option<&String>| name.map(|n| store.join(n)).filter(|p| p.is_file());
    let r = [f(e.normal.as_ref()), f(e.loose.as_ref())];
    (r[0].is_some() || r[1].is_some()).then_some(r)
}

/// Where the folder's icons are now: (normal, loose, kept in). None = it has none.
pub fn current(dir: &Path) -> Option<([Option<PathBuf>; 2], Storage)> {
    if let Some(own) = own_files(dir) {
        return Some((own, Storage::Folder));
    }
    let (store, key, _) = store_for(dir);
    drive_files(&read_index(&store), &store, &key).map(|d| (d, Storage::Drive))
}

/// Turns any supported picture into the PNG bytes that get stored: at most 256 px, aspect kept.
pub fn prepare_picture(src: &Path) -> Result<Vec<u8>, String> {
    let ext = src.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if !PICTURE_EXTS.contains(&ext.as_str()) {
        return Err(format!("{} isn't a picture Yile can use (png, jpg, ico, gif, webp, bmp).", src.display()));
    }
    // Opens by content, so a misnamed file still works; .ico gives its largest size, GIF its first frame.
    let img = image::ImageReader::open(src)
        .and_then(|r| r.with_guessed_format())
        .map_err(|e| format!("Couldn't open {}: {e}", src.display()))?
        .decode()
        .map_err(|e| format!("Couldn't read {} as a picture: {e}", src.display()))?;
    let img = if img.width() > ICON_PX || img.height() > ICON_PX { img.resize(ICON_PX, ICON_PX, image::imageops::FilterType::Lanczos3) } else { img };
    let mut out = std::io::Cursor::new(Vec::new());
    img.to_rgba8().write_to(&mut out, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

/// What to do with one slot.
#[derive(Clone)]
pub enum Change {
    Keep,
    Clear,
    Set(Arc<Vec<u8>>),
}

/// Gives `dir` these icons, kept in `storage`; whatever it had elsewhere is removed, so there is one set.
/// `Keep` keeps the slot's current picture (moved over if the storage changes).
pub fn apply(dir: &Path, normal: &Change, loose: &Change, storage: Storage) -> Result<(), String> {
    let now = current(dir);
    let resolve = |c: &Change, i: usize| -> Result<Option<Arc<Vec<u8>>>, String> {
        Ok(match c {
            Change::Clear => None,
            Change::Set(b) => Some(b.clone()),
            Change::Keep => match now.as_ref().and_then(|(f, _)| f[i].as_ref()) {
                Some(p) => Some(Arc::new(std::fs::read(p).map_err(|e| format!("Couldn't read {}: {e}", p.display()))?)),
                None => None,
            },
        })
    };
    let want = [resolve(normal, 0)?, resolve(loose, 1)?];
    write_own_text(dir, OWN_LIB, None)?;
    match storage {
        Storage::Folder => {
            write_own(dir, &want)?;
            set_drive_entry(dir, &[None, None])?;
        }
        Storage::Drive => {
            set_drive_entry(dir, &want)?;
            write_own(dir, &[None, None])?;
        }
    }
    forget(dir);
    Ok(())
}

fn write_own(dir: &Path, want: &[Option<Arc<Vec<u8>>>; 2]) -> Result<(), String> {
    let own = own_dir(dir);
    for (slot, bytes) in [Slot::Normal, Slot::Loose].into_iter().zip(want) {
        let file = own.join(slot.own_name());
        match bytes {
            Some(b) => {
                if !own.exists() {
                    std::fs::create_dir_all(&own).map_err(|e| format!("Couldn't create {}: {e}", own.display()))?;
                    crate::platform::hide_path(&own);
                }
                std::fs::write(&file, b.as_slice()).map_err(|e| format!("Couldn't save {}: {e}", file.display()))?;
            }
            None => {
                if file.exists() {
                    std::fs::remove_file(&file).map_err(|e| format!("Couldn't remove {}: {e}", file.display()))?;
                }
            }
        }
    }
    // Leave no empty `.ycore` behind (it may hold other things, like a converted wallpaper).
    if own.is_dir() && std::fs::read_dir(&own).map(|mut r| r.next().is_none()).unwrap_or(false) {
        let _ = std::fs::remove_dir(&own);
    }
    Ok(())
}

fn set_drive_entry(dir: &Path, want: &[Option<Arc<Vec<u8>>>; 2]) -> Result<(), String> {
    let (store, key, stored) = store_for(dir);
    let _g = lock_indexes(&[&store]);
    let mut index = index_for_change(&store)?;
    // The entry's name colour stays whatever happens to its pictures.
    let color = index.folders.get(&key).and_then(|e| e.color.clone());
    if want.iter().all(Option::is_none) {
        let changed = match color {
            Some(_) => index.folders.get_mut(&key).map(|e| (e.normal.take(), e.loose.take(), e.lib.take())).is_some_and(|(n, l, b)| n.is_some() || l.is_some() || b.is_some()),
            None => index.folders.remove(&key).is_some(),
        };
        if changed {
            write_index(&store, &index)?;
        }
        return Ok(());
    }
    std::fs::create_dir_all(&store).map_err(|e| format!("Couldn't create {}: {e}", store.display()))?;
    let mut names: [Option<String>; 2] = [None, None];
    for (i, bytes) in want.iter().enumerate() {
        if let Some(b) = bytes {
            let name = format!("{}.png", fnv(b));
            let file = store.join(&name);
            if !file.exists() {
                std::fs::write(&file, b.as_slice()).map_err(|e| format!("Couldn't save {}: {e}", file.display()))?;
            }
            names[i] = Some(name);
        }
    }
    let [normal, loose] = names;
    index.folders.insert(key, IndexEntry { path: stored, normal, loose, color, lib: None });
    write_index(&store, &index)
}

// ---- name colours ---------------------------------------------------------------------------------------------

fn own_color(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(own_dir(dir).join(OWN_COLOR)).ok()?;
    let key = text.trim();
    color_of(key).map(|_| key.to_owned())
}

/// Gives `dir` this name colour (None: back to plain), kept in `storage`; a colour kept the other way is removed.
pub fn set_color(dir: &Path, color: Option<&str>, storage: Storage) -> Result<(), String> {
    let (own, index) = match storage {
        Storage::Folder => (color, None),
        Storage::Drive => (None, color),
    };
    write_own_color(dir, own)?;
    set_index_color(dir, index)?;
    forget(dir);
    Ok(())
}

fn write_own_color(dir: &Path, color: Option<&str>) -> Result<(), String> {
    write_own_text(dir, OWN_COLOR, color)
}

/// A small text file in the folder's `.ycore` (None: removed, and an empty `.ycore` with it).
fn write_own_text(dir: &Path, name: &str, text: Option<&str>) -> Result<(), String> {
    let own = own_dir(dir);
    let file = own.join(name);
    match text {
        Some(key) => {
            if !own.exists() {
                std::fs::create_dir_all(&own).map_err(|e| format!("Couldn't create {}: {e}", own.display()))?;
                crate::platform::hide_path(&own);
            }
            std::fs::write(&file, key).map_err(|e| format!("Couldn't save {}: {e}", file.display()))?;
        }
        None => {
            if file.exists() {
                std::fs::remove_file(&file).map_err(|e| format!("Couldn't remove {}: {e}", file.display()))?;
            }
            if own.is_dir() && std::fs::read_dir(&own).map(|mut r| r.next().is_none()).unwrap_or(false) {
                let _ = std::fs::remove_dir(&own);
            }
        }
    }
    Ok(())
}

fn set_index_color(dir: &Path, color: Option<&str>) -> Result<(), String> {
    let (store, key, stored) = store_for(dir);
    let _g = lock_indexes(&[&store]);
    let mut index = index_for_change(&store)?;
    match color {
        Some(c) => {
            let entry = index.folders.entry(key).or_insert_with(|| IndexEntry { path: stored, ..Default::default() });
            if entry.color.as_deref() == Some(c) {
                return Ok(());
            }
            entry.color = Some(c.to_owned());
        }
        None => {
            let Some(entry) = index.folders.get_mut(&key) else { return Ok(()) };
            if entry.color.take().is_none() {
                return Ok(());
            }
            if entry.normal.is_none() && entry.loose.is_none() && entry.lib.is_none() {
                index.folders.remove(&key);
            }
        }
    }
    write_index(&store, &index)
}

/// Marks `dir`'s icon (just set with [`apply`] in `storage`) as coming from this icon library picture
/// (library-relative, e.g. `Yile/Art.png`), so its colour variants can follow the folder's colour.
pub fn set_lib(dir: &Path, lib: &str, storage: Storage) -> Result<(), String> {
    match storage {
        Storage::Folder => write_own_text(dir, OWN_LIB, Some(lib))?,
        Storage::Drive => {
            let (store, key, _) = store_for(dir);
            let _g = lock_indexes(&[&store]);
            let mut index = index_for_change(&store)?;
            if let Some(entry) = index.folders.get_mut(&key) {
                entry.lib = Some(lib.to_owned());
                write_index(&store, &index)?;
            }
        }
    }
    forget(dir);
    Ok(())
}

fn own_lib(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(own_dir(dir).join(OWN_LIB)).ok()?;
    let t = text.trim();
    (!t.is_empty()).then(|| t.to_owned())
}

/// Yile moved or renamed a folder: entries for it and everything inside follow it in the drive index (into the
/// other drive's index when it changed drives). Folder-managed icons need nothing; they moved with it.
pub fn follow_move(from: &Path, to: &Path) {
    let (s_from, k_from, _) = store_for(from);
    let (s_to, _, _) = store_for(to);
    // The usual case is that there's no index there at all: nothing to lock or read then.
    if !s_from.join(INDEX).is_file() {
        return;
    }
    let _g = lock_indexes(&[&s_from, &s_to]);
    let Ok(mut idx_from) = index_for_change(&s_from) else { return };
    if idx_from.folders.is_empty() {
        return;
    }
    let prefix = format!("{k_from}/");
    let moving: Vec<String> = idx_from.folders.keys().filter(|k| **k == k_from || k.starts_with(&prefix)).cloned().collect();
    if moving.is_empty() {
        return;
    }
    let same = s_from == s_to;
    let mut idx_to = match index_for_change(&s_to) {
        _ if same => Index::default(),
        Ok(i) => i,
        Err(_) => return,
    };
    let mut changed: Vec<PathBuf> = Vec::new();
    for k in moving {
        let Some(entry) = idx_from.folders.get(&k).cloned() else { continue };
        // The part below the moved folder, spelled as stored.
        let old_full = match store_root(&s_from) {
            Some(root) => root.join(&entry.path),
            None => PathBuf::from(&entry.path),
        };
        // (Counted in parts, not compared: Windows' names may be spelled in another case here and there.)
        let tail: PathBuf = old_full.components().skip(from.components().count()).collect();
        idx_from.folders.remove(&k);
        let new_dir = if tail.as_os_str().is_empty() { to.to_path_buf() } else { to.join(&tail) };
        let (_, new_key, new_stored) = store_for(&new_dir);
        if !same {
            for name in entry.normal.iter().chain(entry.loose.iter()) {
                let dst = s_to.join(name);
                if !dst.exists() {
                    let _ = std::fs::create_dir_all(&s_to);
                    let _ = std::fs::copy(s_from.join(name), &dst);
                }
            }
        }
        let moved = IndexEntry { path: new_stored, ..entry };
        if same {
            idx_from.folders.insert(new_key, moved);
        } else {
            idx_to.folders.insert(new_key, moved);
        }
        changed.push(old_full);
        changed.push(new_dir);
    }
    let _ = write_index(&s_from, &idx_from);
    if !same {
        let _ = write_index(&s_to, &idx_to);
    }
    drop(_g);
    for d in changed {
        forget(&d);
    }
}

/// Drops index entries whose folders are gone, in Yile's own store and on the given drives. Returns how many.
pub fn clean_up(drive_roots: &[PathBuf]) -> usize {
    let mut stores = vec![local_store()];
    stores.extend(drive_roots.iter().map(|r| r.join(crate::ycore::NAME).join("icons")).filter(|s| s.join(INDEX).is_file()));
    let _g = lock_indexes(&stores.iter().map(PathBuf::as_path).collect::<Vec<_>>());
    let mut removed = 0;
    for store in stores {
        let Ok(mut index) = index_for_change(&store) else { continue };
        let root = store_root(&store);
        let before = index.folders.len();
        index.folders.retain(|_, e| {
            let p = match &root {
                Some(r) => r.join(&e.path),
                None => PathBuf::from(&e.path),
            };
            p.is_dir()
        });
        if index.folders.len() != before {
            removed += before - index.folders.len();
            let _ = write_index(&store, &index);
        }
    }
    removed
}

// ---- showing them ----------------------------------------------------------------------------------------------

/// A picture file and its (mtime, length) stamp, so a replaced picture is loaded again.
/// A picture to show: its file, the file's stamp (a change shows at once), and the colour to tint it to (see
/// [`tint_yile_palette`]).
type IconRef = (PathBuf, (u64, u64), Option<[u8; 3]>);

fn stamp_of(p: &Path) -> Option<(u64, u64)> {
    let m = std::fs::metadata(p).ok()?;
    let t = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
    Some((t, m.len()))
}

#[derive(Clone)]
struct Found {
    icons: [Option<IconRef>; 2],
    color: Option<Color32>,
    /// The color is the folder's own (set on it), not from a rules file.
    own: bool,
    /// The folder's modified time when it was looked up.
    mtime: Option<SystemTime>,
    checked: Instant,
}

struct State {
    known: Mutex<HashMap<PathBuf, Found>>,
    pending: Mutex<HashSet<PathBuf>>,
    decoded: Mutex<Vec<(IconRef, Option<ColorImage>)>>,
    tex: Mutex<HashMap<IconRef, Option<TextureHandle>>>,
    defaults: Mutex<[Option<IconRef>; 2]>,
    tx: Sender<Job>,
    wake: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

enum Job {
    Lookup(PathBuf),
    Defaults,
}

fn refs_of(files: [Option<PathBuf>; 2]) -> [Option<IconRef>; 2] {
    files.map(|f| f.and_then(|p| stamp_of(&p).map(|s| (p, s, None))))
}

/// Makes sure these pictures are (being) decoded.
fn want_decoded(refs: &[Option<IconRef>; 2]) {
    let s = state();
    for r in refs.iter().flatten() {
        let need = !s.tex.lock().unwrap().contains_key(r);
        if need {
            s.tex.lock().unwrap().insert(r.clone(), None);
            let img = decode_tinted(&r.0, r.2);
            s.decoded.lock().unwrap().push((r.clone(), img));
        }
    }
}

/// Yile's own folder icons (Icons/Yile, drawn by assets/make-folder-icons.py) use one colour in a few shades:
/// the folder yellow times 1.0 (front), 0.72 (back), 0.48 (symbol)... So any other colour of them is that shade
/// of the other colour, worked out here instead of shipping a file per colour (`Art.red.png` files still win when
/// there are some). Only pictures drawn entirely in that palette are tinted: any other picture is left as it is.
const YILE_YELLOW: [f32; 3] = [240.0, 184.0, 64.0];

/// `px`: straight (not premultiplied) RGBA bytes, as read from the file. Unchanged unless it's in Yile's palette.
fn tint_yile_palette(px: &mut [u8], to: [u8; 3]) {
    // Check first (edges with little cover are too rounded to tell: skipped).
    let mut seen = false;
    for p in px.chunks_exact(4).filter(|p| p[3] >= 96) {
        let f = f32::from(p[0]) / YILE_YELLOW[0];
        if f > 1.02 || (f32::from(p[1]) - f * YILE_YELLOW[1]).abs() > 6.0 || (f32::from(p[2]) - f * YILE_YELLOW[2]).abs() > 6.0 {
            return;
        }
        seen = true;
    }
    if !seen {
        return;
    }
    for p in px.chunks_exact_mut(4).filter(|p| p[3] > 0) {
        let f = (f32::from(p[0]) / YILE_YELLOW[0]).min(1.0);
        for i in 0..3 {
            p[i] = (f32::from(to[i]) * f).round() as u8;
        }
    }
}

fn decode_tinted(p: &Path, tint: Option<[u8; 3]>) -> Option<ColorImage> {
    let mut img = image::load_from_memory(&std::fs::read(p).ok()?).ok()?.to_rgba8();
    if let Some(c) = tint {
        tint_yile_palette(&mut img, c);
    }
    Some(ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw()))
}

fn state() -> &'static State {
    static STATE: OnceLock<State> = OnceLock::new();
    STATE.get_or_init(|| {
        let (tx, rx) = channel::<Job>();
        let _ = std::thread::Builder::new().name("yile-foldericons".into()).spawn(move || {
            // Drive indexes, kept until their file changes.
            let mut indexes: HashMap<PathBuf, (Option<SystemTime>, Index)> = HashMap::new();
            while let Ok(job) = rx.recv() {
                let dir = match job {
                    Job::Lookup(dir) => dir,
                    Job::Defaults => {
                        let refs = refs_of(default_files());
                        want_decoded(&refs);
                        *state().defaults.lock().unwrap() = refs;
                        if let Some(wake) = state().wake.lock().unwrap().as_ref() {
                            wake();
                        }
                        continue;
                    }
                };
                let mtime = std::fs::metadata(&dir).and_then(|m| m.modified()).ok();
                let (store, key, _) = store_for(&dir);
                let index_time = std::fs::metadata(store.join(INDEX)).and_then(|m| m.modified()).ok();
                if index_time.is_some() && indexes.get(&store).filter(|(t, _)| *t == index_time).is_none() {
                    indexes.insert(store.clone(), (index_time, read_index(&store)));
                }
                let index = index_time.and(indexes.get(&store)).map(|(_, i)| i);
                let files = own_files(&dir).or_else(|| drive_files(index?, &store, &key));
                let own = own_color(&dir).or_else(|| index?.folders.get(&key)?.color.clone());
                let own_set = own.is_some();
                let color_key = own.or_else(|| crate::colorrules::color_for(&dir));
                let color = match &color_key {
                    Some(k) if own_set => color_of(k),
                    Some(k) => crate::colorrules::color_of_key(k),
                    None => None,
                };
                let mut files = files.unwrap_or([None, None]);
                // An icon from the library follows the folder's colour: the library's own picture of that colour
                // if it has one (`Art.red.png`), else the icon tinted to it (only works for Yile's own icons and
                // others drawn the same way; [`tint_yile_palette`] leaves anything else alone).
                let lib = files[0].as_ref().and_then(|_| own_lib(&dir).or_else(|| index?.folders.get(&key)?.lib.clone()));
                let mut tint = None;
                if let (Some(lib), Some(k)) = (lib, &color_key) {
                    match crate::iconlib::variant(&lib, k) {
                        Some(v) => files[0] = Some(v),
                        None => tint = color.map(|c| [c.r(), c.g(), c.b()]),
                    }
                }
                let mut icons = refs_of(files);
                if let Some(r) = icons[0].as_mut() {
                    r.2 = tint;
                }
                want_decoded(&icons);
                let s = state();
                s.known.lock().unwrap().insert(dir.clone(), Found { icons, color, own: own_set, mtime, checked: Instant::now() });
                s.pending.lock().unwrap().remove(&dir);
                if let Some(wake) = s.wake.lock().unwrap().as_ref() {
                    wake();
                }
            }
        });
        State {
            known: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashSet::new()),
            decoded: Mutex::new(Vec::new()),
            tex: Mutex::new(HashMap::new()),
            defaults: Mutex::new([None, None]),
            tx,
            wake: Mutex::new(None),
        }
    })
}

/// Repaint when answers come in. Also loads the default pictures.
pub fn set_wake(wake: Arc<dyn Fn() + Send + Sync>) {
    *state().wake.lock().unwrap() = Some(wake);
    reload_defaults();
}

fn reload_defaults() {
    let _ = state().tx.send(Job::Defaults);
}

/// Uploads pictures the worker decoded. Call once per frame.
pub fn poll(ctx: &Context) {
    let s = state();
    // The color rules file was saved: look the folders up again (their colors may have changed).
    if crate::colorrules::changed() {
        s.known.lock().unwrap().clear();
        ctx.request_repaint();
    }
    let done: Vec<_> = std::mem::take(&mut *s.decoded.lock().unwrap());
    if done.is_empty() {
        return;
    }
    let mut tex = s.tex.lock().unwrap();
    for (r, img) in done {
        // Mipmaps: a 256 px picture shown at 16 px in Details stays smooth.
        let opts = TextureOptions { mipmap_mode: Some(TextureFilter::Linear), ..TextureOptions::LINEAR };
        let handle = img.map(|img| ctx.load_texture(format!("foldericon:{}:{:?}", r.0.display(), r.2), img, opts));
        if handle.is_none() {
            // Unreadable picture: don't try again until the file changes (its stamp does).
            tex.insert(r, None);
        } else {
            tex.insert(r, handle);
        }
    }
    ctx.request_repaint();
}

fn ask(dir: &Path) {
    let s = state();
    if s.pending.lock().unwrap().insert(dir.to_path_buf()) {
        let _ = s.tx.send(Job::Lookup(dir.to_path_buf()));
    }
}

/// Look up `dir` again (its icons were just changed).
pub fn forget(dir: &Path) {
    state().known.lock().unwrap().remove(dir);
}

/// What to draw for a folder with a custom icon.
pub struct Look {
    pub tex: TextureId,
    pub size: Vec2,
    /// Draw the small paper badge (has loose files, but only a Normal icon is set).
    pub badge: bool,
}

/// Picks what to draw. A folder's own pictures win; a folder with only a "loose" picture of its own falls back to
/// the default Normal; a folder with none of its own uses the defaults.
fn resolve(own: &[Option<IconRef>; 2], defaults: &[Option<IconRef>; 2]) -> [Option<IconRef>; 2] {
    match own {
        [None, None] => defaults.clone(),
        [n, l] => [n.clone().or(defaults[0].clone()), l.clone()],
    }
}

fn look_of(found: &Found, loose: bool) -> Option<Look> {
    let defaults = state().defaults.lock().unwrap().clone();
    let found = &Found { icons: resolve(&found.icons, &defaults), ..found.clone() };
    let tex = state().tex.lock().unwrap();
    let get = |r: &Option<IconRef>| r.as_ref().and_then(|r| tex.get(r)).and_then(|t| t.as_ref()).map(|t| (t.id(), t.size_vec2()));
    if loose {
        if let Some((tex, size)) = get(&found.icons[1]) {
            return Some(Look { tex, size, badge: false });
        }
        return get(&found.icons[0]).map(|(tex, size)| Look { tex, size, badge: true });
    }
    get(&found.icons[0]).map(|(tex, size)| Look { tex, size, badge: false })
}

/// For a folder in the file list (its modified time is known; looked up again when that changes).
pub fn look(dir: &Path, mtime: Option<SystemTime>, loose: bool) -> Option<Look> {
    if crate::platform::is_network_path(dir) {
        return None;
    }
    let found = state().known.lock().unwrap().get(dir).cloned();
    match found {
        Some(f) => {
            if mtime.is_some() && f.mtime != mtime {
                ask(dir);
            }
            look_of(&f, loose)
        }
        None => {
            ask(dir);
            None
        }
    }
}

/// For a sidebar folder (looked up again every half a minute).
pub fn look_periodic(dir: &Path, loose: bool) -> Option<Look> {
    if crate::platform::is_network_path(dir) {
        return None;
    }
    let found = state().known.lock().unwrap().get(dir).cloned();
    match found {
        Some(f) => {
            if f.checked.elapsed() > RECHECK {
                ask(dir);
            }
            look_of(&f, loose)
        }
        None => {
            ask(dir);
            None
        }
    }
}

/// A folder's name colour, for the file list (looked up again when its modified time changes).
pub fn color(dir: &Path, mtime: Option<SystemTime>) -> Option<Color32> {
    if crate::platform::is_network_path(dir) {
        return None;
    }
    let found = state().known.lock().unwrap().get(dir).map(|f| (f.color, f.mtime));
    match found {
        Some((c, known)) => {
            if mtime.is_some() && known != mtime {
                ask(dir);
            }
            c
        }
        None => {
            ask(dir);
            None
        }
    }
}

/// A folder's name colour, for the sidebar and the path bar (looked up again every half a minute).
pub fn color_periodic(dir: &Path) -> Option<Color32> {
    if crate::platform::is_network_path(dir) {
        return None;
    }
    let found = state().known.lock().unwrap().get(dir).map(|f| (f.color, f.checked));
    match found {
        Some((c, checked)) => {
            if checked.elapsed() > RECHECK {
                ask(dir);
            }
            c
        }
        None => {
            ask(dir);
            None
        }
    }
}

/// The folder has a color of its own (set on it, not from a rules file), as far as is known yet.
pub fn has_own_color(dir: &Path) -> bool {
    state().known.lock().unwrap().get(dir).is_some_and(|f| f.own)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(color: [u8; 4], w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba(color));
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn base(name: &str) -> PathBuf {
        let b = std::env::temp_dir().join(format!("yile-fi-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&b);
        std::fs::create_dir_all(&b).unwrap();
        b
    }

    #[test]
    fn shrinks_big_pictures() {
        let b = base("shrink");
        std::fs::write(b.join("big.png"), png([1, 2, 3, 255], 1000, 500)).unwrap();
        let out = prepare_picture(&b.join("big.png")).unwrap();
        let img = image::load_from_memory(&out).unwrap();
        assert_eq!((img.width(), img.height()), (256, 128));
        assert!(prepare_picture(&b.join("nope.txt")).is_err());
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn folder_storage_and_switching_to_drive() {
        let b = base("store");
        let dir = b.join("Pics");
        std::fs::create_dir_all(&dir).unwrap();
        let red = Arc::new(png([255, 0, 0, 255], 8, 8));
        apply(&dir, &Change::Set(red.clone()), &Change::Clear, Storage::Folder).unwrap();
        let (files, st) = current(&dir).unwrap();
        assert_eq!(st, Storage::Folder);
        assert!(files[0].is_some() && files[1].is_none());

        // Keep moves the picture to the other storage; the folder's own copy goes (and its empty .ycore).
        apply(&dir, &Change::Keep, &Change::Keep, Storage::Drive).unwrap();
        assert!(!dir.join(crate::ycore::NAME).exists());
        let (files, st) = current(&dir).unwrap();
        assert_eq!(st, Storage::Drive);
        assert_eq!(std::fs::read(files[0].as_ref().unwrap()).unwrap(), *red);

        // A rename follows in the index, children included.
        let child = dir.join("Sub");
        std::fs::create_dir_all(&child).unwrap();
        apply(&child, &Change::Clear, &Change::Set(red.clone()), Storage::Drive).unwrap();
        let moved = b.join("Photos");
        std::fs::rename(&dir, &moved).unwrap();
        follow_move(&dir, &moved);
        assert!(current(&dir).is_none());
        assert_eq!(current(&moved).unwrap().1, Storage::Drive);
        assert!(current(&moved.join("Sub")).unwrap().0[1].is_some());

        // Clearing everything removes the entries; clean-up drops folders that are gone.
        apply(&moved, &Change::Clear, &Change::Clear, Storage::Drive).unwrap();
        assert!(current(&moved).is_none());
        std::fs::remove_dir_all(&moved).unwrap();
        assert!(clean_up(&[]) >= 1);
        let (store, key, _) = store_for(&moved.join("Sub"));
        assert!(!read_index(&store).folders.contains_key(&key));
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn default_icons_fill_in() {
        let green = Arc::new(png([0, 255, 0, 255], 4, 4));
        set_defaults(&Change::Set(green.clone()), &Change::Keep).unwrap();
        let [n, l] = default_files();
        assert_eq!(std::fs::read(n.unwrap()).unwrap(), *green);
        assert!(l.is_none());
        // Folder with nothing of its own -> defaults; with only a loose picture -> default Normal + its own loose.
        let d = Some((PathBuf::from("/d.png"), (1, 1), None));
        let dl = Some((PathBuf::from("/dl.png"), (1, 1), None));
        let own = Some((PathBuf::from("/own.png"), (1, 1), None));
        let defaults = [d.clone(), dl.clone()];
        assert_eq!(resolve(&[None, None], &defaults), [d.clone(), dl]);
        assert_eq!(resolve(&[None, own.clone()], &defaults), [d, own.clone()]);
        // Its own Normal wins and the default loose picture isn't mixed in (it gets the paper badge instead).
        assert_eq!(resolve(&[own.clone(), None], &defaults), [own, None]);
        set_defaults(&Change::Clear, &Change::Clear).unwrap();
        // The picture is read in the background; where a file in use only goes once it's closed, give that a moment.
        for _ in 0..100 {
            if default_files() == [None, None] {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(default_files(), [None, None]);
    }

    #[test]
    fn colors_both_ways_and_icons_leave_them_alone() {
        let b = base("color");
        let dir = b.join("C");
        std::fs::create_dir_all(&dir).unwrap();
        set_color(&dir, Some("red"), Storage::Folder).unwrap();
        assert_eq!(own_color(&dir).as_deref(), Some("red"));
        // To the drive index: the folder's own file (and its empty .ycore) goes.
        set_color(&dir, Some("blue"), Storage::Drive).unwrap();
        assert!(!dir.join(crate::ycore::NAME).exists());
        let (store, key, _) = store_for(&dir);
        assert_eq!(read_index(&store).folders[&key].color.as_deref(), Some("blue"));
        // Setting and clearing icons keeps the colour.
        let px = Arc::new(png([0, 0, 255, 255], 4, 4));
        apply(&dir, &Change::Set(px), &Change::Clear, Storage::Drive).unwrap();
        apply(&dir, &Change::Clear, &Change::Clear, Storage::Drive).unwrap();
        assert_eq!(read_index(&store).folders[&key].color.as_deref(), Some("blue"));
        set_color(&dir, None, Storage::Drive).unwrap();
        assert!(!read_index(&store).folders.contains_key(&key));
        assert!(color_of("nope").is_none());
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn own_icons_win() {
        let b = base("win");
        let dir = b.join("A");
        std::fs::create_dir_all(&dir).unwrap();
        let blue = Arc::new(png([0, 0, 255, 255], 4, 4));
        set_drive_entry(&dir, &[Some(blue.clone()), None]).unwrap();
        write_own(&dir, &[None, Some(blue)]).unwrap();
        let (files, st) = current(&dir).unwrap();
        assert_eq!(st, Storage::Folder);
        assert!(files[0].is_none() && files[1].is_some());
        apply(&dir, &Change::Clear, &Change::Clear, Storage::Folder).unwrap();
        assert!(current(&dir).is_none());
        let _ = std::fs::remove_dir_all(&b);
    }
}

#[cfg(test)]
mod tint_tests {
    use super::*;

    fn icons() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("Icons").join("Yile")
    }

    /// Tinting Yile's yellow icons gives what make-folder-icons.py draws in that colour (it used to ship those).
    #[test]
    fn tinted_icons_match_the_drawn_colours() {
        for name in ["Art", "Games", "Private", "Web/Booru"] {
            let before = decode_tinted(&icons().join(format!("{name}.png")), None).unwrap();
            let img = decode_tinted(&icons().join(format!("{name}.png")), Some([96, 165, 250])).unwrap();
            assert!(img.pixels != before.pixels, "{name} wasn't tinted");
            // Opaque front of the folder: exactly the colour; the symbol: its 0.48 shade.
            let front = img.pixels.iter().filter(|p| p.a() == 255).map(|p| [p.r(), p.g(), p.b()]).max().unwrap();
            assert_eq!(front, [96, 165, 250], "{name}");
        }
    }

    #[test]
    fn other_pictures_are_left_alone() {
        // A picture in other colours (a photo, someone's own icon) mustn't be recoloured.
        let mut blue = [30, 120, 200, 255].repeat(16);
        tint_yile_palette(&mut blue, [248, 113, 113]);
        assert_eq!(blue, [30, 120, 200, 255].repeat(16));
        // A grey (white-ish) picture isn't Yile's yellow either.
        let mut grey = [200, 200, 200, 255].repeat(16);
        tint_yile_palette(&mut grey, [248, 113, 113]);
        assert_eq!(grey, [200, 200, 200, 255].repeat(16));
        // One stray pixel of another colour is enough to leave a picture alone.
        let mut mixed = [240, 184, 64, 255].repeat(15);
        mixed.extend([30, 120, 200, 255]);
        let was = mixed.clone();
        tint_yile_palette(&mut mixed, [248, 113, 113]);
        assert_eq!(mixed, was);
        // All Yile yellow: tinted, shades kept.
        let mut ours = [240, 184, 64, 255, 115, 88, 31, 255].repeat(2);
        tint_yile_palette(&mut ours, [248, 113, 113]);
        assert_eq!(&ours[..8], &[248, 113, 113, 255, 119, 54, 54, 255]);
    }
}
