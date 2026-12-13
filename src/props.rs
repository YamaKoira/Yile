//! Data behind Yile's own Properties window: details of the selection, a background count of what is inside folders,
//! and applying the Read-only / Hidden attributes.

use crate::platform;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::SystemTime,
};

#[derive(Default, Clone)]
pub struct Counts {
    pub files: u64,
    pub dirs: u64,
    pub bytes: u64,
    pub done: bool,
}

pub struct PropsWin {
    pub paths: Vec<PathBuf>,
    pub counts: Arc<Mutex<Counts>>,
    cancel: Arc<AtomicBool>,
    pub name: String,
    pub kind: String,
    pub location: String,
    pub created: Option<SystemTime>,
    pub modified: Option<SystemTime>,
    pub accessed: Option<SystemTime>,
    pub readonly: bool,
    pub hidden: bool,
    ro0: bool,
    hidden0: bool,
    /// A drive root: Properties also shows capacity.
    pub drive: Option<PathBuf>,
    /// The item's own picture (what Explorer shows: thumbnail, program or shortcut icon), loaded once.
    pub picture: Option<Option<eframe::egui::TextureHandle>>,
}

fn walk(path: &Path, c: &Arc<Mutex<Counts>>, cancel: &AtomicBool) {
    if cancel.load(Ordering::Relaxed) {
        return;
    }
    let Ok(md) = fs::symlink_metadata(path) else { return };
    if md.is_dir() && !md.file_type().is_symlink() {
        c.lock().unwrap().dirs += 1;
        if let Ok(rd) = fs::read_dir(path) {
            for e in rd.flatten() {
                walk(&e.path(), c, cancel);
            }
        }
    } else {
        let mut g = c.lock().unwrap();
        g.files += 1;
        g.bytes += md.len();
    }
}

impl PropsWin {
    pub fn open(paths: Vec<PathBuf>) -> Self {
        let counts = Arc::new(Mutex::new(Counts::default()));
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let (paths, counts, cancel) = (paths.clone(), counts.clone(), cancel.clone());
            std::thread::spawn(move || {
                for p in &paths {
                    walk(p, &counts, &cancel);
                    // The selected folder itself isn't "contained" in itself.
                    if p.is_dir() {
                        let mut g = counts.lock().unwrap();
                        g.dirs = g.dirs.saturating_sub(1);
                    }
                }
                counts.lock().unwrap().done = true;
            });
        }
        let first = paths.first().cloned().unwrap_or_default();
        let md = fs::metadata(&first).ok();
        let single = paths.len() == 1;
        let is_root = single && first.parent().is_none();
        let (name, kind, location) = if single {
            let n = first.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| first.display().to_string());
            let ext = first.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
            let k = if is_root { "Local Disk".to_owned() } else { platform::type_name(&ext, first.is_dir()) };
            (n, k, first.parent().map(|p| p.display().to_string()).unwrap_or_default())
        } else {
            let parents: Vec<_> = paths.iter().filter_map(|p| p.parent()).collect();
            let same = parents.windows(2).all(|w| w[0] == w[1]);
            let types: Vec<String> = paths.iter().map(|p| platform::type_name(&p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default(), p.is_dir())).collect();
            let kind = if types.windows(2).all(|w| w[0] == w[1]) { types.first().cloned().unwrap_or_default() } else { "Multiple types".into() };
            (format!("{} items", paths.len()), kind, if same { parents.first().map(|p| p.display().to_string()).unwrap_or_default() } else { "Various locations".into() })
        };
        let (ro, hidden) = platform::file_attrs(&first);
        Self {
            counts,
            cancel,
            name,
            kind,
            location,
            created: md.as_ref().and_then(|m| m.created().ok()),
            modified: md.as_ref().and_then(|m| m.modified().ok()),
            accessed: md.as_ref().and_then(|m| m.accessed().ok()),
            readonly: ro,
            hidden,
            ro0: ro,
            hidden0: hidden,
            drive: is_root.then(|| first.clone()),
            paths,
            picture: None,
        }
    }

    pub fn changed(&self) -> bool {
        self.readonly != self.ro0 || self.hidden != self.hidden0
    }

    /// Applies the attribute checkboxes to everything selected.
    pub fn apply(&mut self) -> Result<(), String> {
        let ro = (self.readonly != self.ro0).then_some(self.readonly);
        let hidden = (self.hidden != self.hidden0).then_some(self.hidden);
        for p in &self.paths {
            platform::set_file_attrs(p, ro, hidden)?;
        }
        self.ro0 = self.readonly;
        self.hidden0 = self.hidden;
        Ok(())
    }
}

impl Drop for PropsWin {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_a_folder_tree_in_the_background() {
        let d = std::env::temp_dir().join(format!("yile-props-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("a/b")).unwrap();
        fs::write(d.join("a/x.txt"), b"12345").unwrap();
        fs::write(d.join("a/b/y.txt"), b"123").unwrap();
        let w = PropsWin::open(vec![d.join("a")]);
        for _ in 0..200 {
            if w.counts.lock().unwrap().done {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let c = w.counts.lock().unwrap().clone();
        assert_eq!((c.files, c.dirs, c.bytes), (2, 1, 8));
        assert_eq!(w.kind, platform::type_name("", true));
        fs::remove_dir_all(&d).unwrap();
    }
}
