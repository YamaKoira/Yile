//! Yile's own copy engine (Settings > File operations > Copy with).
//!
//! A job runs in two steps:
//! 1. **Plan**: walk what's being copied or moved, add up bytes and files, and find names that already exist in the
//!    destination (conflicts). Nothing is written yet.
//! 2. **Run**: same-drive moves are renames (instant); everything else is copied file by file into
//!    `name.ycopy-part` and renamed into place only when complete, so a cancelled or failed copy never leaves a half
//!    file under the real name. Errors are collected per file and the job carries on with the rest.
//!
//! Conflicts are handed to a resolver (the jobs window asks you; tests answer directly). Nothing is ever overwritten
//! without a decision. With Replace, the old file stays where it is until the new one is completely there; only then
//! does it go to Yile's trash (or, with that turned off, is deleted), so a copy that fails or is cancelled costs nothing.

use super::naming::{fold, same_dir};
use super::ops::{crosses_devices, is_inside, OpKind, OpRequest};
use crate::progress::{phase, Progress};
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::{atomic::Ordering, Mutex},
};

/// Files at most this big are copied a few at a time when the destination is an SSD.
const SMALL_FILE: u64 = 4 << 20;
/// Parallel small-file copies on an SSD. HDDs always get one stream (seeking costs more than it gains).
const SSD_STREAMS: usize = 4;
pub const PART_SUFFIX: &str = ".ycopy-part";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolution {
    /// Copy under a free name: "name (2).ext".
    KeepBoth,
    /// The existing one goes to Yile's trash, the incoming one takes its place.
    Replace,
    /// Leave the existing one alone and don't copy this one.
    Skip,
}

/// A name that already exists in the destination (with what the jobs window shows side by side).
#[derive(Clone, Debug)]
pub struct Conflict {
    pub src: PathBuf,
    pub dst: PathBuf,
    pub src_dir: bool,
    pub dst_dir: bool,
    pub src_size: u64,
    pub dst_size: u64,
    pub src_time: Option<std::time::SystemTime>,
    pub dst_time: Option<std::time::SystemTime>,
}

impl Conflict {
    fn new(src: &Path, dst: &Path, s: &fs::Metadata, d: &fs::Metadata) -> Self {
        let is_dir = |m: &fs::Metadata| m.is_dir() && !m.file_type().is_symlink();
        Conflict {
            src: src.to_path_buf(),
            dst: dst.to_path_buf(),
            src_dir: is_dir(s),
            dst_dir: is_dir(d),
            src_size: s.len(),
            dst_size: d.len(),
            src_time: s.modified().ok(),
            dst_time: d.modified().ok(),
        }
    }

    /// Same size and the same modified time (within FAT's 2 s): worth comparing the bytes.
    fn maybe_identical(&self) -> bool {
        if self.src_dir || self.dst_dir || self.src_size != self.dst_size {
            return false;
        }
        match (self.src_time, self.dst_time) {
            (Some(a), Some(b)) => a.duration_since(b).or_else(|_| b.duration_since(a)).map(|d| d.as_secs() <= 2).unwrap_or(false),
            _ => false,
        }
    }

}

/// Compares two files byte for byte. The second one is read on its own thread at the same time, so two drives are
/// read side by side instead of one after the other. `on_bytes(n)` hears progress (n bytes of each file); false stops
/// (counts as different).
fn same_bytes(a: &Path, b: &Path, on_bytes: &mut dyn FnMut(u64) -> bool) -> io::Result<bool> {
    const CHUNK: usize = 4 << 20;
    let (mut fa, mut fb) = (fs::File::open(a)?, fs::File::open(b)?);
    let (tx, rx) = std::sync::mpsc::sync_channel::<io::Result<Vec<u8>>>(2);
    let stop = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        let stop = &stop;
        scope.spawn(move || loop {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            let mut buf = vec![0u8; CHUNK];
            let r = read_full(&mut fb, &mut buf).map(|n| {
                buf.truncate(n);
                buf
            });
            let end = matches!(&r, Ok(v) if v.is_empty()) || r.is_err();
            if tx.send(r).is_err() || end {
                return;
            }
        });
        let mut buf = vec![0u8; CHUNK];
        let result = loop {
            let n = match read_full(&mut fa, &mut buf) {
                Ok(n) => n,
                Err(e) => break Err(e),
            };
            let other = match rx.recv() {
                Ok(Ok(v)) => v,
                Ok(Err(e)) => break Err(e),
                Err(_) => break Ok(false),
            };
            if other[..] != buf[..n] {
                break Ok(false);
            }
            if n == 0 {
                break Ok(true);
            }
            if !on_bytes(n as u64) {
                break Ok(false);
            }
        };
        stop.store(true, Ordering::Relaxed);
        // Unblock the reader if it's waiting to send.
        while rx.try_recv().is_ok() {}
        drop(rx);
        result
    })
}

fn read_full(f: &mut fs::File, buf: &mut [u8]) -> io::Result<usize> {
    use std::io::Read;
    let mut got = 0;
    while got < buf.len() {
        match f.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(got)
}

/// Settings the engine follows.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Replace sends the old file to Yile's trash (otherwise it's deleted).
    pub replace_to_trash: bool,
    /// The sources are Yile's own, just unpacked: one that turns out to be there already is simply not needed.
    pub staged: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options { replace_to_trash: true, staged: false }
    }
}

/// Decides about conflicts: gets all of them at once, answers one `Resolution` each, or `None` to cancel the job.
pub type Resolver<'a> = dyn FnMut(&[Conflict]) -> Option<Vec<Resolution>> + 'a;

/// How a job ended.
#[derive(Debug, Default)]
pub struct Outcome {
    /// Items that couldn't be copied or moved, with the reason.
    pub errors: Vec<(PathBuf, String)>,
    pub cancelled: bool,
    /// Skipped because you chose Skip.
    pub skipped: usize,
    /// Skipped because the same file was already there.
    pub identical: usize,
    /// Move: originals of those identical files, sent to Yile's trash (the move was as good as done).
    pub originals_removed: usize,
    /// Where those originals are in the trash now (Ctrl+Z puts them back).
    pub trashed_originals: Vec<PathBuf>,
    /// Old files that Replace sent to the trash: (where it was, where it is in the trash now).
    pub replaced: Vec<(PathBuf, PathBuf)>,
    /// Top-level items that arrived under a new name in the destination: (where it came from, where it is now).
    /// Not folders merged into ones that were already there (those can't be taken back out cleanly).
    pub arrived: Vec<(PathBuf, PathBuf)>,
}

impl Outcome {
    /// "2 skipped · 1 was already there" (None when there's nothing to add).
    pub fn note(&self) -> Option<String> {
        let mut parts = Vec::new();
        if self.skipped > 0 {
            parts.push(format!("{} skipped", self.skipped));
        }
        let gone = if self.originals_removed > 0 { ", originals to the trash" } else { "" };
        match self.identical {
            0 => {}
            1 => parts.push(format!("1 was already there (identical{gone})")),
            n => parts.push(format!("{n} were already there (identical{gone})")),
        }
        if !self.replaced.is_empty() {
            parts.push(format!("{} replaced (old ones in the trash)", self.replaced.len()));
        }
        (!parts.is_empty()).then(|| parts.join("  ·  "))
    }

    /// One line for a toast, or None when everything went fine.
    pub fn error_text(&self, kind: OpKind) -> Option<String> {
        let (first_path, first_err) = self.errors.first()?;
        let verb = match kind {
            OpKind::Move => "moved",
            OpKind::Extract | OpKind::ExtractToFolder => "extracted",
            OpKind::CompressZip | OpKind::Compress7z => "compressed",
            _ => "copied",
        };
        let name = first_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| first_path.display().to_string());
        Some(match self.errors.len() {
            // (Archives: done, with a warning.)
            1 if first_err.starts_with("it's unpacked") || first_err.starts_with("the archive was made") => format!("{name}: {first_err}"),
            1 => format!("{name} couldn't be {verb}: {first_err}"),
            n => format!("{n} items couldn't be {verb} (first: {name}: {first_err})"),
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Step {
    /// Same-drive move of a whole file or folder.
    Rename { src: PathBuf, dst: PathBuf, replace: bool },
    /// Make a folder (fine if it's there already: merging).
    Dir { src: PathBuf, dst: PathBuf, replace: bool },
    File { src: PathBuf, dst: PathBuf, size: u64, replace: bool },
    /// A symbolic link (Linux: made again as a link; Windows: folder links aren't followed).
    Link { src: PathBuf, dst: PathBuf, replace: bool },
}

impl Step {
    fn dst(&self) -> &Path {
        match self {
            Step::Rename { dst, .. } | Step::Dir { dst, .. } | Step::File { dst, .. } | Step::Link { dst, .. } => dst,
        }
    }
    fn src(&self) -> &Path {
        match self {
            Step::Rename { src, .. } | Step::Dir { src, .. } | Step::File { src, .. } | Step::Link { src, .. } => src,
        }
    }
    fn set_dst(&mut self, new: PathBuf) {
        match self {
            Step::Rename { dst, .. } | Step::Dir { dst, .. } | Step::File { dst, .. } | Step::Link { dst, .. } => *dst = new,
        }
    }
    fn set_replace(&mut self) {
        match self {
            Step::Rename { replace, .. } | Step::Dir { replace, .. } | Step::File { replace, .. } | Step::Link { replace, .. } => *replace = true,
        }
    }
}

#[derive(Default, Debug)]
struct Plan {
    steps: Vec<Step>,
    /// (index into `steps`, conflict)
    conflicts: Vec<(usize, Conflict)>,
    bytes: u64,
    files: u64,
    /// Move: source folders to remove (deepest first) once they're empty.
    src_dirs: Vec<PathBuf>,
    /// Destinations already taken by this job (two sources with the same name from different folders), as [`fold`]ed
    /// paths.
    reserved: HashSet<PathBuf>,
    errors: Vec<(PathBuf, String)>,
}

fn exists(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok()
}

/// `name`, or `name (2)`, `name (3)`... free on disk and not taken by this job.
fn free_name(dir: &Path, name: &str, is_dir: bool, reserved: &HashSet<PathBuf>) -> PathBuf {
    let first = dir.join(name);
    if !exists(&first) && !reserved.contains(&fold(&first)) {
        return first;
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 && !is_dir => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    (2..).map(|n| dir.join(format!("{stem} ({n}){ext}"))).find(|c| !exists(c) && !reserved.contains(&fold(c))).unwrap()
}

/// Whether a rename from `src` into `dest_dir` stays on one drive (so a move is instant).
fn same_volume(src: &Path, dest_dir: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (fs::symlink_metadata(src), fs::metadata(dest_dir)) {
            (Ok(a), Ok(b)) => a.dev() == b.dev(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        crate::nav::drive_key(src) == crate::nav::drive_key(dest_dir)
    }
}

impl Plan {
    /// Copy (or cross-drive move) of `src` to `dst`, walking folders.
    fn walk(&mut self, src: &Path, dst: &Path, moving: bool, p: &Progress) {
        match fs::symlink_metadata(src) {
            Ok(md) => self.walk_with(src, md, dst, None, moving, p),
            Err(e) => self.errors.push((src.to_path_buf(), e.to_string())),
        }
    }

    /// `md` is `src`'s own metadata (from the folder listing: free on Windows). `dst_known`: None = look, Some(None)
    /// = surely not there (its folder is being made by this job), Some(Some(md)) = there (from the folder listing).
    /// Only folders that already exist get listed, once each, instead of one look per file: that's what kept
    /// "Looking at the files…" slow on big folders.
    fn walk_with(&mut self, src: &Path, md: fs::Metadata, dst: &Path, dst_known: Option<Option<fs::Metadata>>, moving: bool, p: &Progress) {
        if p.cancelled() {
            return;
        }
        let dst_md = match dst_known {
            Some(known) => known,
            None => fs::symlink_metadata(dst).ok(),
        };
        let ft = md.file_type();
        let is_dir = ft.is_dir() && !ft.is_symlink();
        let idx = self.steps.len();
        if super::ops::is_special(&ft) {
            return self.errors.push((src.to_path_buf(), "it isn't a normal file (a pipe, socket or device)".into()));
        }
        if ft.is_symlink() {
            if cfg!(windows) && fs::metadata(src).map(|m| m.is_dir()).unwrap_or(false) {
                return self.errors.push((src.to_path_buf(), "folder links (junctions) aren't copied".into()));
            }
            if cfg!(windows) {
                // Windows: a link to a file is copied as the file it points to.
                let size = fs::metadata(src).map(|m| m.len()).unwrap_or(0);
                self.steps.push(Step::File { src: src.into(), dst: dst.into(), size, replace: false });
                self.bytes += size;
            } else {
                self.steps.push(Step::Link { src: src.into(), dst: dst.into(), replace: false });
            }
            self.files += 1;
        } else if is_dir {
            self.steps.push(Step::Dir { src: src.into(), dst: dst.into(), replace: false });
        } else {
            self.steps.push(Step::File { src: src.into(), dst: dst.into(), size: md.len(), replace: false });
            self.bytes += md.len();
            self.files += 1;
        }
        // What's been found so far shows while looking ("Looking at the files… 12 345 files, 80 GiB").
        if self.steps.len() % 64 == 0 {
            p.items_total.store(self.files, Ordering::Relaxed);
            p.total.store(self.bytes, Ordering::Relaxed);
        }
        self.reserved.insert(fold(dst));
        // Folder into folder = merge (no question); anything else that's already there is a conflict.
        let merging = is_dir && dst_md.as_ref().is_some_and(|m| m.is_dir());
        if let Some(dm) = &dst_md {
            if !merging {
                self.conflicts.push((idx, Conflict::new(src, dst, &md, dm)));
            }
        }
        if !is_dir {
            return;
        }
        if moving {
            self.src_dirs.push(src.to_path_buf());
        }
        // What's in the destination folder: nothing if this job makes it, one listing if it's already there. Names are
        // looked up the way the disk does (Windows: "Photo.JPG" is there when "photo.jpg" is).
        let there: Option<HashMap<PathBuf, fs::Metadata>> = if merging {
            Some(fs::read_dir(dst).map(|rd| rd.flatten().filter_map(|e| Some((fold(Path::new(&e.file_name())), e.metadata().ok()?))).collect()).unwrap_or_default())
        } else {
            None
        };
        match fs::read_dir(src) {
            Ok(rd) => {
                let mut kids: Vec<(std::ffi::OsString, Option<fs::Metadata>)> = Vec::new();
                for e in rd {
                    match e {
                        Ok(e) => kids.push((e.file_name(), e.metadata().ok())),
                        // Something in there can't be read: say so, or the copy would quietly be incomplete.
                        Err(e) => self.errors.push((src.to_path_buf(), format!("not everything in it could be listed: {e}"))),
                    }
                }
                kids.sort_by(|a, b| a.0.cmp(&b.0));
                for (name, kmd) in kids {
                    let (from, to) = (src.join(&name), dst.join(&name));
                    let known = match &there {
                        Some(map) => Some(map.get(&fold(Path::new(&name))).cloned()),
                        None => Some(None),
                    };
                    match kmd {
                        Some(kmd) => self.walk_with(&from, kmd, &to, known, moving, p),
                        None => self.walk(&from, &to, moving, p),
                    }
                }
            }
            Err(e) => self.errors.push((src.to_path_buf(), e.to_string())),
        }
    }

    /// Same-drive move: renames, merging into folders that are already there.
    fn rename_walk(&mut self, src: &Path, dst: &Path) {
        let Ok(md) = fs::symlink_metadata(src) else {
            return self.errors.push((src.to_path_buf(), "it isn't there any more".into()));
        };
        let is_dir = md.is_dir() && !md.file_type().is_symlink();
        let idx = self.steps.len();
        match fs::symlink_metadata(dst) {
            Ok(dm) if is_dir && dm.is_dir() => {
                // Merge: everything inside moves over, then the emptied folder goes.
                self.src_dirs.push(src.to_path_buf());
                match fs::read_dir(src) {
                    Ok(rd) => {
                        let mut kids = Vec::new();
                        for e in rd {
                            match e {
                                Ok(e) => kids.push(e.file_name()),
                                Err(e) => self.errors.push((src.to_path_buf(), format!("not everything in it could be listed: {e}"))),
                            }
                        }
                        kids.sort();
                        for name in kids {
                            self.rename_walk(&src.join(&name), &dst.join(&name));
                        }
                    }
                    // Said, not passed over: it used to look like the move went fine with everything still there.
                    Err(e) => self.errors.push((src.to_path_buf(), e.to_string())),
                }
            }
            Ok(dm) => {
                self.steps.push(Step::Rename { src: src.into(), dst: dst.into(), replace: false });
                self.conflicts.push((idx, Conflict::new(src, dst, &md, &dm)));
            }
            Err(_) => self.steps.push(Step::Rename { src: src.into(), dst: dst.into(), replace: false }),
        }
        self.reserved.insert(fold(dst));
        self.files += 1;
    }

    /// Applies the decisions: Keep both renames the destination (and everything planned inside it), Skip drops the
    /// step (and what's inside), Replace marks it.
    fn apply(&mut self, decisions: &[Resolution]) -> usize {
        let mut skipped = 0;
        let mut kept_srcs: Vec<PathBuf> = Vec::new();
        let mut drop: Vec<bool> = vec![false; self.steps.len()];
        let conflicts = std::mem::take(&mut self.conflicts);
        for ((idx, c), r) in conflicts.iter().zip(decisions) {
            match r {
                Resolution::Replace => self.steps[*idx].set_replace(),
                Resolution::Skip => {
                    skipped += 1;
                    if c.src_dir {
                        kept_srcs.push(c.src.clone());
                    }
                    let root = c.dst.clone();
                    for (i, s) in self.steps.iter().enumerate().skip(*idx) {
                        if s.dst().starts_with(&root) {
                            drop[i] = true;
                        }
                    }
                }
                Resolution::KeepBoth => {
                    let dir = c.dst.parent().unwrap_or(Path::new(""));
                    let name = c.dst.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let new = free_name(dir, &name, c.src_dir, &self.reserved);
                    self.reserved.insert(fold(&new));
                    for s in self.steps.iter_mut().skip(*idx) {
                        if let Ok(rest) = s.dst().strip_prefix(&c.dst) {
                            let moved = if rest.as_os_str().is_empty() { new.clone() } else { new.join(rest) };
                            s.set_dst(moved);
                        }
                    }
                }
            }
        }
        // Move: a skipped folder stays whole, its empty subfolders included.
        self.src_dirs.retain(|d| !kept_srcs.iter().any(|k| d.starts_with(k)));
        for (s, _) in self.steps.iter().zip(&drop).filter(|(_, d)| **d) {
            if let Step::File { size, .. } = s {
                self.bytes -= size;
            }
            if !matches!(s, Step::Dir { .. }) {
                self.files -= 1;
            }
        }
        let mut i = 0;
        self.steps.retain(|_| {
            i += 1;
            !drop[i - 1]
        });
        skipped
    }
}

/// Builds the plan for a copy or move. Same-folder copies get a free name right away ("name (2)").
fn plan(req: &OpRequest, p: &Progress) -> Plan {
    let mut plan = Plan::default();
    let Some(dest) = req.dest.as_deref() else {
        plan.errors.push((PathBuf::new(), "missing destination".into()));
        return plan;
    };
    let moving = req.kind == OpKind::Move;
    let mut last_parent: Option<(&Path, bool)> = None;
    for src in &req.sources {
        if crate::platform::is_network_path(src) || crate::platform::is_network_path(dest) {
            plan.errors.push((src.clone(), "network locations aren't supported".into()));
            continue;
        }
        let Some(name) = src.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            plan.errors.push((src.clone(), "it has no name".into()));
            continue;
        };
        let is_dir = fs::symlink_metadata(src).map(|m| m.is_dir()).unwrap_or(false);
        if is_dir && is_inside(dest, src) {
            let verb = if moving { "moved" } else { "copied" };
            plan.errors.push((src.clone(), format!("a folder can't be {verb} into itself")));
            continue;
        }
        // Compared as the folders they are, not as they're spelled ("h:\\pics" and "H:\\Pics"): moving a file onto itself
        // would otherwise look like an identical file being there already, and send the only copy to the trash.
        let in_place = match src.parent() {
            Some(p) if last_parent.as_ref().is_some_and(|(q, _)| *q == p) => last_parent.as_ref().is_some_and(|(_, same)| *same),
            Some(p) => {
                let same = same_dir(p, dest);
                last_parent = Some((p, same));
                same
            }
            None => false,
        };
        if in_place && moving {
            continue;
        }
        let dst = if in_place || plan.reserved.contains(&fold(&dest.join(&name))) { free_name(dest, &name, is_dir, &plan.reserved) } else { dest.join(&name) };
        if moving && same_volume(src, dest) {
            plan.rename_walk(src, &dst);
        } else {
            plan.walk(src, &dst, moving, p);
        }
    }
    plan.src_dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
    plan
}

/// Runs a Copy or Move with the engine. `resolve` is asked about names that already exist (all at once).
pub fn run(req: &OpRequest, p: &Progress, opts: Options, resolve: &mut Resolver) -> Outcome {
    // One job at a time per drive. The turn comes before the plan, so the plan sees what the job before this one
    // left there (otherwise its files would turn up as "already there" halfway through). Same-drive moves are only
    // renames: they write no data and don't wait.
    let needs_turn = req.dest.as_deref().is_some_and(|d| req.kind == OpKind::Copy || req.sources.iter().any(|s| !same_volume(s, d)));
    let _turn = match req.dest.as_deref() {
        Some(d) if needs_turn => match DriveTurn::wait(&crate::nav::drive_key(d), p) {
            Some(t) => Some(t),
            None => {
                p.set_phase(phase::DONE);
                return Outcome { cancelled: true, ..Default::default() };
            }
        },
        _ => None,
    };
    p.set_phase(phase::PLANNING);
    let mut plan = plan(req, p);
    let mut out = Outcome { errors: std::mem::take(&mut plan.errors), ..Default::default() };
    if p.cancelled() {
        out.cancelled = true;
        p.set_phase(phase::DONE);
        return out;
    }
    let mut identical_srcs: Vec<PathBuf> = Vec::new();
    if !plan.conflicts.is_empty() {
        // Identical files are skipped without asking; only real differences are put to you. Candidates (same size
        // and time) are compared byte for byte first, with their own progress ("Checking files that are there…").
        let maybe: Vec<bool> = plan.conflicts.iter().map(|(_, c)| c.maybe_identical()).collect();
        let check_bytes: u64 = plan.conflicts.iter().zip(&maybe).filter(|(_, m)| **m).map(|((_, c), _)| c.src_size).sum();
        if check_bytes > 0 {
            p.set_phase(phase::COMPARING);
            p.done.store(0, Ordering::Relaxed);
            p.total.store(check_bytes, Ordering::Relaxed);
        }
        let auto: Vec<bool> = plan
            .conflicts
            .iter()
            .zip(&maybe)
            .map(|((_, c), m)| *m && !p.cancelled() && same_bytes(&c.src, &c.dst, &mut |n| {
                p.add_done(n);
                !p.cancelled()
            })
            .unwrap_or(false))
            .collect();
        p.done.store(0, Ordering::Relaxed);
        if p.cancelled() {
            out.cancelled = true;
            p.set_phase(phase::DONE);
            return out;
        }
        out.identical = auto.iter().filter(|a| **a).count();
        // Moving onto an identical file: the move is as good as done, so the original goes (bytes compared above).
        identical_srcs = plan.conflicts.iter().zip(&auto).filter(|(_, a)| **a).map(|((_, c), _)| c.src.clone()).collect();
        let ask: Vec<Conflict> = plan.conflicts.iter().zip(&auto).filter(|(_, a)| !**a).map(|((_, c), _)| c.clone()).collect();
        let answers = if ask.is_empty() {
            Some(Vec::new())
        } else {
            p.set_phase(phase::CONFLICTS);
            resolve(&ask)
        };
        match answers {
            Some(d) if d.len() == ask.len() && !p.cancelled() => {
                let mut d = d.into_iter();
                let mut all: Vec<Resolution> = auto.iter().map(|a| if *a { Resolution::Skip } else { d.next().unwrap_or(Resolution::KeepBoth) }).collect();
                // Replacing a folder that something of this very job still has to come out of ("yile\\yile" moved up onto
                // "yile"): the source would go with the folder. Refused, everything stays.
                let mut refused = 0;
                for ((_, c), r) in plan.conflicts.iter().zip(all.iter_mut()).filter(|((_, c), r)| c.dst_dir && **r == Resolution::Replace) {
                    if req.sources.iter().any(|s| is_inside(s, &c.dst)) {
                        *r = Resolution::Skip;
                        refused += 1;
                        out.errors.push((c.src.clone(), "it's inside the folder it would replace (use Keep both, or rename one first)".into()));
                    }
                }
                out.skipped = plan.apply(&all).saturating_sub(out.identical + refused);
            }
            _ => {
                out.cancelled = true;
                p.set_phase(phase::DONE);
                return out;
            }
        }
    }
    // Not enough room is better said before the drive is filled to the brim than after. (Copies within one Linux drive
    // may take no room at all: btrfs and XFS share the data.)
    if let Some(d) = req.dest.as_deref().filter(|_| plan.bytes > 0) {
        let shares = cfg!(unix) && req.sources.iter().all(|s| same_volume(s, d));
        if let Some(free) = crate::platform::free_space(d).filter(|f| !shares && *f < plan.bytes) {
            let size = crate::ui::util::format_size;
            out.errors.push((d.to_path_buf(), format!("not enough free space: {} needed, {} free. Nothing was {}.", size(plan.bytes), size(free), if req.kind == OpKind::Move { "moved" } else { "copied" })));
            p.set_phase(phase::DONE);
            return out;
        }
    }
    p.total.store(plan.bytes, Ordering::Relaxed);
    p.items_total.store(plan.files, Ordering::Relaxed);
    p.set_phase(phase::RUNNING);
    let moving = req.kind == OpKind::Move;
    let parallel = plan.steps.iter().any(|s| matches!(s, Step::File { .. })) && req.dest.as_deref().and_then(crate::platform::is_ssd).unwrap_or(false);
    let errors = Mutex::new(std::mem::take(&mut out.errors));
    let replaced = Mutex::new(Vec::new());
    let landed = Mutex::new(HashMap::new());
    let made_dirs = Mutex::new(Vec::new());
    let tops: HashSet<&Path> = req.sources.iter().map(PathBuf::as_path).collect();
    let ctx = Ctx { p, moving, errors: &errors, replaced: &replaced, tops: &tops, landed: &landed, made_dirs: &made_dirs, replace_to_trash: opts.replace_to_trash };
    let steps = &plan.steps;
    let mut i = 0;
    // Folders whose own step failed: nothing inside them is tried (it would fail the same way, once per file).
    let mut failed_dirs: Vec<PathBuf> = Vec::new();
    let mut failed_srcs: Vec<PathBuf> = Vec::new();
    while i < steps.len() {
        if !p.wait_if_paused() {
            break;
        }
        if failed_dirs.iter().any(|d| steps[i].dst().starts_with(d)) {
            i += 1;
            continue;
        }
        // A run of small files: a few at a time on an SSD.
        if parallel && is_small_file(&steps[i]) {
            let end = (i..steps.len()).find(|&j| !is_small_file(&steps[j])).unwrap_or(steps.len());
            if end - i > 1 {
                run_parallel(&steps[i..end], &ctx);
                i = end;
                continue;
            }
        }
        if let Err(e) = ctx.step(&steps[i]) {
            if e.kind() == io::ErrorKind::Interrupted && p.cancelled() {
                break;
            }
            if matches!(steps[i], Step::Dir { .. }) {
                failed_dirs.push(steps[i].dst().to_path_buf());
                failed_srcs.push(steps[i].src().to_path_buf());
            }
            ctx.fail(steps[i].src(), &e);
        }
        i += 1;
    }
    if moving && !opts.staged && !p.cancelled() {
        // Into Yile's trash rather than gone: Ctrl+Z brings them back.
        for src in &identical_srcs {
            match crate::trash::move_to_trash(std::slice::from_ref(src)) {
                Ok(stored) => {
                    out.originals_removed += 1;
                    out.trashed_originals.extend(stored);
                }
                Err(e) => ctx.fail(src, &io::Error::other(format!("it's identical to the one there, but couldn't go to the trash ({e})"))),
            }
        }
        // Source folders that are empty now (everything inside moved): gone. Ones still holding something stay.
        // (Nor does an empty one whose copy couldn't be made.)
        for d in plan.src_dirs.iter().filter(|d| !failed_srcs.iter().any(|f| d.starts_with(f))) {
            let _ = fs::remove_dir(d);
        }
    }
    // Folders this made get the dates and attributes of the ones they came from, now that nothing goes into them any
    // more (every file put into a folder changes its date). Inner ones first.
    for (dst, md) in made_dirs.lock().unwrap().iter().rev() {
        crate::platform::set_folder_like(dst, md);
    }
    // What arrived where (for Ctrl+Z): each source whose own step really went through. Folders merged into ones that
    // were there don't count, and neither does something else that has the name now.
    {
        let landed = landed.lock().unwrap();
        for src in &req.sources {
            if let Some(dst) = landed.get(src) {
                if exists(dst) && (!moving || !exists(src)) {
                    out.arrived.push((src.clone(), dst.clone()));
                }
            }
        }
    }
    out.cancelled = p.cancelled();
    out.errors = errors.into_inner().unwrap_or_default();
    out.replaced = replaced.into_inner().unwrap_or_default();
    p.set_phase(phase::DONE);
    out
}

/// Jobs waiting for, or holding, a drive: (drive, ticket), first come first served. Two copies to one hard drive
/// run one after the other (both at once would make the heads jump back and forth); different drives run side by side.
static DRIVE_QUEUE: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::new());
static NEXT_TICKET: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub struct DriveTurn(u64);

impl DriveTurn {
    /// Waits until this job is first in line for `drive` (phase QUEUED meanwhile). None if cancelled while waiting.
    pub fn wait(drive: &str, p: &Progress) -> Option<DriveTurn> {
        let ticket = NEXT_TICKET.fetch_add(1, Ordering::Relaxed);
        DRIVE_QUEUE.lock().unwrap().push((drive.to_owned(), ticket));
        let turn = DriveTurn(ticket);
        loop {
            let first = DRIVE_QUEUE.lock().unwrap().iter().find(|(d, _)| d == drive).map(|(_, t)| *t);
            if first == Some(ticket) {
                return Some(turn);
            }
            if p.cancelled() {
                return None; // (dropping `turn` takes the ticket out of the line)
            }
            p.set_phase(phase::QUEUED);
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
    }
}

impl Drop for DriveTurn {
    fn drop(&mut self) {
        if let Ok(mut q) = DRIVE_QUEUE.lock() {
            q.retain(|(_, t)| *t != self.0);
        }
    }
}

fn is_small_file(s: &Step) -> bool {
    matches!(s, Step::File { size, replace: false, .. } if *size <= SMALL_FILE)
}

fn run_parallel(steps: &[Step], ctx: &Ctx) {
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..SSD_STREAMS.min(steps.len()) {
            scope.spawn(|| loop {
                if !ctx.p.wait_if_paused() {
                    return;
                }
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(s) = steps.get(i) else { return };
                if let Err(e) = ctx.step(s) {
                    if !(e.kind() == io::ErrorKind::Interrupted && ctx.p.cancelled()) {
                        ctx.fail(s.src(), &e);
                    }
                }
            });
        }
    });
}

struct Ctx<'a> {
    p: &'a Progress,
    moving: bool,
    errors: &'a Mutex<Vec<(PathBuf, String)>>,
    replaced: &'a Mutex<Vec<(PathBuf, PathBuf)>>,
    /// What was asked to be copied or moved (not what's inside it).
    tops: &'a HashSet<&'a Path>,
    /// Those of them that went through: where it came from, where it is now (so Ctrl+Z never touches anything else).
    landed: &'a Mutex<HashMap<PathBuf, PathBuf>>,
    /// Folders this job made, with what the original's metadata said before anything was taken out of it.
    made_dirs: &'a Mutex<Vec<(PathBuf, fs::Metadata)>>,
    replace_to_trash: bool,
}

/// Held for the moment between "is this name free?" and taking it, so two of this Yile's copies never both find it
/// free (a rename silently replaces what's there).
static LANDING: Mutex<()> = Mutex::new(());

/// Part files being written right now by this Yile ([`fold`]ed and lowercased): two copies never share one, not even
/// "A.txt" and "a.txt" on a drive that takes those for the same name.
static PARTS: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Part(PathBuf);

impl Part {
    fn claim(dst: &Path) -> Part {
        let mut parts = PARTS.lock().unwrap_or_else(|e| e.into_inner());
        let mut n = 1;
        let mut path = part_path(dst);
        while parts.contains(&path.to_string_lossy().to_lowercase()) {
            n += 1;
            path = part_path(&dst.with_file_name(format!("{}.{n}", dst.file_name().unwrap_or_default().to_string_lossy())));
        }
        parts.push(path.to_string_lossy().to_lowercase());
        Part(path)
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        let key = self.0.to_string_lossy().to_lowercase();
        PARTS.lock().unwrap_or_else(|e| e.into_inner()).retain(|p| *p != key);
    }
}

fn cancelled_err() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "cancelled")
}

impl Ctx<'_> {
    /// Puts something in place at `dst` with `put`, or beside it if the name was taken meanwhile ([`settle`]).
    /// Returns where it went.
    fn land(&self, dst: &Path, is_dir: bool, put: impl FnOnce(&Path) -> io::Result<()>) -> Result<PathBuf, (PathBuf, io::Error)> {
        let _one_at_a_time = LANDING.lock().unwrap_or_else(|e| e.into_inner());
        let got = settle(dst, is_dir);
        match put(&got) {
            Ok(()) => Ok(got),
            Err(e) => Err((got, e)),
        }
    }

    fn arrived(&self, src: &Path, dst: PathBuf) {
        if !self.tops.contains(src) {
            return;
        }
        if let Ok(mut m) = self.landed.lock() {
            m.insert(src.to_path_buf(), dst);
        }
    }

    fn fail(&self, path: &Path, e: &io::Error) {
        if let Ok(mut v) = self.errors.lock() {
            v.push((path.to_path_buf(), friendly(e)));
        }
    }

    /// Replace: the old item makes way (to Yile's trash, or with that turned off in Settings, aside), `put` places the
    /// new one, and only then is the old one gone for good. If the new one can't be placed, the old one comes back.
    fn swap_in(&self, dst: &Path, put: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
        if !exists(dst) {
            return put(dst);
        }
        if self.replace_to_trash {
            let stored = match crate::trash::move_to_trash(&[dst.to_path_buf()]) {
                Ok(v) => v,
                Err(e) => return Err(io::Error::other(format!("the old one couldn't be moved to the trash ({e})"))),
            };
            return match put(dst) {
                Ok(()) => {
                    if let (Ok(mut r), Some(stored)) = (self.replaced.lock(), stored.into_iter().next()) {
                        r.push((dst.to_path_buf(), stored));
                    }
                    Ok(())
                }
                Err(e) => {
                    crate::trash::restore(&stored);
                    Err(e)
                }
            };
        }
        let aside = (0..)
            .map(|n| dst.with_file_name(format!(".yile-replaced-{}-{n}", std::process::id())))
            .find(|p| !exists(p))
            .unwrap_or_default();
        fs::rename(dst, &aside)?;
        if let Err(e) = put(dst) {
            let _ = fs::rename(&aside, dst);
            return Err(e);
        }
        super::ops::remove_any(&aside).map_err(|e| {
            io::Error::other(format!("the new one is in place, but the old one couldn't be deleted ({e}); it's called {} now", aside.file_name().unwrap_or_default().to_string_lossy()))
        })
    }

    fn step(&self, s: &Step) -> io::Result<()> {
        if self.p.cancelled() {
            return Err(cancelled_err());
        }
        if let Some(name) = s.src().file_name() {
            self.p.set_current(&name.to_string_lossy());
        }
        match s {
            Step::Rename { src, dst, replace } => {
                // Not one drive after all (a mounted folder...): copy it over and delete the original instead. Anything
                // else (in use, no permission...) is an error for this item. Copying instead would leave a second copy
                // behind when the original then can't be deleted either.
                let over = |dst: &Path, r: io::Result<()>| match r {
                    Err(e) if crosses_devices(&e) => self.rename_fallback(src, dst),
                    r => r,
                };
                let got = if *replace {
                    self.swap_in(dst, |d| over(d, fs::rename(src, d)))?;
                    dst.clone()
                } else {
                    match self.land(dst, src.is_dir(), |d| fs::rename(src, d)) {
                        Ok(got) => got,
                        Err((got, e)) => {
                            over(&got, Err(e))?;
                            got
                        }
                    }
                };
                if got.is_dir() {
                    crate::foldericons::follow_move(src, &got);
                }
                self.p.items_done.fetch_add(1, Ordering::Relaxed);
                self.arrived(src, got);
                Ok(())
            }
            Step::Dir { src, dst, replace } => {
                // Before anything is taken out of it (that changes its date).
                let md = fs::symlink_metadata(src);
                let made = if *replace { self.swap_in(dst, |d| fs::create_dir(d)) } else { fs::create_dir(dst) };
                match made {
                    Ok(()) => {
                        if let (Ok(md), Ok(mut v)) = (md, self.made_dirs.lock()) {
                            v.push((dst.clone(), md));
                        }
                        self.arrived(src, dst.clone());
                        Ok(())
                    }
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists && dst.is_dir() => Ok(()),
                    Err(e) => Err(e),
                }
            }
            Step::File { src, dst, size, replace } => {
                let got = self.copy_file(src, dst, *size, *replace)?;
                self.arrived(src, got);
                self.p.items_done.fetch_add(1, Ordering::Relaxed);
                if self.moving {
                    remove_file_forced(src)?;
                }
                Ok(())
            }
            Step::Link { src, dst, replace } => {
                let got = if *replace {
                    self.swap_in(dst, |d| make_link(src, d))?;
                    dst.clone()
                } else {
                    self.land(dst, false, |d| make_link(src, d)).map_err(|(_, e)| e)?
                };
                self.arrived(src, got);
                self.p.items_done.fetch_add(1, Ordering::Relaxed);
                if self.moving {
                    fs::remove_file(src)?;
                }
                Ok(())
            }
        }
    }

    /// A rename that failed: the item is copied (walked like a cross-drive move) and the original removed.
    fn rename_fallback(&self, src: &Path, dst: &Path) -> io::Result<()> {
        let mut sub = Plan::default();
        sub.walk(src, dst, true, self.p);
        if let Some((path, e)) = sub.errors.first() {
            return Err(io::Error::other(format!("{}: {e}", path.display())));
        }
        if !sub.conflicts.is_empty() {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, "something with that name appeared meanwhile"));
        }
        self.p.total.fetch_add(sub.bytes, Ordering::Relaxed);
        self.p.items_total.fetch_add(sub.files.saturating_sub(1), Ordering::Relaxed);
        let mover = Ctx { moving: true, ..*self };
        for s in &sub.steps {
            mover.step(s)?;
        }
        sub.src_dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
        for d in &sub.src_dirs {
            let _ = fs::remove_dir(d);
        }
        Ok(())
    }

    /// Copies into `dst.ycopy-part`, then renames it into place (with `replace`: in the place of what's there). A failed
    /// or cancelled copy leaves nothing behind, and what was to be replaced where it was. Returns where it went.
    fn copy_file(&self, src: &Path, dst: &Path, size: u64, replace: bool) -> io::Result<PathBuf> {
        let claimed = Part::claim(dst);
        let part = claimed.0.clone();
        let _ = fs::remove_file(&part);
        let mut counted = 0u64;
        let slow: u64 = if cfg!(debug_assertions) { std::env::var("YILE_SLOW_COPY").ok().and_then(|v| v.parse().ok()).unwrap_or(0) } else { 0 };
        let result = copy_contents(src, &part, size, &mut |bytes| {
            if slow > 0 {
                // Development builds only (YILE_SLOW_COPY=ms per chunk): copies slow enough to look at the jobs window.
                std::thread::sleep(std::time::Duration::from_millis(slow));
            }
            counted += bytes;
            self.p.add_done(bytes);
            self.p.wait_if_paused()
        });
        let result = result.and_then(|()| {
            // Whatever the copy said, the part file has to be complete before it takes the real name.
            let got = fs::metadata(&part)?.len();
            let want = fs::metadata(src).map(|m| m.len()).unwrap_or(got);
            if got != want {
                return Err(io::Error::other(format!("the copy came out {got} bytes instead of {want}")));
            }
            // A move deletes the original right after this: make sure the copy is really on the disk first, not
            // just in the system's write cache (a power cut or a pulled USB stick would otherwise lose both).
            // (A read-only copy can't be opened for writing to flush it: that one goes on as before.)
            if self.moving {
                if let Ok(f) = fs::OpenOptions::new().write(true).open(&part) {
                    f.sync_all()?;
                }
            }
            let landed = if replace {
                self.swap_in(dst, |d| fs::rename(&part, d))?;
                dst.to_path_buf()
            } else {
                self.land(dst, false, |d| fs::rename(&part, d)).map_err(|(_, e)| e)?
            };
            if self.moving {
                sync_dir(landed.parent());
            }
            Ok(landed)
        });
        if result.is_err() {
            let _ = fs::remove_file(&part);
            // The bar keeps moving as if this file were done (it's listed as an error instead).
            if !self.p.cancelled() {
                self.p.add_done(size.saturating_sub(counted));
            }
        } else if counted < size {
            self.p.add_done(size - counted);
        }
        result
    }
}

/// Something took the name since the plan was made (another program, another Yile window): this one is kept
/// beside it under a free name rather than overwriting it or giving up.
fn settle(dst: &Path, is_dir: bool) -> PathBuf {
    if !exists(dst) {
        return dst.to_path_buf();
    }
    let name = dst.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    free_name(dst.parent().unwrap_or(Path::new("")), &name, is_dir, &HashSet::new())
}

/// Linux: the rename itself (the name in the folder) is only safe on disk once the folder is synced too. Windows
/// keeps that in NTFS's journal, nothing to do there.
fn sync_dir(dir: Option<&Path>) {
    #[cfg(unix)]
    if let Some(d) = dir {
        if let Ok(f) = fs::File::open(d) {
            let _ = f.sync_all();
        }
    }
    #[cfg(not(unix))]
    let _ = dir;
}

pub fn part_path(dst: &Path) -> PathBuf {
    let mut name = dst.file_name().unwrap_or_default().to_os_string();
    name.push(PART_SUFFIX);
    // A name close to the longest one allowed (long video titles) has no room for the ending: a short stand-in then.
    if super::naming::too_long(&name.to_string_lossy()) {
        use std::hash::{Hash, Hasher};
        let mut h = std::hash::DefaultHasher::new();
        name.hash(&mut h);
        return dst.with_file_name(format!("{:016x}{PART_SUFFIX}", h.finish()));
    }
    dst.with_file_name(name)
}

fn remove_file_forced(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        // Windows refuses to delete read-only files. (Linux doesn't care: there it's the folder that says no.)
        Err(e) if cfg!(windows) && e.kind() == io::ErrorKind::PermissionDenied => {
            let mut perm = fs::metadata(path)?.permissions();
            if !perm.readonly() {
                return Err(e);
            }
            #[allow(clippy::permissions_set_readonly_false)]
            perm.set_readonly(false);
            fs::set_permissions(path, perm)?;
            fs::remove_file(path)
        }
        Err(e) => Err(e),
    }
}

#[cfg(unix)]
fn make_link(src: &Path, dst: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(fs::read_link(src)?, dst)
}

#[cfg(not(unix))]
fn make_link(_src: &Path, _dst: &Path) -> io::Result<()> {
    Err(io::Error::other("links aren't copied here"))
}

fn friendly(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::PermissionDenied => "access denied (in use, or no permission)".into(),
        io::ErrorKind::NotFound => "it isn't there any more".into(),
        _ if e.raw_os_error() == Some(if cfg!(windows) { 112 } else { 28 }) => "the drive is full".into(),
        _ if e.raw_os_error() == Some(if cfg!(windows) { 32 } else { 26 }) => "it's in use by another program".into(),
        _ => e.to_string(),
    }
}

/// Copies the bytes of one file. `on_bytes(n)` is told about every chunk; it returns false to cancel.
#[cfg(windows)]
fn copy_contents(src: &Path, dst: &Path, size: u64, on_bytes: &mut dyn FnMut(u64) -> bool) -> io::Result<()> {
    crate::platform::copy_file_progress(src, dst, size, on_bytes)
}

#[cfg(target_os = "linux")]
extern "C" {
    fn copy_file_range(fd_in: i32, off_in: *mut i64, fd_out: i32, off_out: *mut i64, len: usize, flags: u32) -> isize;
}

#[cfg(not(windows))]
fn copy_contents(src: &Path, dst: &Path, _size: u64, on_bytes: &mut dyn FnMut(u64) -> bool) -> io::Result<()> {
    use std::io::{Read, Write};
    let mut from = fs::File::open(src)?;
    let md = from.metadata()?;
    let mut to = {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        // Never more open than the original, not even while it's being copied.
        fs::OpenOptions::new().write(true).create_new(true).mode(md.mode() & 0o777).open(dst)?
    };
    let mut kernel = cfg!(target_os = "linux");
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        // copy_file_range: the kernel copies (and clones on btrfs/XFS) without the bytes passing through Yile.
        let mut any = false;
        loop {
            let n = unsafe { copy_file_range(from.as_raw_fd(), std::ptr::null_mut(), to.as_raw_fd(), std::ptr::null_mut(), 8 << 20, 0) };
            if n < 0 {
                let e = io::Error::last_os_error();
                if e.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                // Not supported between these filesystems: plain reads and writes below, from where it got to.
                kernel = false;
                break;
            }
            if n == 0 {
                // Nothing at all: an empty file, or one the kernel can't copy this way without saying so (some FUSE
                // drives, /proc). Reading it tells which.
                kernel = any;
                break;
            }
            any = true;
            if !on_bytes(n as u64) {
                return Err(cancelled_err());
            }
        }
    }
    if !kernel {
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = match from.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            to.write_all(&buf[..n])?;
            if !on_bytes(n as u64) {
                return Err(cancelled_err());
            }
        }
    }
    // Drives without Linux permissions (some FAT, NTFS and FUSE mounts) refuse this: the copy itself is fine.
    let _ = to.set_permissions(md.permissions());
    if let Ok(t) = md.modified() {
        let _ = to.set_times(fs::FileTimes::new().set_modified(t));
    }
    Ok(())
}

/// Leftover `.ycopy-part` files (Yile closed in the middle of a copy) are just partial copies: safe to delete.
#[allow(dead_code)]
pub fn is_part_file(name: &str) -> bool {
    name.ends_with(PART_SUFFIX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("yile-engine-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn req(kind: OpKind, sources: Vec<PathBuf>, dest: &Path) -> OpRequest {
        OpRequest { kind, sources, dest: Some(dest.to_path_buf()), record: true }
    }

    fn never(_: &[Conflict]) -> Option<Vec<Resolution>> {
        panic!("no conflicts expected")
    }

    #[test]
    fn copies_trees_with_progress_and_no_part_files() {
        let root = temp("tree");
        fs::create_dir_all(root.join("src/a/b")).unwrap();
        fs::write(root.join("src/one.txt"), vec![1u8; 3000]).unwrap();
        fs::write(root.join("src/a/b/two.bin"), vec![2u8; 5 << 20]).unwrap();
        fs::create_dir_all(root.join("dst")).unwrap();
        let p = Progress::new("Copying");
        let out = run(&req(OpKind::Copy, vec![root.join("src")], &root.join("dst")), &p, Options::default(), &mut never);
        assert!(out.errors.is_empty() && !out.cancelled, "{out:?}");
        assert_eq!(fs::read(root.join("dst/src/a/b/two.bin")).unwrap().len(), 5 << 20);
        assert_eq!(fs::read(root.join("dst/src/one.txt")).unwrap(), vec![1u8; 3000]);
        assert!(root.join("src/one.txt").exists());
        assert_eq!(p.total.load(Ordering::Relaxed), 3000 + (5 << 20));
        assert_eq!(p.done.load(Ordering::Relaxed), p.total.load(Ordering::Relaxed));
        assert_eq!(p.items_done.load(Ordering::Relaxed), 2);
        assert_eq!(p.phase(), phase::DONE);
        let leftovers = walkdir(&root.join("dst")).into_iter().filter(|p| p.to_string_lossy().ends_with(PART_SUFFIX)).count();
        assert_eq!(leftovers, 0);
        fs::remove_dir_all(&root).unwrap();
    }

    fn walkdir(d: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for e in fs::read_dir(d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(walkdir(&p));
            }
            out.push(p);
        }
        out
    }

    #[cfg(unix)]
    #[test]
    fn pipes_dont_hang_and_locked_folders_are_reported() {
        use std::os::unix::fs::PermissionsExt;
        let root = temp("special");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("dst")).unwrap();
        fs::write(root.join("src/ok.txt"), b"ok").unwrap();
        assert!(std::process::Command::new("mkfifo").arg(root.join("src/pipe")).status().unwrap().success());
        let out = run(&req(OpKind::Copy, vec![root.join("src")], &root.join("dst")), &Progress::default(), Options::default(), &mut never);
        assert_eq!(out.errors.len(), 1, "{out:?}");
        assert_eq!(fs::read(root.join("dst/src/ok.txt")).unwrap(), b"ok");
        // Read-only taken off is only for the owner.
        fs::set_permissions(root.join("src/ok.txt"), fs::Permissions::from_mode(0o444)).unwrap();
        crate::files::ops::make_writable(&root.join("src/ok.txt")).unwrap();
        assert_eq!(fs::metadata(root.join("src/ok.txt")).unwrap().permissions().mode() & 0o777, 0o644);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn keeps_modified_time() {
        let root = temp("mtime");
        fs::write(root.join("f"), b"x").unwrap();
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        fs::File::options().write(true).open(root.join("f")).unwrap().set_times(fs::FileTimes::new().set_modified(old)).unwrap();
        fs::create_dir(root.join("d")).unwrap();
        run(&req(OpKind::Copy, vec![root.join("f")], &root.join("d")), &Progress::default(), Options::default(), &mut never);
        assert_eq!(fs::metadata(root.join("d/f")).unwrap().modified().unwrap(), old);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn same_folder_copy_gets_a_free_name_and_move_there_does_nothing() {
        let root = temp("inplace");
        fs::write(root.join("a.txt"), b"1").unwrap();
        let out = run(&req(OpKind::Copy, vec![root.join("a.txt")], &root), &Progress::default(), Options::default(), &mut never);
        assert!(out.errors.is_empty());
        assert_eq!(fs::read(root.join("a (2).txt")).unwrap(), b"1");
        run(&req(OpKind::Move, vec![root.join("a.txt")], &root), &Progress::default(), Options::default(), &mut never);
        assert!(root.join("a.txt").exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn same_drive_move_renames_and_merges_into_existing_folders() {
        let root = temp("move");
        fs::create_dir_all(root.join("src/f/sub")).unwrap();
        fs::write(root.join("src/f/sub/x.txt"), b"x").unwrap();
        fs::write(root.join("src/f/y.txt"), b"y").unwrap();
        fs::create_dir_all(root.join("dst/f/sub")).unwrap();
        fs::write(root.join("dst/f/sub/z.txt"), b"z").unwrap();
        let out = run(&req(OpKind::Move, vec![root.join("src/f")], &root.join("dst")), &Progress::default(), Options::default(), &mut never);
        assert!(out.errors.is_empty(), "{out:?}");
        assert!(!root.join("src/f").exists());
        for f in ["dst/f/sub/x.txt", "dst/f/sub/z.txt", "dst/f/y.txt"] {
            assert!(root.join(f).exists(), "{f}");
        }
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn conflicts_are_asked_all_at_once_and_applied() {
        let root = temp("conflicts");
        fs::create_dir_all(root.join("src/dir")).unwrap();
        fs::write(root.join("src/keep.txt"), b"new keep").unwrap();
        fs::write(root.join("src/skip.txt"), b"new skip").unwrap();
        fs::write(root.join("src/dir/inner.txt"), b"inner").unwrap();
        fs::create_dir_all(root.join("dst/src/dir")).unwrap();
        fs::write(root.join("dst/src/keep.txt"), b"old keep").unwrap();
        fs::write(root.join("dst/src/skip.txt"), b"old skip").unwrap();
        fs::write(root.join("dst/src/dir/inner.txt"), b"old inner").unwrap();
        let mut asked = Vec::new();
        let p = Progress::default();
        let out = run(&req(OpKind::Copy, vec![root.join("src")], &root.join("dst")), &p, Options::default(), &mut |c: &[Conflict]| {
            asked = c.iter().map(|c| c.dst.file_name().unwrap().to_string_lossy().into_owned()).collect();
            Some(c.iter().map(|c| if c.dst.ends_with("skip.txt") { Resolution::Skip } else { Resolution::KeepBoth }).collect())
        });
        asked.sort();
        assert_eq!(asked, ["inner.txt", "keep.txt", "skip.txt"]);
        assert_eq!(out.skipped, 1);
        assert_eq!(fs::read(root.join("dst/src/keep.txt")).unwrap(), b"old keep");
        assert_eq!(fs::read(root.join("dst/src/keep (2).txt")).unwrap(), b"new keep");
        assert_eq!(fs::read(root.join("dst/src/skip.txt")).unwrap(), b"old skip");
        assert!(!root.join("dst/src/skip (2).txt").exists());
        assert_eq!(fs::read(root.join("dst/src/dir/inner (2).txt")).unwrap(), b"inner");
        // Bytes of the skipped file aren't counted.
        assert_eq!(p.total.load(Ordering::Relaxed), 8 + 5);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn keep_both_on_a_folder_moves_everything_planned_inside_it() {
        let root = temp("keepdir");
        fs::create_dir_all(root.join("src/thing")).unwrap();
        fs::write(root.join("src/thing/a.txt"), b"a").unwrap();
        fs::create_dir_all(root.join("dst")).unwrap();
        fs::write(root.join("dst/thing"), b"a file in the way").unwrap();
        let out = run(&req(OpKind::Copy, vec![root.join("src/thing")], &root.join("dst")), &Progress::default(), Options::default(), &mut |c: &[Conflict]| {
            assert!(c[0].src_dir && !c[0].dst_dir);
            Some(vec![Resolution::KeepBoth])
        });
        assert!(out.errors.is_empty(), "{out:?}");
        assert_eq!(fs::read(root.join("dst/thing (2)/a.txt")).unwrap(), b"a");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn same_names_from_different_folders_both_arrive() {
        let root = temp("dupes");
        fs::create_dir_all(root.join("x")).unwrap();
        fs::create_dir_all(root.join("y")).unwrap();
        fs::create_dir_all(root.join("dst")).unwrap();
        fs::write(root.join("x/same.txt"), b"x").unwrap();
        fs::write(root.join("y/same.txt"), b"y").unwrap();
        let out = run(&req(OpKind::Copy, vec![root.join("x/same.txt"), root.join("y/same.txt")], &root.join("dst")), &Progress::default(), Options::default(), &mut never);
        assert!(out.errors.is_empty());
        assert_eq!(fs::read(root.join("dst/same.txt")).unwrap(), b"x");
        assert_eq!(fs::read(root.join("dst/same (2).txt")).unwrap(), b"y");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn cancel_leaves_no_part_file_and_cancel_at_conflicts_copies_nothing() {
        let root = temp("cancel");
        fs::write(root.join("big"), vec![0u8; 4 << 20]).unwrap();
        fs::create_dir(root.join("d")).unwrap();
        let p = Progress::default();
        p.cancel.store(true, Ordering::Relaxed);
        let out = run(&req(OpKind::Copy, vec![root.join("big")], &root.join("d")), &p, Options::default(), &mut never);
        assert!(out.cancelled);
        assert_eq!(fs::read_dir(root.join("d")).unwrap().count(), 0);
        fs::write(root.join("d/big"), b"old").unwrap();
        let out = run(&req(OpKind::Copy, vec![root.join("big")], &root.join("d")), &Progress::default(), Options::default(), &mut |_: &[Conflict]| None);
        assert!(out.cancelled);
        assert_eq!(fs::read(root.join("d/big")).unwrap(), b"old");
        assert_eq!(fs::read_dir(root.join("d")).unwrap().count(), 1);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn copy_into_itself_is_an_error_and_others_still_go() {
        let root = temp("itself");
        fs::create_dir_all(root.join("a/b")).unwrap();
        fs::write(root.join("c.txt"), b"c").unwrap();
        let out = run(&req(OpKind::Copy, vec![root.join("a"), root.join("c.txt")], &root.join("a/b")), &Progress::default(), Options::default(), &mut never);
        assert_eq!(out.errors.len(), 1);
        assert!(root.join("a/b/c.txt").exists());
        assert!(out.error_text(OpKind::Copy).unwrap().contains("into itself"));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn errors_are_collected_and_the_rest_continues() {
        let root = temp("errors");
        fs::create_dir_all(root.join("d")).unwrap();
        fs::write(root.join("ok.txt"), b"ok").unwrap();
        let out = run(&req(OpKind::Copy, vec![root.join("missing.txt"), root.join("ok.txt")], &root.join("d")), &Progress::default(), Options::default(), &mut never);
        assert_eq!(out.errors.len(), 1);
        assert!(root.join("d/ok.txt").exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn parallel_small_files_all_arrive() {
        let root = temp("parallel");
        fs::create_dir_all(root.join("src")).unwrap();
        for i in 0..50 {
            fs::write(root.join(format!("src/f{i}.txt")), format!("{i}")).unwrap();
        }
        fs::create_dir(root.join("d")).unwrap();
        let mut plan = plan(&req(OpKind::Copy, vec![root.join("src")], &root.join("d")), &Progress::default());
        let errors = Mutex::new(Vec::new());
        let replaced = Mutex::new(Vec::new());
        let p = Progress::default();
        let (landed, made) = (Mutex::new(HashMap::new()), Mutex::new(Vec::new()));
        let ctx = Ctx { p: &p, moving: false, errors: &errors, replaced: &replaced, tops: &HashSet::new(), landed: &landed, made_dirs: &made, replace_to_trash: true };
        let dir = plan.steps.remove(0);
        ctx.step(&dir).unwrap();
        run_parallel(&plan.steps, &ctx);
        assert!(errors.lock().unwrap().is_empty());
        for i in 0..50 {
            assert_eq!(fs::read_to_string(root.join(format!("d/src/f{i}.txt"))).unwrap(), format!("{i}"));
        }
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn identical_files_are_skipped_without_asking_and_replace_trashes_the_old_one() {
        let root = temp("identical");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("dst/src")).unwrap();
        fs::write(root.join("src/same.txt"), b"same").unwrap();
        fs::write(root.join("src/diff.txt"), b"new").unwrap();
        fs::copy(root.join("src/same.txt"), root.join("dst/src/same.txt")).unwrap();
        let t = fs::metadata(root.join("src/same.txt")).unwrap().modified().unwrap();
        fs::File::options().write(true).open(root.join("dst/src/same.txt")).unwrap().set_times(fs::FileTimes::new().set_modified(t)).unwrap();
        fs::write(root.join("dst/src/diff.txt"), b"old").unwrap();
        let p = Progress::default();
        let out = run(&req(OpKind::Copy, vec![root.join("src")], &root.join("dst")), &p, Options { replace_to_trash: false, staged: false }, &mut |c: &[Conflict]| {
            assert_eq!(c.len(), 1);
            assert!(c[0].dst.ends_with("diff.txt") && c[0].src_size == 3);
            Some(vec![Resolution::Replace])
        });
        assert!(out.errors.is_empty(), "{out:?}");
        assert_eq!((out.identical, out.skipped), (1, 0));
        assert_eq!(fs::read(root.join("dst/src/diff.txt")).unwrap(), b"new");
        assert!(!root.join("dst/src/diff (2).txt").exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn moving_onto_an_identical_file_removes_the_original_and_replace_remembers_where_the_old_one_went() {
        let root = temp("moveident");
        fs::create_dir_all(root.join("a/f")).unwrap();
        fs::create_dir_all(root.join("b/f")).unwrap();
        fs::write(root.join("a/f/same.bin"), vec![7u8; (9 << 20) + 3]).unwrap();
        fs::copy(root.join("a/f/same.bin"), root.join("b/f/same.bin")).unwrap();
        let t = fs::metadata(root.join("a/f/same.bin")).unwrap().modified().unwrap();
        fs::File::options().write(true).open(root.join("b/f/same.bin")).unwrap().set_times(fs::FileTimes::new().set_modified(t)).unwrap();
        // Same size and time but different bytes: still asked about.
        fs::write(root.join("a/f/differs.txt"), b"aaaa").unwrap();
        fs::write(root.join("b/f/differs.txt"), b"bbbb").unwrap();
        let t2 = fs::metadata(root.join("a/f/differs.txt")).unwrap().modified().unwrap();
        fs::File::options().write(true).open(root.join("b/f/differs.txt")).unwrap().set_times(fs::FileTimes::new().set_modified(t2)).unwrap();
        let out = run(&req(OpKind::Move, vec![root.join("a/f")], &root.join("b")), &Progress::default(), Options { replace_to_trash: false, staged: false }, &mut |c: &[Conflict]| {
            assert_eq!(c.len(), 1);
            Some(vec![Resolution::Skip])
        });
        assert!(out.errors.is_empty(), "{out:?}");
        assert_eq!((out.identical, out.originals_removed, out.skipped), (1, 1, 1));
        assert!(!root.join("a/f/same.bin").exists());
        assert_eq!(out.trashed_originals.len(), 1);
        assert!(out.trashed_originals[0].exists());
        assert!(root.join("a/f/differs.txt").exists(), "skipped stays");
        assert!(out.note().unwrap().contains("originals to the trash"));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn comparing_stops_at_the_first_difference() {
        let root = temp("compare");
        fs::write(root.join("x"), vec![1u8; 10 << 20]).unwrap();
        let mut y = vec![1u8; 10 << 20];
        y[(10 << 20) - 1] = 2;
        fs::write(root.join("y"), &y).unwrap();
        assert!(!same_bytes(&root.join("x"), &root.join("y"), &mut |_| true).unwrap());
        assert!(same_bytes(&root.join("x"), &root.join("x"), &mut |_| true).unwrap());
        fs::write(root.join("empty1"), b"").unwrap();
        fs::write(root.join("empty2"), b"").unwrap();
        assert!(same_bytes(&root.join("empty1"), &root.join("empty2"), &mut |_| true).unwrap());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_name_taken_meanwhile_is_kept_beside_it() {
        let root = temp("meanwhile");
        fs::write(root.join("f.txt"), b"new").unwrap();
        fs::create_dir(root.join("d")).unwrap();
        let errors = Mutex::new(Vec::new());
        let replaced = Mutex::new(Vec::new());
        let p = Progress::default();
        let (landed, made) = (Mutex::new(HashMap::new()), Mutex::new(Vec::new()));
        let ctx = Ctx { p: &p, moving: false, errors: &errors, replaced: &replaced, tops: &HashSet::new(), landed: &landed, made_dirs: &made, replace_to_trash: true };
        // Planned when d/f.txt didn't exist; then something else put one there.
        fs::write(root.join("d/f.txt"), b"theirs").unwrap();
        ctx.step(&Step::File { src: root.join("f.txt"), dst: root.join("d/f.txt"), size: 3, replace: false }).unwrap();
        assert_eq!(fs::read(root.join("d/f.txt")).unwrap(), b"theirs");
        assert_eq!(fs::read(root.join("d/f (2).txt")).unwrap(), b"new");
        fs::remove_dir_all(&root).unwrap();
    }

    /// Replace never costs the old file when the new one can't be copied, whichever way Replace is set.
    #[test]
    fn a_replace_that_fails_leaves_the_old_file_alone() {
        for to_trash in [true, false] {
            let root = temp(&format!("safereplace-{to_trash}"));
            fs::create_dir_all(root.join("d")).unwrap();
            fs::write(root.join("f.txt"), b"new").unwrap();
            fs::write(root.join("d/f.txt"), b"old").unwrap();
            let gone = root.join("f.txt");
            let out = run(&req(OpKind::Copy, vec![gone.clone()], &root.join("d")), &Progress::default(), Options { replace_to_trash: to_trash, staged: false }, &mut |_: &[Conflict]| {
                fs::remove_file(&gone).unwrap(); // the source vanishes between the question and the copy
                Some(vec![Resolution::Replace])
            });
            assert_eq!(out.errors.len(), 1, "{out:?}");
            assert_eq!(fs::read(root.join("d/f.txt")).unwrap(), b"old");
            assert!(out.replaced.is_empty() && out.arrived.is_empty(), "Ctrl+Z must not take the old file away: {out:?}");
            assert_eq!(fs::read_dir(root.join("d")).unwrap().count(), 1);
            // And one that works.
            fs::write(root.join("f.txt"), b"new").unwrap();
            let out = run(&req(OpKind::Move, vec![gone.clone()], &root.join("d")), &Progress::default(), Options { replace_to_trash: to_trash, staged: false }, &mut |_: &[Conflict]| Some(vec![Resolution::Replace]));
            assert!(out.errors.is_empty(), "{out:?}");
            assert_eq!(fs::read(root.join("d/f.txt")).unwrap(), b"new");
            assert_eq!((out.replaced.len(), out.arrived.len()), (usize::from(to_trash), 1));
            assert_eq!(fs::read_dir(root.join("d")).unwrap().count(), 1);
            fs::remove_dir_all(&root).unwrap();
        }
    }

    #[test]
    fn a_folder_is_not_replaced_by_something_inside_it() {
        let root = temp("inside");
        fs::create_dir_all(root.join("yile")).unwrap();
        fs::write(root.join("yile/yile"), b"the program").unwrap();
        fs::write(root.join("yile/readme"), b"r").unwrap();
        let out = run(&req(OpKind::Move, vec![root.join("yile/yile")], &root), &Progress::default(), Options { replace_to_trash: false, staged: false }, &mut |c: &[Conflict]| {
            assert!(c[0].dst_dir);
            Some(vec![Resolution::Replace])
        });
        assert_eq!((out.errors.len(), out.skipped), (1, 0), "{out:?}");
        assert_eq!(fs::read(root.join("yile/yile")).unwrap(), b"the program");
        assert!(root.join("yile/readme").exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn moving_into_the_same_folder_by_another_path_does_nothing() {
        let root = temp("samedir");
        fs::create_dir_all(root.join("real")).unwrap();
        fs::write(root.join("real/only.txt"), b"x").unwrap();
        std::os::unix::fs::symlink(root.join("real"), root.join("link")).unwrap();
        let out = run(&req(OpKind::Move, vec![root.join("real/only.txt")], &root.join("link")), &Progress::default(), Options::default(), &mut never);
        assert_eq!((out.identical, out.originals_removed, out.errors.len()), (0, 0, 0), "{out:?}");
        assert!(root.join("real/only.txt").exists());
        // A folder into itself through the link.
        let out = run(&req(OpKind::Copy, vec![root.join("real")], &root.join("link")), &Progress::default(), Options::default(), &mut never);
        assert_eq!(out.errors.len(), 1);
        fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn names_in_another_case_are_the_same_names() {
        let root = temp("case");
        fs::create_dir_all(root.join("src/Sub")).unwrap();
        fs::create_dir_all(root.join("dst/src/sub")).unwrap();
        fs::write(root.join("src/Sub/A.txt"), b"new").unwrap();
        fs::write(root.join("dst/src/sub/a.TXT"), b"older").unwrap();
        let mut asked = 0;
        let out = run(&req(OpKind::Copy, vec![root.join("src")], &root.join("dst")), &Progress::default(), Options { replace_to_trash: false, staged: false }, &mut |c: &[Conflict]| {
            asked = c.len();
            Some(vec![Resolution::Replace; c.len()])
        });
        assert!(out.errors.is_empty(), "{out:?}");
        assert_eq!(asked, 1);
        assert_eq!(fs::read_dir(root.join("dst/src/sub")).unwrap().count(), 1);
        // The same folder spelled differently: nothing to move.
        let other = PathBuf::from(root.join("src/Sub").to_string_lossy().to_uppercase());
        let out = run(&req(OpKind::Move, vec![root.join("src/Sub/A.txt")], &other), &Progress::default(), Options::default(), &mut never);
        assert_eq!((out.identical, out.originals_removed), (0, 0));
        assert!(root.join("src/Sub/A.txt").exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_longest_names_can_be_copied() {
        let root = temp("longname");
        let name = format!("{}.txt", "n".repeat(251));
        fs::write(root.join(&name), b"x").unwrap();
        fs::create_dir(root.join("d")).unwrap();
        let out = run(&req(OpKind::Copy, vec![root.join(&name)], &root.join("d")), &Progress::default(), Options::default(), &mut never);
        assert!(out.errors.is_empty(), "{out:?}");
        assert!(root.join("d").join(&name).exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn folders_keep_their_date_and_a_skipped_folder_keeps_its_empty_subfolders() {
        let root = temp("dirdate");
        fs::create_dir_all(root.join("src/in")).unwrap();
        fs::create_dir_all(root.join("dst")).unwrap();
        fs::write(root.join("src/in/f"), b"f").unwrap();
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        for d in ["src/in", "src"] {
            crate::platform::set_folder_time(&root.join(d), old).unwrap();
        }
        let out = run(&req(OpKind::Copy, vec![root.join("src")], &root.join("dst")), &Progress::default(), Options::default(), &mut never);
        assert!(out.errors.is_empty(), "{out:?}");
        for d in ["dst/src", "dst/src/in"] {
            assert_eq!(fs::metadata(root.join(d)).unwrap().modified().unwrap(), old, "{d}");
        }
        // Skip on a folder (a file has its name): its empty subfolders stay too.
        fs::create_dir_all(root.join("m/thing/empty")).unwrap();
        fs::create_dir_all(root.join("n")).unwrap();
        fs::write(root.join("n/thing"), b"a file").unwrap();
        let mut plan = Plan::default();
        plan.walk(&root.join("m/thing"), &root.join("n/thing"), true, &Progress::default());
        assert_eq!(plan.src_dirs.len(), 2);
        plan.apply(&[Resolution::Skip]);
        assert!(plan.src_dirs.is_empty() && plan.steps.is_empty());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn two_copies_never_share_a_part_file() {
        let d = std::env::temp_dir();
        let a = Part::claim(&d.join("A.txt"));
        let b = Part::claim(&d.join("a.txt"));
        assert_ne!(a.0.to_string_lossy().to_lowercase(), b.0.to_string_lossy().to_lowercase());
        let first = a.0.clone();
        drop(a);
        assert_eq!(Part::claim(&d.join("A.txt")).0, first);
    }

    #[test]
    fn jobs_to_one_drive_take_turns() {
        let a = Progress::default();
        let first = DriveTurn::wait("test-drive-q", &a).unwrap();
        let b = std::sync::Arc::new(Progress::default());
        let b2 = b.clone();
        let waiter = std::thread::spawn(move || DriveTurn::wait("test-drive-q", &b2).is_some());
        std::thread::sleep(std::time::Duration::from_millis(400));
        assert_eq!(b.phase(), phase::QUEUED);
        // Another drive doesn't wait.
        assert!(DriveTurn::wait("test-drive-other", &Progress::default()).is_some());
        drop(first);
        assert!(waiter.join().unwrap());
        // Cancelled while waiting: gives up its place.
        let hold = DriveTurn::wait("test-drive-q", &a).unwrap();
        let c = Progress::default();
        c.cancel.store(true, Ordering::Relaxed);
        assert!(DriveTurn::wait("test-drive-q", &c).is_none());
        drop(hold);
        assert!(!DRIVE_QUEUE.lock().unwrap().iter().any(|(d, _)| d == "test-drive-q"));
    }

    #[cfg(unix)]
    #[test]
    fn links_are_copied_as_links() {
        let root = temp("links");
        fs::create_dir_all(root.join("src")).unwrap();
        std::os::unix::fs::symlink("nowhere", root.join("src/l")).unwrap();
        fs::create_dir(root.join("d")).unwrap();
        let out = run(&req(OpKind::Copy, vec![root.join("src")], &root.join("d")), &Progress::default(), Options::default(), &mut never);
        assert!(out.errors.is_empty(), "{out:?}");
        assert_eq!(fs::read_link(root.join("d/src/l")).unwrap(), PathBuf::from("nowhere"));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn only_a_drive_change_makes_a_rename_copy() {
        assert!(crosses_devices(&io::Error::from(io::ErrorKind::CrossesDevices)));
        assert!(!crosses_devices(&io::Error::from(io::ErrorKind::PermissionDenied)));
        assert!(!crosses_devices(&io::Error::from_raw_os_error(if cfg!(windows) { 32 } else { 16 })));
    }

    #[test]
    fn rename_fallback_copies_and_removes() {
        let root = temp("fallback");
        fs::create_dir_all(root.join("src/in")).unwrap();
        fs::write(root.join("src/in/f"), b"f").unwrap();
        fs::create_dir(root.join("d")).unwrap();
        let errors = Mutex::new(Vec::new());
        let replaced = Mutex::new(Vec::new());
        let p = Progress::default();
        let (landed, made) = (Mutex::new(HashMap::new()), Mutex::new(Vec::new()));
        let ctx = Ctx { p: &p, moving: true, errors: &errors, replaced: &replaced, tops: &HashSet::new(), landed: &landed, made_dirs: &made, replace_to_trash: true };
        ctx.rename_fallback(&root.join("src"), &root.join("d/src")).unwrap();
        assert!(!root.join("src").exists());
        assert_eq!(fs::read(root.join("d/src/in/f")).unwrap(), b"f");
        fs::remove_dir_all(&root).unwrap();
    }
}
