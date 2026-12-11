use crate::model::FileEntry;
use std::{
    io::ErrorKind,
    path::PathBuf,
    sync::{
        mpsc::{Receiver, Sender},
        Arc,
    },
};

/// Wakes the UI thread (repaint) when a worker has something to report.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

pub enum ScanEvent {
    Chunk { pane: u64, gen: u64, entries: Vec<FileEntry> },
    Done { pane: u64, gen: u64, error: Option<(ErrorKind, String)> },
}

#[derive(Clone)]
pub struct Scanner {
    pub tx: Sender<ScanEvent>,
    pub wake: Wake,
}

impl Scanner {
    pub fn new(wake: Wake) -> (Self, Receiver<ScanEvent>) {
        let (tx, rx) = std::sync::mpsc::channel();
        (Self { tx, wake }, rx)
    }

    /// Enumerates one directory (never recursive) on a worker thread, streaming results in chunks.
    pub fn spawn(&self, dir: PathBuf, pane: u64, gen: u64) {
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        let _ = std::thread::Builder::new().name("yile-scan".into()).spawn(move || {
            // A trash (or every trash at once): its items come with where they were deleted from.
            if crate::trash::is_trash_dir(&dir) {
                let entries = if crate::trash::is_all(&dir) { crate::trash::all_entries() } else { crate::trash::entries_of(&dir) };
                let _ = tx.send(ScanEvent::Chunk { pane, gen, entries });
                let _ = tx.send(ScanEvent::Done { pane, gen, error: None });
                wake();
                return;
            }
            let rd = match std::fs::read_dir(&dir) {
                Ok(rd) => rd,
                Err(e) => {
                    let _ = tx.send(ScanEvent::Done { pane, gen, error: Some((e.kind(), e.to_string())) });
                    wake();
                    return;
                }
            };
            let mut chunk = Vec::with_capacity(512);
            let mut first = true;
            for item in rd {
                let Ok(item) = item else { continue };
                if let Some(entry) = FileEntry::from_dir_entry(&item) {
                    chunk.push(entry);
                }
                if chunk.len() >= if first { 300 } else { 5000 } {
                    first = false;
                    if tx.send(ScanEvent::Chunk { pane, gen, entries: std::mem::take(&mut chunk) }).is_err() {
                        return;
                    }
                    wake();
                }
            }
            if !chunk.is_empty() {
                let _ = tx.send(ScanEvent::Chunk { pane, gen, entries: chunk });
            }
            let _ = tx.send(ScanEvent::Done { pane, gen, error: None });
            wake();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_a_directory() {
        let dir = std::env::temp_dir().join(format!("yile-scan-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.txt"), b"hello").unwrap();
        let (sc, rx) = Scanner::new(Arc::new(|| {}));
        sc.spawn(dir.clone(), 7, 1);
        let mut names = Vec::new();
        loop {
            match rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap() {
                ScanEvent::Chunk { entries, pane, gen } => {
                    assert_eq!((pane, gen), (7, 1));
                    names.extend(entries.into_iter().map(|e| (e.name, e.is_dir, e.size)));
                }
                ScanEvent::Done { error, .. } => {
                    assert!(error.is_none());
                    break;
                }
            }
        }
        names.sort();
        assert_eq!(names, vec![("a.txt".into(), false, 5), ("sub".into(), true, 0)]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn reports_missing_directory() {
        let (sc, rx) = Scanner::new(Arc::new(|| {}));
        sc.spawn(PathBuf::from("/definitely/not/here/yile"), 1, 1);
        match rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap() {
            ScanEvent::Done { error: Some((kind, _)), .. } => assert_eq!(kind, ErrorKind::NotFound),
            _ => panic!("expected an error"),
        }
    }
}
