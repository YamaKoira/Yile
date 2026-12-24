//! Yile's own trash. Deleting is a rename into a trash folder on the same drive (`<drive>\.ycore\trash`, or a folder in
//! the user's local data for the system drive), so it is instant even for huge folders, never crosses drives, and can
//! be restored exactly. A small index remembers where everything came from.

use crate::files::naming::unique_path;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct TrashItem {
    pub stored: String,
    pub orig: String,
    pub deleted: u64,
    pub is_dir: bool,
    /// Where it was, from the root of its drive ("home/yama/a.txt"): still right when the drive gets another letter, is
    /// mounted somewhere else, or is used from the other system (Windows / Linux). Not on the system drive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rel: Option<String>,
}

/// The root of the drive a trash folder is on (`H:\` for `H:\.ycore\trash`). None for the local one.
fn root_of(trash: &Path) -> Option<&Path> {
    trash.parent().filter(|p| p.file_name().is_some_and(|n| n == crate::ycore::NAME)).and_then(Path::parent)
}

/// `path` below its drive's root, with forward slashes.
fn rel_of(trash: &Path, path: &Path) -> Option<String> {
    let parts: Vec<String> = path.strip_prefix(root_of(trash)?).ok()?.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    (!parts.is_empty()).then(|| parts.join("/"))
}

impl TrashItem {
    fn new(trash: &Path, stored: &Path, from: &Path, is_dir: bool) -> Self {
        TrashItem {
            stored: stored.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            orig: from.to_string_lossy().into_owned(),
            deleted: now(),
            is_dir,
            rel: rel_of(trash, from),
        }
    }

    /// Where it goes back to, as this system spells it now. None when that can't be told (deleted under the other
    /// system by an older version, which only noted that system's own path).
    pub fn original(&self, trash: &Path) -> Option<PathBuf> {
        if let Some(root) = root_of(trash) {
            // "H:\home\a.txt", noted by an older version: the part after the drive is still right.
            let b = self.orig.as_bytes();
            let old = (b.len() > 3 && b[0].is_ascii_alphabetic() && &b[1..3] == b":\\").then(|| self.orig[3..].replace('\\', "/"));
            if let Some(rel) = self.rel.clone().or(old) {
                let parts: Vec<&str> = rel.split('/').filter(|p| !p.is_empty()).collect();
                let odd = |p: &&str| matches!(*p, "." | "..") || (cfg!(windows) && p.contains([':', '\\']));
                if !parts.is_empty() && !parts.iter().any(odd) {
                    return Some(parts.iter().fold(root.to_path_buf(), |p, s| p.join(s)));
                }
            }
        }
        let p = PathBuf::from(&self.orig);
        p.is_absolute().then_some(p)
    }
}

/// Yile's and Yuva's own files in a trash folder: the index, its lock, half-written copies, set-aside damaged ones.
fn is_bookkeeping(name: &str) -> bool {
    name == INDEX || name == LOCK_FILE || name.starts_with(".index.damaged-") || (name.starts_with(".index.") && name.ends_with(".tmp"))
}

static LOCK: Mutex<()> = Mutex::new(());
const INDEX: &str = ".index.json";
const LOCK_FILE: &str = ".index.lock";

fn local_trash() -> PathBuf {
    directories::ProjectDirs::from("", "Yama", "Yile").map(|d| d.data_local_dir().join("trash")).unwrap_or_else(|| std::env::temp_dir().join("yile-trash"))
}

/// Which trash folder takes files that live at `path`.
pub fn trash_dir_for(path: &Path) -> PathBuf {
    crate::ycore::dir_for(path).map(|store| store.join("trash")).unwrap_or_else(local_trash)
}

/// The combined trash: every drive's trash in one list. Not a real folder (':' can't be in a Windows name, so no real
/// folder can ever have this path).
pub const ALL: &str = "::trash::";

pub fn all_path() -> PathBuf {
    PathBuf::from(ALL)
}

pub fn is_all(p: &Path) -> bool {
    p.as_os_str() == ALL
}

/// The trash folders found on the drives (refreshed with the drive list).
static KNOWN: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

pub fn set_known(dirs: &[PathBuf]) {
    *KNOWN.lock().unwrap() = dirs.to_vec();
}

/// Every trash folder that exists, the local one included.
pub fn all_dirs() -> Vec<PathBuf> {
    let mut v = KNOWN.lock().unwrap().clone();
    let local = local_trash();
    if local.is_dir() && !v.contains(&local) {
        v.push(local);
    }
    v.retain(|d| d.is_dir());
    v
}

/// The items of one trash folder, with where each came from (and the date shown is when it was deleted).
pub fn entries_of(dir: &Path) -> Vec<crate::model::FileEntry> {
    let index: HashMap<String, TrashItem> = load(dir).into_iter().map(|i| (i.stored.clone(), i)).collect();
    let Ok(rd) = fs::read_dir(dir) else { return Vec::new() };
    let mut out = Vec::new();
    for de in rd.flatten() {
        let name = de.file_name().to_string_lossy().into_owned();
        if is_bookkeeping(&name) {
            continue;
        }
        let Some(mut e) = crate::model::FileEntry::from_dir_entry(&de) else { continue };
        if let Some(item) = index.get(&name) {
            e.origin = Some(item.original(dir).map_or_else(|| item.orig.clone(), |p| p.to_string_lossy().into_owned()));
            e.modified = Some(UNIX_EPOCH + std::time::Duration::from_secs(item.deleted));
        }
        e.hidden = false;
        out.push(e);
    }
    out
}

/// A short name for the drive a trash folder belongs to ("D:"), to tell apart items with the same name.
fn drive_label(dir: &Path) -> String {
    if *dir == local_trash() {
        return std::env::var("SystemDrive").unwrap_or_else(|_| "local".into());
    }
    dir.parent()
        .and_then(Path::parent)
        .map(|root| root.to_string_lossy().trim_end_matches(['\\', '/']).to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| dir.display().to_string())
}

/// Everything in every trash, for the combined view. Items with the same name on different drives get the drive
/// added to the name shown ("photo.jpg (D:)"); their real paths are untouched.
pub fn all_entries() -> Vec<crate::model::FileEntry> {
    let mut all: Vec<(String, crate::model::FileEntry)> = Vec::new();
    for dir in all_dirs() {
        let label = drive_label(&dir);
        all.extend(entries_of(&dir).into_iter().map(|e| (label.clone(), e)));
    }
    let mut counts: HashMap<String, usize> = HashMap::new();
    for (_, e) in &all {
        *counts.entry(e.key.clone()).or_default() += 1;
    }
    all.into_iter()
        .map(|(label, mut e)| {
            if counts.get(&e.key).copied().unwrap_or(0) > 1 {
                e.name = format!("{} ({label})", e.name);
                e.key = e.name.to_lowercase();
                e.id = e.name.clone();
            }
            e
        })
        .collect()
}

pub fn is_trash_dir(p: &Path) -> bool {
    is_all(p) || p == local_trash() || (p.file_name().is_some_and(|n| n == "trash") && p.parent().and_then(|x| x.file_name()).is_some_and(|n| n == crate::ycore::NAME))
}

/// Every trash folder that currently exists (for the sidebar menu).
pub fn existing_trash_dirs(drives: &[PathBuf]) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = drives.iter().map(|d| d.join(crate::ycore::NAME).join("trash")).chain(std::iter::once(local_trash())).filter(|p| p.is_dir()).collect();
    v.dedup();
    v
}

/// Reading only (listing the trash): a damaged index just means no "came from" shown.
fn load(dir: &Path) -> Vec<TrashItem> {
    read_index(dir).unwrap_or_default()
}

/// The index as written. Err = it's there but can't be read (damaged). Single bad entries are skipped, not fatal.
fn read_index(dir: &Path) -> Result<Vec<TrashItem>, ()> {
    let text = match fs::read_to_string(dir.join(INDEX)) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(()),
    };
    let values: Vec<serde_json::Value> = serde_json::from_str(&text).map_err(|_| ())?;
    Ok(values.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect())
}

/// For changing the index (the lock is held). A damaged index is never written over: it's kept beside it as
/// `.index.damaged-<time>.json` (the original locations in it can still be read by hand), and a new one starts.
fn load_for_change(dir: &Path) -> Vec<TrashItem> {
    match read_index(dir) {
        Ok(items) => items,
        Err(()) => {
            let _ = fs::rename(dir.join(INDEX), dir.join(format!(".index.damaged-{}.json", now())));
            Vec::new()
        }
    }
}

fn save(dir: &Path, items: &[TrashItem]) -> Result<(), String> {
    // Per process, so two programs saving at once never write the same temporary file.
    let tmp = dir.join(format!(".index.{}.tmp", std::process::id()));
    let text = serde_json::to_string_pretty(items).map_err(|e| e.to_string())?;
    let write = || -> std::io::Result<()> {
        use std::io::Write;
        let mut f = fs::File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        // On the disk before it takes the old one's place: a power cut must not leave an empty index.
        f.sync_all()?;
        drop(f);
        crate::config::replace_file(&tmp, &dir.join(INDEX))
    };
    write().map_err(|e| {
        let _ = fs::remove_file(&tmp);
        e.to_string()
    })
}

/// Held while one trash folder's index is read, changed and written. Other Yile windows (separate programs) and
/// Yuva take the same lock (`.index.lock`), so nobody's update is lost. The system lets go of it by itself if a
/// program closes or crashes while holding it, so it can never get stuck.
struct IndexLock {
    _file: fs::File,
}

fn lock_index(dir: &Path) -> Result<IndexLock, String> {
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(LOCK_FILE))
        .map_err(|e| format!("Couldn't open the trash's lock ({}): {e}", dir.display()))?;
    match file.lock() {
        Ok(()) => {}
        // A filesystem without locks: carry on without, rather than not having a trash there at all.
        Err(e) if e.kind() == std::io::ErrorKind::Unsupported => {}
        Err(e) => return Err(format!("Couldn't lock the trash ({}): {e}", dir.display())),
    }
    Ok(IndexLock { _file: file })
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Moves `paths` into `trash` (one folder). Returns where each landed, and the first error if some couldn't go
/// (the rest still went).
pub fn move_into(trash: &Path, paths: &[PathBuf]) -> (Vec<PathBuf>, Option<String>) {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fresh = !trash.exists();
    if let Err(e) = fs::create_dir_all(trash) {
        return (Vec::new(), Some(format!("Couldn't create the trash folder ({}): {e}", trash.display())));
    }
    if fresh {
        if let Some(y) = trash.parent().filter(|p| p.file_name().is_some_and(|n| n == crate::ycore::NAME)) {
            crate::platform::hide_path(y);
        }
    }
    let _lock = match lock_index(trash) {
        Ok(l) => l,
        Err(e) => return (Vec::new(), Some(e)),
    };
    let mut items = load_for_change(trash);
    // First where everything comes from, then the moving: closing Yile, a crash or a full drive in the middle can't
    // leave things in the trash that nobody knows the place of any more. (An entry too many does no harm.)
    let mut taken: std::collections::HashSet<String> = Default::default();
    let mut plan: Vec<(&PathBuf, PathBuf)> = Vec::new();
    for p in paths {
        let Some(name) = p.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
        let is_dir = p.is_dir();
        let target = free_in_trash(trash, &name, is_dir, &taken);
        let item = TrashItem::new(trash, &target, p, is_dir);
        taken.insert(item.stored.to_lowercase());
        // An old entry with this name is of something that left the trash some other way.
        items.retain(|i| i.stored != item.stored);
        items.push(item);
        plan.push((p, target));
    }
    if let Err(e) = save(trash, &items) {
        return (Vec::new(), Some(format!("Nothing was moved to the trash: couldn't note where it came from ({e}).")));
    }
    let mut stored = Vec::new();
    let mut first_err: Option<String> = None;
    let mut failed: Vec<String> = Vec::new();
    for (p, target) in plan {
        // (Linux: a place without a trash of its own, like /tmp or a drive only root may write to the top of, uses
        // the one in your home folder. That can be another drive: copied over then.)
        match crate::files::ops::rename_or_copy(p, &target) {
            Ok(()) => stored.push(target),
            // Copied, but the original can't be deleted: the copy goes again, everything is as it was.
            Err(e) => {
                if fs::symlink_metadata(p).is_ok() && fs::symlink_metadata(&target).is_ok() && p.is_file() {
                    let _ = fs::remove_file(&target);
                }
                failed.push(target.file_name().unwrap_or_default().to_string_lossy().into_owned());
                first_err.get_or_insert(format!("{}: {e}", p.display()));
            }
        }
    }
    if !failed.is_empty() {
        // (A folder that could only be removed in part keeps its complete copy here, and its place in the list.)
        items.retain(|i| !failed.contains(&i.stored) || fs::symlink_metadata(trash.join(&i.stored)).is_ok());
        let _ = save(trash, &items);
    }
    (stored, first_err)
}

/// A free name in the trash: not there, not given out in this round, and never one of the trash's own files' (a file
/// called ".index.json" would be overwritten by the index).
fn free_in_trash(trash: &Path, name: &str, is_dir: bool, taken: &std::collections::HashSet<String>) -> PathBuf {
    let name = if name.to_lowercase().starts_with(".index.") { format!("_{name}") } else { name.to_owned() };
    let first = unique_path(trash, &name, is_dir);
    let is_taken = |p: &Path| p.file_name().is_some_and(|n| taken.contains(&n.to_string_lossy().to_lowercase()));
    if !is_taken(&first) {
        return first;
    }
    let (stem, ext) = crate::files::batch::split_name(&name, is_dir);
    (2..).map(|n| trash.join(format!("{stem} ({n}){ext}"))).find(|p| fs::symlink_metadata(p).is_err() && !is_taken(p)).unwrap()
}

/// Into the trash of each item's own drive. Returns what went where, and the first error if something didn't.
pub fn move_to_trash_partly(paths: &[PathBuf]) -> (Vec<PathBuf>, Option<String>) {
    let mut by_dir: HashMap<PathBuf, Vec<PathBuf>> = HashMap::new();
    for p in paths {
        by_dir.entry(trash_dir_for(p)).or_default().push(p.clone());
    }
    let mut out = Vec::new();
    let mut first_err = None;
    for (dir, list) in by_dir {
        let (done, err) = move_into(&dir, &list);
        out.extend(done);
        if let Some(e) = err {
            first_err.get_or_insert(e);
        }
    }
    (out, first_err)
}

/// [`move_to_trash_partly`] as all-or-error: Err only when nothing at all went.
pub fn move_to_trash(paths: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    match move_to_trash_partly(paths) {
        (done, Some(e)) if done.is_empty() => Err(e),
        (done, _) => Ok(done),
    }
}

/// Puts items back where they were deleted from (under a new name if something is there now). Keeps going past
/// an item that can't go back; the index is always saved for what did, so nothing restored stays listed.
pub fn restore(stored: &[PathBuf]) -> (Vec<PathBuf>, Option<String>) {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut restored = Vec::new();
    let mut first_err: Option<String> = None;
    let mut by_dir: HashMap<PathBuf, Vec<&PathBuf>> = HashMap::new();
    for s in stored {
        if let Some(d) = s.parent() {
            by_dir.entry(d.to_path_buf()).or_default().push(s);
        }
    }
    for (dir, list) in by_dir {
        let _lock = match lock_index(&dir) {
            Ok(l) => l,
            Err(e) => {
                first_err.get_or_insert(e);
                continue;
            }
        };
        let mut items = load_for_change(&dir);
        let before = items.len();
        for s in list {
            if let Err(e) = restore_one(s, &mut items, &mut restored) {
                first_err.get_or_insert(e);
            }
        }
        if items.len() != before {
            if let Err(e) = save(&dir, &items) {
                first_err.get_or_insert(format!("Couldn't update the trash's list of original locations: {e}"));
            }
        }
    }
    (restored, first_err)
}

fn restore_one(s: &Path, items: &mut Vec<TrashItem>, restored: &mut Vec<PathBuf>) -> Result<(), String> {
    let name = s.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    // The newest entry with that name (older versions could leave one behind of something else).
    let Some(pos) = items.iter().rposition(|i| i.stored == name) else {
        return Err(format!("\"{name}\" has no recorded original location."));
    };
    let Some(orig) = s.parent().and_then(|dir| items[pos].original(dir)) else {
        return Err(format!("\"{name}\" was deleted from {}, which isn't a place on this system.", items[pos].orig));
    };
    let parent = orig.parent().ok_or("The original folder is unknown.")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let target = if fs::symlink_metadata(&orig).is_ok() { unique_path(parent, &orig.file_name().unwrap_or_default().to_string_lossy(), items[pos].is_dir) } else { orig };
    crate::files::ops::rename_or_copy(s, &target).map_err(|e| format!("{}: {e}", s.display()))?;
    restored.push(target);
    items.remove(pos);
    Ok(())
}

/// Deletes items from the trash for good. Carries on past one that can't go (in use, no permission) and reports the
/// first of those; the list of each trash folder is updated once, at the end.
pub fn purge(stored: &[PathBuf]) -> Result<(), String> {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (mut failed, mut first_err) = (0, None::<String>);
    let mut dirs: Vec<&Path> = Vec::new();
    for s in stored {
        if let Err(e) = crate::files::ops::remove_any(s) {
            if e.kind() != std::io::ErrorKind::NotFound {
                failed += 1;
                first_err.get_or_insert(format!("{}: {e}", s.display()));
            }
        }
        if let Some(d) = s.parent().filter(|d| !dirs.contains(d)) {
            dirs.push(d);
        }
    }
    for dir in dirs {
        let Ok(_lock) = lock_index(dir) else { continue };
        let mut items = load_for_change(dir);
        let before = items.len();
        // Whatever isn't there any more is off the list (also things that were dragged out of the trash by hand).
        items.retain(|i| fs::symlink_metadata(dir.join(&i.stored)).is_ok());
        if items.len() != before {
            let _ = save(dir, &items);
        }
    }
    match first_err {
        Some(e) if failed > 1 => Err(format!("{failed} items couldn't be deleted (first: {e})")),
        Some(e) => Err(e),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok((done, err): (Vec<PathBuf>, Option<String>)) -> Vec<PathBuf> {
        assert_eq!(err, None);
        done
    }

    fn base(name: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("yile-trash-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let trash = root.join(crate::ycore::NAME).join("trash");
        (root, trash)
    }

    #[test]
    fn a_damaged_index_is_set_aside_not_written_over() {
        let (root, trash) = base("damaged");
        fs::write(root.join("a.txt"), b"a").unwrap();
        fs::create_dir_all(&trash).unwrap();
        fs::write(trash.join(INDEX), b"[{\"stored\": \"old.txt\", \"orig\": \"C:\\\\x\\\\old.txt\", \"del").unwrap();
        ok(move_into(&trash, &[root.join("a.txt")]));
        let kept: Vec<_> = fs::read_dir(&trash).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with(".index.damaged-")).collect();
        assert_eq!(kept.len(), 1);
        assert!(fs::read_to_string(trash.join(&kept[0])).unwrap().contains("old.txt"));
        assert_eq!(load(&trash).len(), 1);
        // Bookkeeping files never show up as trash.
        assert_eq!(entries_of(&trash).len(), 1);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn things_go_back_even_when_the_drive_is_mounted_elsewhere() {
        let (root, trash) = base("moveddrive");
        fs::create_dir_all(root.join("docs")).unwrap();
        fs::write(root.join("docs/a.txt"), b"a").unwrap();
        ok(move_into(&trash, &[root.join("docs/a.txt")]));
        assert_eq!(load(&trash)[0].rel.as_deref(), Some("docs/a.txt"));
        // The drive turns up under another path (another letter, another mount point).
        let moved = root.with_file_name(format!("{}-elsewhere", root.file_name().unwrap().to_string_lossy()));
        let _ = fs::remove_dir_all(&moved);
        fs::rename(&root, &moved).unwrap();
        let trash = moved.join(crate::ycore::NAME).join("trash");
        assert!(entries_of(&trash)[0].origin.as_deref().unwrap().contains("-elsewhere"));
        ok(restore(&[trash.join("a.txt")]));
        assert!(moved.join("docs/a.txt").exists() && !root.exists());
        // Noted on Windows by an older version, put back on whatever system this is.
        fs::write(trash.join("b.txt"), b"b").unwrap();
        fs::write(trash.join(INDEX), br#"[{"stored":"b.txt","orig":"H:\\home\\yama\\b.txt","deleted":1,"is_dir":false}]"#).unwrap();
        ok(restore(&[trash.join("b.txt")]));
        assert!(moved.join("home/yama/b.txt").exists());
        // Nothing gets out of the drive this way.
        let bad = TrashItem { stored: "x".into(), orig: "x".into(), deleted: 1, is_dir: false, rel: Some("../../x".into()) };
        assert_eq!(bad.original(&trash), None);
        fs::remove_dir_all(&moved).unwrap();
    }

    #[test]
    fn the_index_never_eats_a_file_with_its_name() {
        let (root, trash) = base("indexname");
        for f in [".index.json", ".index.html", "same.txt"] {
            fs::write(root.join(f), f).unwrap();
        }
        fs::create_dir_all(root.join("other")).unwrap();
        fs::write(root.join("other/same.txt"), b"two").unwrap();
        let stored = ok(move_into(&trash, &[root.join(".index.json"), root.join(".index.html"), root.join("same.txt"), root.join("other/same.txt")]));
        assert_eq!(entries_of(&trash).len(), 4, "all of them are shown");
        ok(restore(&stored));
        assert_eq!(fs::read(root.join(".index.json")).unwrap(), b".index.json");
        assert_eq!(fs::read(root.join("other/same.txt")).unwrap(), b"two");
        fs::remove_dir_all(&root).unwrap();
    }

    /// Dragged out of the trash by hand, its entry stays behind; the next file of that name is restored to its own
    /// place, not to the first one's.
    #[test]
    fn a_leftover_entry_doesnt_misdirect_the_next_file_of_that_name() {
        let (root, trash) = base("leftover");
        for d in ["a", "b"] {
            fs::create_dir_all(root.join(d)).unwrap();
            fs::write(root.join(d).join("x.txt"), d).unwrap();
        }
        let s = ok(move_into(&trash, &[root.join("a/x.txt")]));
        fs::rename(&s[0], root.join("taken-out.txt")).unwrap();
        let s = ok(move_into(&trash, &[root.join("b/x.txt")]));
        assert_eq!(load(&trash).len(), 1);
        ok(restore(&s));
        assert_eq!(fs::read(root.join("b/x.txt")).unwrap(), b"b");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn what_cant_be_trashed_stays_and_isnt_listed() {
        let (root, trash) = base("cant");
        fs::write(root.join("a.txt"), b"a").unwrap();
        let (done, err) = move_into(&trash, &[root.join("missing.txt"), root.join("a.txt")]);
        assert!(err.is_some());
        assert_eq!((done.len(), load(&trash).len()), (1, 1));
        purge(&done).unwrap();
        assert!(load(&trash).is_empty());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_bad_entry_doesnt_lose_the_others() {
        let (root, trash) = base("badentry");
        fs::create_dir_all(&trash).unwrap();
        fs::write(trash.join(INDEX), br#"[{"stored":"a","orig":"/x/a","deleted":1,"is_dir":false},{"weird":true}]"#).unwrap();
        assert_eq!(load(&trash).len(), 1);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn restore_carries_on_and_saves_what_went_back() {
        let (root, trash) = base("partial");
        fs::create_dir_all(root.join("docs")).unwrap();
        fs::write(root.join("docs/a.txt"), b"a").unwrap();
        fs::write(root.join("docs/b.txt"), b"b").unwrap();
        let stored = ok(move_into(&trash, &[root.join("docs/a.txt"), root.join("docs/b.txt")]));
        // One item that has no record: an error for it, the other still goes back and leaves the index.
        fs::write(trash.join("stray.txt"), b"s").unwrap();
        let mut ask = stored.clone();
        ask.insert(0, trash.join("stray.txt"));
        let (back, err) = restore(&ask);
        assert!(err.is_some_and(|e| e.contains("stray.txt")));
        assert_eq!(back.len(), 2);
        assert!(load(&trash).is_empty());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_index_lock_shuts_out_other_handles() {
        let (root, trash) = base("lock");
        fs::create_dir_all(&trash).unwrap();
        let held = lock_index(&trash).unwrap();
        let other = fs::OpenOptions::new().read(true).write(true).open(trash.join(LOCK_FILE)).unwrap();
        assert!(other.try_lock().is_err());
        drop(held);
        assert!(other.try_lock().is_ok());
        drop(other);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn trash_restore_and_purge() {
        let root = std::env::temp_dir().join(format!("yile-trash-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("docs/sub")).unwrap();
        fs::write(root.join("docs/a.txt"), b"a").unwrap();
        fs::write(root.join("docs/sub/b.txt"), b"b").unwrap();
        let trash = root.join(crate::ycore::NAME).join("trash");
        assert!(is_trash_dir(&trash));
        assert!(is_trash_dir(&all_path()) && is_all(&all_path()));

        let stored = ok(move_into(&trash, &[root.join("docs/a.txt"), root.join("docs/sub")]));
        assert_eq!(stored.len(), 2);
        assert!(!root.join("docs/a.txt").exists() && !root.join("docs/sub").exists());
        assert_eq!(load(&trash).len(), 2);

        // Something new took the old name: the restored copy gets a free one instead of overwriting.
        fs::write(root.join("docs/a.txt"), b"new").unwrap();
        let back = ok(restore(&stored));
        assert_eq!(fs::read(root.join("docs/a.txt")).unwrap(), b"new");
        assert!(back.iter().any(|p| p.ends_with("a (2).txt")));
        assert!(root.join("docs/sub/b.txt").exists());
        assert!(load(&trash).is_empty());

        // The combined view lists items from every known trash, with where they came from.
        let other = root.join("other").join(crate::ycore::NAME).join("trash");
        fs::write(root.join("docs/x.txt"), b"x").unwrap();
        fs::create_dir_all(root.join("other/docs")).unwrap();
        fs::write(root.join("other/docs/x.txt"), b"y").unwrap();
        ok(move_into(&trash, &[root.join("docs/x.txt")]));
        ok(move_into(&other, &[root.join("other/docs/x.txt")]));
        set_known(&[trash.clone(), other.clone()]);
        let combined: Vec<_> = all_entries().into_iter().filter(|e| e.path.starts_with(&root)).collect();
        assert_eq!(combined.len(), 2);
        assert!(combined.iter().all(|e| e.name.starts_with("x.txt (") && e.origin.as_deref().is_some_and(|o| o.ends_with("x.txt"))));
        // Restoring from the combined view works per item, whichever trash it is in.
        let paths: Vec<PathBuf> = combined.iter().map(|e| e.path.clone()).collect();
        ok(restore(&paths));
        assert!(root.join("docs/x.txt").exists() && root.join("other/docs/x.txt").exists());
        set_known(&[]);

        let again = ok(move_into(&trash, &[root.join("docs/a (2).txt")]));
        purge(&again).unwrap();
        assert!(!again[0].exists() && load(&trash).is_empty());
        fs::remove_dir_all(&root).unwrap();
    }
}
