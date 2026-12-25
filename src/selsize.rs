//! The bottom bar's size of selected folders: what is inside them, counted in the background. It starts once the
//! selection has rested for a moment (stepping through folders with the arrow keys never touches the disk) and stops
//! as soon as something else is selected. Counted folders are remembered for a short while.

use crate::{nav::drive_key, settings::CountFolders, workspace::pane::Pane};
use eframe::egui::Context;
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

/// How long the selection has to rest before counting starts.
const REST: Duration = Duration::from_millis(400);
/// How long a counted folder is remembered.
const KEEP: Duration = Duration::from_secs(60);
const KEEP_MAX: usize = 500;
/// How often the climbing number is redrawn.
const REDRAW: Duration = Duration::from_millis(150);

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Count {
    pub bytes: u64,
    pub files: u64,
    /// Folders that couldn't be read (the size is then a "at least").
    pub unread: u64,
}

#[derive(Default)]
struct Job {
    bytes: AtomicU64,
    files: AtomicU64,
    unread: AtomicU64,
    cancel: AtomicBool,
    done: AtomicBool,
    /// Not counted: one of the folders isn't on an SSD (as far as the system says).
    refused: AtomicBool,
}

type Known = Arc<Mutex<HashMap<PathBuf, (Count, Instant)>>>;

#[derive(Default)]
pub struct SelSize {
    /// Which selection this is about (None: no folders selected).
    key: Option<(u64, PathBuf, u64, CountFolders)>,
    since: Option<Instant>,
    job: Option<Arc<Job>>,
    /// Selected files that aren't inside one of the selected folders too (search results can have both).
    loose: Count,
    known: Known,
}

impl Drop for SelSize {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The folders to count (none of them inside another one), and the selected files outside of them.
fn split(items: impl Iterator<Item = (PathBuf, bool, u64)>) -> (Vec<PathBuf>, Count) {
    let (mut dirs, mut files) = (Vec::new(), Vec::new());
    for (path, is_dir, size) in items {
        if is_dir { dirs.push(path) } else { files.push((path, size)) }
    }
    // Parents sort right before what is inside them.
    dirs.sort();
    let mut roots: Vec<PathBuf> = Vec::with_capacity(dirs.len());
    for d in dirs {
        if !roots.last().is_some_and(|r| d.starts_with(r)) {
            roots.push(d);
        }
    }
    let mut loose = Count::default();
    for (path, size) in files {
        // The only root that can hold it is the last one sorting before it.
        let i = roots.partition_point(|r| *r <= path);
        if i == 0 || !path.starts_with(&roots[i - 1]) {
            loose.files += 1;
            loose.bytes += size;
        }
    }
    (roots, loose)
}

#[cfg(unix)]
fn device(p: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(p).ok().map(|m| m.dev())
}

/// Counts everything inside `root`, adding to `job` as it goes. Links are not followed, nor (on Linux) other drives
/// mounted inside. None when it was stopped.
fn count(root: &Path, job: &Job) -> Option<Count> {
    let mut sum = Count::default();
    if let Some((bytes, files)) = crate::archfs::count(root) {
        job.bytes.fetch_add(bytes, Relaxed);
        job.files.fetch_add(files, Relaxed);
        return Some(Count { bytes, files, unread: 0 });
    }
    #[cfg(unix)]
    let dev = device(root);
    let mut todo = vec![root.to_path_buf()];
    while let Some(dir) = todo.pop() {
        if job.cancel.load(Relaxed) {
            return None;
        }
        #[cfg(unix)]
        if dir != root && device(&dir) != dev {
            continue;
        }
        let Ok(rd) = fs::read_dir(&dir) else {
            sum.unread += 1;
            job.unread.fetch_add(1, Relaxed);
            continue;
        };
        let (mut bytes, mut files) = (0, 0);
        for (i, e) in rd.flatten().enumerate() {
            if i % 1024 == 1023 && job.cancel.load(Relaxed) {
                return None;
            }
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() {
                todo.push(e.path());
            } else {
                files += 1;
                // The entry's own metadata: on Windows it came along with the listing, so this costs nothing extra.
                bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
            }
        }
        sum.bytes += bytes;
        sum.files += files;
        job.bytes.fetch_add(bytes, Relaxed);
        job.files.fetch_add(files, Relaxed);
    }
    Some(sum)
}

fn run(roots: Vec<PathBuf>, ssd_only: bool, job: &Job, known: &Known) {
    if ssd_only {
        let mut asked: HashMap<String, bool> = HashMap::new();
        // (What's in an archive is known already: that costs no reading, whatever the drive.)
        for r in roots.iter().filter(|r| !crate::archfs::is_place(r)) {
            // Linux: a folder can be another drive's mount point, so each is asked about by itself.
            let key = if cfg!(windows) { drive_key(r) } else { r.to_string_lossy().into_owned() };
            if !*asked.entry(key).or_insert_with(|| crate::platform::is_ssd(r) == Some(true)) {
                job.refused.store(true, Relaxed);
                return;
            }
            if job.cancel.load(Relaxed) {
                return;
            }
        }
    }
    for r in roots {
        let have = known.lock().unwrap().get(&r).filter(|(_, at)| at.elapsed() < KEEP).map(|(c, _)| *c);
        if let Some(c) = have {
            job.bytes.fetch_add(c.bytes, Relaxed);
            job.files.fetch_add(c.files, Relaxed);
            job.unread.fetch_add(c.unread, Relaxed);
            continue;
        }
        let Some(c) = count(&r, job) else { return };
        // (forget() may have run meanwhile; it cancels this job too, so nothing old gets in after it.)
        let mut k = known.lock().unwrap();
        if job.cancel.load(Relaxed) {
            return;
        }
        if k.len() >= KEEP_MAX {
            k.clear();
        }
        k.insert(r, (c, Instant::now()));
    }
}

impl SelSize {
    fn stop(&mut self) {
        if let Some(j) = self.job.take() {
            j.cancel.store(true, Relaxed);
        }
    }

    /// Something was copied, moved or deleted: what was counted may not be true any more.
    pub fn forget(&mut self) {
        self.stop();
        self.known.lock().unwrap().clear();
        self.key = None;
    }

    /// Once per frame, for the active pane.
    pub fn update(&mut self, ctx: &Context, pane: &Pane, mode: CountFolders) {
        let key = (pane.sel_dirs > 0 && mode != CountFolders::Off).then(|| (pane.id, pane.dir.clone(), pane.sel_key, mode));
        if key != self.key {
            self.stop();
            self.since = key.is_some().then(Instant::now);
            self.key = key;
        }
        if let Some(since) = self.since {
            let rested = since.elapsed();
            if rested < REST {
                ctx.request_repaint_after(REST - rested);
            } else {
                self.since = None;
                let (roots, loose) = split(pane.listing.raw.iter().filter(|e| pane.selected.contains(&e.id)).map(|e| (e.path.clone(), e.is_dir, e.size)));
                self.loose = loose;
                let job = Arc::new(Job::default());
                self.job = Some(job.clone());
                let (known, ctx) = (self.known.clone(), ctx.clone());
                std::thread::spawn(move || {
                    run(roots, mode == CountFolders::Ssd, &job, &known);
                    job.done.store(true, Relaxed);
                    ctx.request_repaint();
                });
            }
        }
        if self.job.as_ref().is_some_and(|j| !j.done.load(Relaxed)) {
            ctx.request_repaint_after(REDRAW);
        }
    }

    /// Everything selected together, and whether that is all of it (still counting otherwise). None: not counted.
    pub fn total(&self) -> Option<(Count, bool)> {
        let j = self.job.as_ref()?;
        if j.refused.load(Relaxed) {
            return None;
        }
        let done = j.done.load(Relaxed);
        let c = Count { bytes: self.loose.bytes + j.bytes.load(Relaxed), files: self.loose.files + j.files.load(Relaxed), unread: j.unread.load(Relaxed) };
        // Nothing found yet (or still asking what kind of drive it is): no "0 B" flashing by.
        (done || c.files > self.loose.files).then_some((c, done))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_counted_twice() {
        let p = |s: &str| PathBuf::from(s);
        let items = vec![(p("/a/b"), true, 0), (p("/a"), true, 0), (p("/a/b/x"), false, 5), (p("/ab"), false, 7), (p("/c"), false, 9), (p("/d"), true, 0)];
        let (roots, loose) = split(items.into_iter());
        assert_eq!(roots, vec![p("/a"), p("/d")]);
        assert_eq!(loose, Count { bytes: 16, files: 2, unread: 0 });
    }

    #[test]
    fn counts_inside_and_remembers_until_stopped() {
        let root = std::env::temp_dir().join(format!("yile-selsize-{}", std::process::id()));
        fs::create_dir_all(root.join("in/deeper")).unwrap();
        fs::write(root.join("a"), [0; 10]).unwrap();
        fs::write(root.join("in/deeper/b"), [0; 32]).unwrap();
        let known = Known::default();
        let job = Job::default();
        run(vec![root.clone()], false, &job, &known);
        assert_eq!((job.bytes.load(Relaxed), job.files.load(Relaxed)), (42, 2));
        assert_eq!(known.lock().unwrap()[&root].0, Count { bytes: 42, files: 2, unread: 0 });
        // Remembered: a second time gives the same without looking.
        fs::remove_dir_all(&root).unwrap();
        let again = Job::default();
        run(vec![root.clone()], false, &again, &known);
        assert_eq!(again.bytes.load(Relaxed), 42);
        // Stopped: nothing half-counted is remembered.
        let stopped = Job { cancel: AtomicBool::new(true), ..Job::default() };
        let known = Known::default();
        run(vec![root], false, &stopped, &known);
        assert!(known.lock().unwrap().is_empty());
    }
}
