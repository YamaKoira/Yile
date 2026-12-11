//! Yile's own trash. Deleting is a rename into a trash folder on the same drive (`<drive>\.yuva\trash`, or a folder in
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
}

static LOCK: Mutex<()> = Mutex::new(());
const INDEX: &str = ".index.json";

fn local_trash() -> PathBuf {
    directories::ProjectDirs::from("", "Yama", "Yile").map(|d| d.data_local_dir().join("trash")).unwrap_or_else(|| std::env::temp_dir().join("yile-trash"))
}

/// Which trash folder takes files that live at `path`.
pub fn trash_dir_for(path: &Path) -> PathBuf {
    #[cfg(windows)]
    if let Some(root) = crate::thumbs::drive_root(path) {
        let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        if !root.to_string_lossy().trim_end_matches('\\').eq_ignore_ascii_case(system.trim_end_matches('\\')) {
            return root.join(".yuva").join("trash");
        }
    }
    let _ = path;
    local_trash()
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
        if name == INDEX || name == ".index.tmp" {
            continue;
        }
        let Some(mut e) = crate::model::FileEntry::from_dir_entry(&de) else { continue };
        if let Some(item) = index.get(&name) {
            e.origin = Some(item.orig.clone());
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
    is_all(p) || p == local_trash() || (p.file_name().is_some_and(|n| n == "trash") && p.parent().and_then(|x| x.file_name()).is_some_and(|n| n == ".yuva"))
}

/// Every trash folder that currently exists (for the sidebar menu).
pub fn existing_trash_dirs(drives: &[PathBuf]) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = drives.iter().map(|d| d.join(".yuva").join("trash")).chain(std::iter::once(local_trash())).filter(|p| p.is_dir()).collect();
    v.dedup();
    v
}

fn load(dir: &Path) -> Vec<TrashItem> {
    fs::read_to_string(dir.join(INDEX)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save(dir: &Path, items: &[TrashItem]) -> Result<(), String> {
    let tmp = dir.join(".index.tmp");
    fs::write(&tmp, serde_json::to_string_pretty(items).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    fs::rename(&tmp, dir.join(INDEX)).map_err(|e| e.to_string())
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Moves `paths` into `trash` (one folder), returning where each landed.
pub fn move_into(trash: &Path, paths: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let _g = LOCK.lock().unwrap();
    let fresh = !trash.exists();
    fs::create_dir_all(trash).map_err(|e| format!("Couldn't create the trash folder ({}): {e}", trash.display()))?;
    if fresh {
        if let Some(y) = trash.parent().filter(|p| p.file_name().is_some_and(|n| n == ".yuva")) {
            crate::platform::hide_path(y);
        }
    }
    let mut items = load(trash);
    let mut stored = Vec::new();
    let mut first_err: Option<String> = None;
    for p in paths {
        let Some(name) = p.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
        let is_dir = p.is_dir();
        let target = unique_path(trash, &name, is_dir);
        match fs::rename(p, &target) {
            Ok(()) => {
                items.push(TrashItem { stored: target.file_name().unwrap().to_string_lossy().into_owned(), orig: p.to_string_lossy().into_owned(), deleted: now(), is_dir });
                stored.push(target);
            }
            Err(e) => {
                first_err.get_or_insert(format!("{}: {e}", p.display()));
            }
        }
    }
    save(trash, &items)?;
    match first_err {
        Some(e) if stored.is_empty() => Err(e),
        _ => Ok(stored),
    }
}

pub fn move_to_trash(paths: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let mut by_dir: HashMap<PathBuf, Vec<PathBuf>> = HashMap::new();
    for p in paths {
        by_dir.entry(trash_dir_for(p)).or_default().push(p.clone());
    }
    let mut out = Vec::new();
    for (dir, list) in by_dir {
        out.extend(move_into(&dir, &list)?);
    }
    Ok(out)
}

/// Puts items back where they were deleted from (under a new name if something is there now).
pub fn restore(stored: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let _g = LOCK.lock().unwrap();
    let mut restored = Vec::new();
    let mut by_dir: HashMap<PathBuf, Vec<&PathBuf>> = HashMap::new();
    for s in stored {
        if let Some(d) = s.parent() {
            by_dir.entry(d.to_path_buf()).or_default().push(s);
        }
    }
    for (dir, list) in by_dir {
        let mut items = load(&dir);
        for s in list {
            let name = s.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let Some(pos) = items.iter().position(|i| i.stored == name) else {
                return Err(format!("\"{name}\" has no recorded original location."));
            };
            let orig = PathBuf::from(&items[pos].orig);
            let parent = orig.parent().ok_or("The original folder is unknown.")?;
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            let target = if orig.exists() { unique_path(parent, &orig.file_name().unwrap_or_default().to_string_lossy(), items[pos].is_dir) } else { orig };
            fs::rename(s, &target).map_err(|e| format!("{}: {e}", s.display()))?;
            restored.push(target);
            items.remove(pos);
        }
        save(&dir, &items)?;
    }
    Ok(restored)
}

/// Deletes items from the trash for good.
pub fn purge(stored: &[PathBuf]) -> Result<(), String> {
    let _g = LOCK.lock().unwrap();
    for s in stored {
        crate::files::ops::remove_any(s).map_err(|e| format!("{}: {e}", s.display()))?;
        if let Some(dir) = s.parent() {
            let name = s.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let mut items = load(dir);
            items.retain(|i| i.stored != name);
            let _ = save(dir, &items);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trash_restore_and_purge() {
        let root = std::env::temp_dir().join(format!("yile-trash-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("docs/sub")).unwrap();
        fs::write(root.join("docs/a.txt"), b"a").unwrap();
        fs::write(root.join("docs/sub/b.txt"), b"b").unwrap();
        let trash = root.join(".yuva").join("trash");
        assert!(is_trash_dir(&trash));
        assert!(is_trash_dir(&all_path()) && is_all(&all_path()));

        let stored = move_into(&trash, &[root.join("docs/a.txt"), root.join("docs/sub")]).unwrap();
        assert_eq!(stored.len(), 2);
        assert!(!root.join("docs/a.txt").exists() && !root.join("docs/sub").exists());
        assert_eq!(load(&trash).len(), 2);

        // Something new took the old name: the restored copy gets a free one instead of overwriting.
        fs::write(root.join("docs/a.txt"), b"new").unwrap();
        let back = restore(&stored).unwrap();
        assert_eq!(fs::read(root.join("docs/a.txt")).unwrap(), b"new");
        assert!(back.iter().any(|p| p.ends_with("a (2).txt")));
        assert!(root.join("docs/sub/b.txt").exists());
        assert!(load(&trash).is_empty());

        // The combined view lists items from every known trash, with where they came from.
        let other = root.join("other").join(".yuva").join("trash");
        fs::write(root.join("docs/x.txt"), b"x").unwrap();
        fs::create_dir_all(root.join("other/docs")).unwrap();
        fs::write(root.join("other/docs/x.txt"), b"y").unwrap();
        move_into(&trash, &[root.join("docs/x.txt")]).unwrap();
        move_into(&other, &[root.join("other/docs/x.txt")]).unwrap();
        set_known(&[trash.clone(), other.clone()]);
        let combined: Vec<_> = all_entries().into_iter().filter(|e| e.path.starts_with(&root)).collect();
        assert_eq!(combined.len(), 2);
        assert!(combined.iter().all(|e| e.name.starts_with("x.txt (") && e.origin.as_deref().is_some_and(|o| o.ends_with("x.txt"))));
        // Restoring from the combined view works per item, whichever trash it is in.
        let paths: Vec<PathBuf> = combined.iter().map(|e| e.path.clone()).collect();
        restore(&paths).unwrap();
        assert!(root.join("docs/x.txt").exists() && root.join("other/docs/x.txt").exists());
        set_known(&[]);

        let again = move_into(&trash, &[root.join("docs/a (2).txt")]).unwrap();
        purge(&again).unwrap();
        assert!(!again[0].exists() && load(&trash).is_empty());
        fs::remove_dir_all(&root).unwrap();
    }
}
