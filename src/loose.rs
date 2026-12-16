//! "Loose files": does a folder have at least one file directly inside it (not only subfolders)? Folders that do are
//! drawn with a sheet of paper sticking out, which helps when everything is meant to be sorted into subfolders.
//!
//! Answers come from one background worker and are remembered. A folder in the file list is checked again when its
//! modified time changes (adding, removing or renaming something inside changes it); sidebar folders are re-checked
//! every so often, right away when Yile changed them (recheck), and straight from the listing when they're open in a
//! pane (learn). The UI thread never touches the disk for this, so a sleeping drive can't stall it.
//!
//! Not counted: hidden or system files, `.ycore`, `desktop.ini`, `Thumbs.db`. Network folders are never checked.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

/// How long a sidebar folder's answer is trusted before it is checked again.
const RECHECK: Duration = Duration::from_secs(30);

#[derive(Clone, Copy)]
struct Known {
    loose: bool,
    /// The folder's modified time when it was checked.
    mtime: Option<SystemTime>,
    checked: Instant,
}

struct State {
    known: Mutex<HashMap<PathBuf, Known>>,
    pending: Mutex<HashSet<PathBuf>>,
    tx: Sender<PathBuf>,
    wake: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

fn state() -> &'static State {
    static STATE: OnceLock<State> = OnceLock::new();
    STATE.get_or_init(|| {
        let (tx, rx) = channel::<PathBuf>();
        let _ = std::thread::Builder::new().name("yile-loose".into()).spawn(move || {
            while let Ok(dir) = rx.recv() {
                let mtime = std::fs::metadata(&dir).and_then(|m| m.modified()).ok();
                let loose = has_loose_files(&dir);
                let s = state();
                s.known.lock().unwrap().insert(dir.clone(), Known { loose, mtime, checked: Instant::now() });
                s.pending.lock().unwrap().remove(&dir);
                if let Some(wake) = s.wake.lock().unwrap().as_ref() {
                    wake();
                }
            }
        });
        State { known: Mutex::new(HashMap::new()), pending: Mutex::new(HashSet::new()), tx, wake: Mutex::new(None) }
    })
}

/// Repaint when answers come in.
pub fn set_wake(wake: Arc<dyn Fn() + Send + Sync>) {
    *state().wake.lock().unwrap() = Some(wake);
}

fn ask(dir: &Path) {
    let s = state();
    if s.pending.lock().unwrap().insert(dir.to_path_buf()) {
        let _ = s.tx.send(dir.to_path_buf());
    }
}

/// For a folder in the file list, whose modified time is known: checked again when that changes.
/// Until the first answer is in, the folder is drawn plain.
pub fn query(dir: &Path, mtime: Option<SystemTime>) -> bool {
    if crate::platform::is_network_path(dir) {
        return false;
    }
    let known = state().known.lock().unwrap().get(dir).copied();
    match known {
        Some(k) if mtime.is_none() || k.mtime == mtime => k.loose,
        Some(k) => {
            ask(dir);
            k.loose
        }
        None => {
            ask(dir);
            false
        }
    }
}

/// For a sidebar folder (its modified time isn't at hand): checked again every half a minute.
pub fn query_periodic(dir: &Path) -> bool {
    if crate::platform::is_network_path(dir) {
        return false;
    }
    let known = state().known.lock().unwrap().get(dir).copied();
    match known {
        Some(k) => {
            if k.checked.elapsed() > RECHECK {
                ask(dir);
            }
            k.loose
        }
        None => {
            ask(dir);
            false
        }
    }
}

/// A folder Yile just changed (a copy, move, delete or trash finished): check it again now, instead of letting the
/// sidebar show the old answer for up to half a minute.
pub fn recheck(dir: &Path) {
    if !crate::platform::is_network_path(dir) {
        ask(dir);
    }
}

/// The folder open in a pane, whose listing is complete: its answer is known without touching the disk. Keeps the
/// sidebar's mark for that folder in step the moment the listing changes.
pub fn learn(dir: &Path, loose: bool) {
    let s = state();
    let mut known = s.known.lock().unwrap();
    let changed = known.get(dir).is_none_or(|k| k.loose != loose);
    known.insert(dir.to_path_buf(), Known { loose, mtime: None, checked: Instant::now() });
    drop(known);
    if changed {
        if let Some(wake) = s.wake.lock().unwrap().as_ref() {
            wake();
        }
    }
}

/// Whether a listed entry counts as a loose file (the same rules as has_loose_files).
pub fn counts(name: &str, is_dir: bool, hidden: bool) -> bool {
    !is_dir && !hidden && !ignored(name)
}

/// Files that don't count as "loose".
fn ignored(name: &str) -> bool {
    crate::ycore::is_store_name(std::ffi::OsStr::new(name)) || name.eq_ignore_ascii_case("desktop.ini") || name.eq_ignore_ascii_case("thumbs.db")
}

#[cfg(windows)]
fn hidden(entry: &std::fs::DirEntry, _name: &str) -> bool {
    use std::os::windows::fs::MetadataExt;
    const HIDDEN: u32 = 0x2;
    const SYSTEM: u32 = 0x4;
    entry.metadata().map(|m| m.file_attributes() & (HIDDEN | SYSTEM) != 0).unwrap_or(false)
}

#[cfg(not(windows))]
fn hidden(_entry: &std::fs::DirEntry, name: &str) -> bool {
    name.starts_with('.')
}

/// True as soon as one countable file is found (stops there, so huge folders are cheap).
pub fn has_loose_files(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else { return false };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if ignored(&name) {
            continue;
        }
        // A link to a folder isn't a file; a link to a file is.
        let is_file = match entry.file_type() {
            Ok(t) if t.is_file() => true,
            Ok(t) if t.is_symlink() => std::fs::metadata(entry.path()).map(|m| m.is_file()).unwrap_or(false),
            _ => false,
        };
        if is_file && !hidden(&entry, &name) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_only_real_loose_files() {
        let base = std::env::temp_dir().join(format!("yile-loose-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join("tidy");
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::create_dir_all(dir.join(crate::ycore::NAME)).unwrap();
        std::fs::write(dir.join("desktop.ini"), b"x").unwrap();
        std::fs::write(dir.join("Thumbs.db"), b"x").unwrap();
        #[cfg(not(windows))]
        std::fs::write(dir.join(".hidden"), b"x").unwrap();
        assert!(!has_loose_files(&dir));
        std::fs::write(dir.join("photo.jpg"), b"x").unwrap();
        assert!(has_loose_files(&dir));
        let _ = std::fs::remove_dir_all(&base);
    }
}
