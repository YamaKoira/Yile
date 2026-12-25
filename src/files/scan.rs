use crate::model::{listing::Filter, FileEntry};
use std::{
    collections::VecDeque,
    io::ErrorKind,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{Receiver, Sender},
        Arc,
    },
    time::{Duration, Instant},
};

/// A search stops collecting after this many results (it says so in the status bar).
pub const SEARCH_CAP: usize = 100_000;

/// Shared between a running search and the pane that shows it.
#[derive(Default)]
pub struct SearchProgress {
    /// Folders read so far.
    pub folders: AtomicUsize,
    pub cancel: AtomicBool,
    /// Stopped at `SEARCH_CAP` results.
    pub capped: AtomicBool,
}

pub struct SearchJob {
    pub root: PathBuf,
    pub needle: String,
    pub show_hidden: bool,
    pub progress: Arc<SearchProgress>,
}

/// Folders a search never looks into: Yile/Yuva's own data (trash, thumbnails, icons).
fn skip_name(name: &str) -> bool {
    crate::ycore::is_store_name(std::ffi::OsStr::new(name))
}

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
            if let Some((archive, inner)) = crate::archfs::split(&dir) {
                let error = match crate::archfs::read_dir(&archive, &inner) {
                    Ok(Some(entries)) => {
                        let _ = tx.send(ScanEvent::Chunk { pane, gen, entries });
                        None
                    }
                    Ok(None) => Some((ErrorKind::NotFound, String::new())),
                    Err(e) => Some((ErrorKind::Other, format!("Can't open this archive: {e}."))),
                };
                let _ = tx.send(ScanEvent::Done { pane, gen, error });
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

    /// Walks `job.root` and everything below it on a worker thread (breadth first, so nearby results come first),
    /// streaming the entries whose name matches. Doesn't follow links or junctions. Skips `.ycore`, and hidden items
    /// unless they are shown.
    pub fn spawn_search(&self, job: SearchJob, pane: u64, gen: u64) {
        let tx = self.tx.clone();
        let wake = self.wake.clone();
        let _ = std::thread::Builder::new().name("yile-search".into()).spawn(move || {
            let filter = Filter::new(&job.needle);
            let prog = &job.progress;
            if let Some((archive, inner)) = crate::archfs::split(&job.root) {
                let error = match crate::archfs::search(&archive, &inner, &filter, job.show_hidden) {
                    Ok((mut entries, folders)) => {
                        prog.folders.store(folders, Ordering::Relaxed);
                        prog.capped.store(entries.len() > SEARCH_CAP, Ordering::Relaxed);
                        entries.truncate(SEARCH_CAP);
                        let _ = tx.send(ScanEvent::Chunk { pane, gen, entries });
                        None
                    }
                    Err(e) => Some((ErrorKind::Other, format!("Can't open this archive: {e}."))),
                };
                let _ = tx.send(ScanEvent::Done { pane, gen, error });
                wake();
                return;
            }
            let mut queue: VecDeque<(PathBuf, String)> = VecDeque::from([(job.root.clone(), String::new())]);
            let mut chunk: Vec<FileEntry> = Vec::new();
            let mut found = 0usize;
            let mut last_send = Instant::now();
            let mut first_error: Option<(ErrorKind, String)> = None;
            let mut first_dir = true;
            'walk: while let Some((dir, rel)) = queue.pop_front() {
                if prog.cancel.load(Ordering::Relaxed) {
                    break;
                }
                let rd = match std::fs::read_dir(&dir) {
                    Ok(rd) => rd,
                    Err(e) => {
                        // Only the searched folder itself failing is worth reporting; unreadable subfolders are skipped.
                        if first_dir {
                            first_error = Some((e.kind(), e.to_string()));
                        }
                        first_dir = false;
                        continue;
                    }
                };
                first_dir = false;
                prog.folders.fetch_add(1, Ordering::Relaxed);
                for item in rd {
                    let Ok(item) = item else { continue };
                    let name = item.file_name().to_string_lossy().into_owned();
                    if skip_name(&name) {
                        continue;
                    }
                    let Some(entry) = FileEntry::from_dir_entry(&item) else { continue };
                    if entry.hidden && !job.show_hidden {
                        continue;
                    }
                    if entry.is_dir && !entry.is_link {
                        let sub = if rel.is_empty() { name.clone() } else { format!("{rel}{}{name}", std::path::MAIN_SEPARATOR) };
                        queue.push_back((entry.path.clone(), sub));
                    }
                    if filter.matches(&entry.key) {
                        chunk.push(entry.into_result(&rel));
                        found += 1;
                        if found >= SEARCH_CAP {
                            prog.capped.store(true, Ordering::Relaxed);
                            break 'walk;
                        }
                    }
                }
                if last_send.elapsed() > Duration::from_millis(120) {
                    last_send = Instant::now();
                    if !chunk.is_empty() && tx.send(ScanEvent::Chunk { pane, gen, entries: std::mem::take(&mut chunk) }).is_err() {
                        return;
                    }
                    // Wakes even without new results, so the folder count keeps moving.
                    wake();
                }
            }
            if !chunk.is_empty() {
                let _ = tx.send(ScanEvent::Chunk { pane, gen, entries: chunk });
            }
            let _ = tx.send(ScanEvent::Done { pane, gen, error: first_error });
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
    fn searches_subfolders() {
        let dir = std::env::temp_dir().join(format!("yile-search-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("a/deep")).unwrap();
        std::fs::create_dir_all(dir.join(crate::ycore::NAME).join("trash")).unwrap();
        std::fs::create_dir_all(dir.join("cat-pics")).unwrap();
        std::fs::write(dir.join("cat.txt"), b"1").unwrap();
        std::fs::write(dir.join("a/deep/Cat.png"), b"22").unwrap();
        std::fs::write(dir.join("a/dog.png"), b"3").unwrap();
        std::fs::write(dir.join(crate::ycore::NAME).join("trash/cat.jpg"), b"4").unwrap();
        let (sc, rx) = Scanner::new(Arc::new(|| {}));
        let progress = Arc::new(SearchProgress::default());
        sc.spawn_search(SearchJob { root: dir.clone(), needle: "cat".into(), show_hidden: true, progress: progress.clone() }, 3, 9);
        let mut got = Vec::new();
        loop {
            match rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap() {
                ScanEvent::Chunk { entries, .. } => got.extend(entries.into_iter().map(|e| (e.id, e.folder.unwrap()))),
                ScanEvent::Done { error, .. } => {
                    assert!(error.is_none());
                    break;
                }
            }
        }
        got.sort();
        let sep = std::path::MAIN_SEPARATOR;
        assert_eq!(got, vec![(format!("a{sep}deep{sep}Cat.png"), format!("a{sep}deep")), ("cat-pics".into(), String::new()), ("cat.txt".into(), String::new())]);
        // root, a, a/deep, cat-pics (not .ycore)
        assert_eq!(progress.folders.load(Ordering::Relaxed), 4);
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
