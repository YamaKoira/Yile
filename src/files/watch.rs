use super::scan::Wake;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::mpsc::{channel, Receiver},
};

/// Watches the folders currently on screen (non-recursive) so listings refresh by themselves. Sends the folder (and
/// item) that changed; an empty path means "anything may have changed" (see [`DirWatcher::new`]).
pub struct DirWatcher {
    watcher: Option<RecommendedWatcher>,
    watched: HashSet<PathBuf>,
    pub rx: Receiver<PathBuf>,
}

impl DirWatcher {
    pub fn new(wake: Wake) -> Self {
        let (tx, rx) = channel();
        let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            // The system lost track (too many changes at once overflowed its buffer, or an error): changes may have
            // been missed, so every watched folder is looked at again.
            let event = match res {
                Ok(e) if !e.need_rescan() => e,
                _ => {
                    let _ = tx.send(PathBuf::new());
                    wake();
                    return;
                }
            };
            if matches!(event.kind, EventKind::Access(_)) {
                return;
            }
            for p in event.paths {
                if let Some(parent) = p.parent() {
                    let _ = tx.send(parent.to_path_buf());
                }
                let _ = tx.send(p);
            }
            wake();
        })
        .ok();
        Self { watcher, watched: HashSet::new(), rx }
    }

    pub fn sync(&mut self, wanted: &HashSet<PathBuf>) {
        let Some(w) = self.watcher.as_mut() else { return };
        let stale: Vec<PathBuf> = self.watched.difference(wanted).cloned().collect();
        for p in stale {
            let _ = w.unwatch(&p);
            self.watched.remove(&p);
        }
        for p in wanted {
            if !self.watched.contains(p) && w.watch(p, RecursiveMode::NonRecursive).is_ok() {
                self.watched.insert(p.clone());
            }
        }
    }
}
