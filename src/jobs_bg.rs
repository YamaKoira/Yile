//! Jobs that went on in the background (the window was closed with "Finish in background") are shown in the other
//! Yile windows.
//!
//! The windowless Yile writes `<config>/jobs/<pid>.json` (what's running, how far, how it ended) a couple of times a
//! second; every other Yile window with the copy engine on reads that folder once a second and lists those jobs in its
//! own jobs window. Pause and Cancel there write `<pid>.cmd`, which the background Yile picks up. One small file per
//! background Yile, gone a while after it finished.

use crate::{
    files::ops::OpResult,
    jobs::{JobEnd, JobKind},
    progress::{phase, Progress},
};
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    sync::{atomic::Ordering, mpsc::Receiver, Arc},
    time::{Duration, Instant, SystemTime},
};

/// A finished report stays listed this long in the other windows...
const SHOW_ENDED_FOR: Duration = Duration::from_secs(60);
/// ...and its file is deleted after this.
const DELETE_AFTER: Duration = Duration::from_secs(600);
/// A report not rewritten for this long while jobs were still running: that Yile is gone (crashed, killed).
const STALE: Duration = Duration::from_secs(5);

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Report {
    pub id: u64,
    pub kind: JobKind,
    pub what: String,
    pub dest: Option<PathBuf>,
    pub phase: u8,
    pub done: u64,
    pub total: u64,
    pub items_done: u64,
    pub items_total: u64,
    pub paused: bool,
    pub cancelled: bool,
    pub current: String,
    pub end: Option<JobEnd>,
}

#[derive(Serialize, Deserialize, Default, Debug)]
pub struct ReportFile {
    pub pid: u32,
    pub reports: Vec<Report>,
}

pub fn dir() -> PathBuf {
    crate::config::config_dir().join("jobs")
}

fn report_path(pid: u32) -> PathBuf {
    dir().join(format!("{pid}.json"))
}

fn cmd_path(pid: u32) -> PathBuf {
    dir().join(format!("{pid}.cmd"))
}

/// A job handed over to the background: what's needed to describe it.
pub struct Seed {
    pub id: u64,
    pub kind: JobKind,
    pub what: String,
    pub dest: Option<PathBuf>,
    pub progress: Arc<Progress>,
}

impl Seed {
    fn report(&self, end: Option<&JobEnd>) -> Report {
        let p = &self.progress;
        Report {
            id: self.id,
            kind: self.kind,
            what: self.what.clone(),
            dest: self.dest.clone(),
            phase: p.phase(),
            done: p.done.load(Ordering::Relaxed),
            total: p.total.load(Ordering::Relaxed),
            items_done: p.items_done.load(Ordering::Relaxed),
            items_total: p.items_total.load(Ordering::Relaxed),
            paused: p.paused.load(Ordering::Relaxed),
            cancelled: p.cancelled(),
            current: p.current.lock().map(|c| c.clone()).unwrap_or_default(),
            end: end.cloned(),
        }
    }
}

/// How a file operation ended, in the words the jobs window uses (shared with the window's own results).
pub fn end_of(r: &OpResult) -> JobEnd {
    let verb = match r.request.kind {
        crate::files::ops::OpKind::Move => "Moved",
        crate::files::ops::OpKind::Shred => "Shredded",
        crate::files::ops::OpKind::Extract | crate::files::ops::OpKind::ExtractToFolder => "Extracted",
        crate::files::ops::OpKind::CompressZip | crate::files::ops::OpKind::Compress7z => "Compressed",
        _ => "Copied",
    };
    let n = r.request.sources.len();
    let text = if r.cancelled { "Cancelled. What was already done stays.".to_owned() } else { r.error.clone().unwrap_or_else(|| format!("{verb} {n} item(s)")) };
    let text = match &r.note {
        Some(note) if !r.cancelled => format!("{text}  ·  {note}"),
        _ => text,
    };
    // (Shredding reports one error text, not a list: it still counts as a problem.)
    let errors = match (&r.error, r.errors.is_empty()) {
        (Some(e), true) if !r.cancelled => vec![(PathBuf::new(), e.clone())],
        _ => r.errors.clone(),
    };
    JobEnd { text, cancelled: r.cancelled, errors }
}

fn write_atomic(path: &std::path::Path, text: &str) {
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

/// The windowless Yile: reports its jobs until they've all ended, then quits the process.
pub fn run_background(seeds: Vec<Seed>, ops: Receiver<OpResult>, others: Receiver<(u64, JobEnd)>) -> ! {
    let pid = std::process::id();
    let _ = std::fs::create_dir_all(dir());
    let mut ends: std::collections::HashMap<u64, JobEnd> = std::collections::HashMap::new();
    let mut done_since: Option<Instant> = None;
    loop {
        while let Ok(r) = ops.try_recv() {
            if let Some(id) = r.job {
                ends.insert(id, end_of(&r));
            }
        }
        while let Ok((id, end)) = others.try_recv() {
            ends.insert(id, end);
        }
        // Pause / Resume / Cancel from another window.
        if let Ok(text) = std::fs::read_to_string(cmd_path(pid)) {
            let _ = std::fs::remove_file(cmd_path(pid));
            for line in text.lines() {
                let mut it = line.split_whitespace();
                let (Some(what), Some(id)) = (it.next(), it.next().and_then(|i| i.parse::<u64>().ok())) else { continue };
                if let Some(s) = seeds.iter().find(|s| s.id == id) {
                    match what {
                        "cancel" => {
                            s.progress.cancel.store(true, Ordering::Relaxed);
                            s.progress.paused.store(false, Ordering::Relaxed);
                        }
                        "pause" => s.progress.paused.store(true, Ordering::Relaxed),
                        "resume" => s.progress.paused.store(false, Ordering::Relaxed),
                        _ => {}
                    }
                }
            }
        }
        let file = ReportFile { pid, reports: seeds.iter().map(|s| s.report(ends.get(&s.id))).collect() };
        if let Ok(json) = serde_json::to_string(&file) {
            write_atomic(&report_path(pid), &json);
        }
        // Done when every job has its result (or the workers have all finished and a result went missing: give it
        // a couple of seconds, then stop waiting).
        let workers_done = seeds.iter().all(|s| s.progress.phase() == phase::DONE);
        if workers_done {
            done_since.get_or_insert_with(Instant::now);
        }
        if seeds.iter().all(|s| ends.contains_key(&s.id)) || done_since.is_some_and(|t| t.elapsed() > Duration::from_secs(2)) {
            // The final report stays for the other windows to show for a while.
            std::process::exit(0);
        }
        std::thread::sleep(Duration::from_millis(400));
    }
}

/// What another (windowless) Yile reports, for the jobs list of this window.
pub struct Seen {
    pub pid: u32,
    pub report: Report,
    /// Its Yile stopped reporting with this still running.
    pub lost: bool,
}

/// The other Yiles' reports (not this process's, not ones long finished). Old files are tidied away.
pub fn read_others() -> Vec<Seen> {
    let me = std::process::id();
    let now = SystemTime::now();
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir()) else { return out };
    for e in rd.flatten() {
        let path = e.path();
        if path.extension().is_none_or(|x| x != "json") {
            continue;
        }
        let age = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| now.duration_since(t).ok()).unwrap_or_default();
        if age > DELETE_AFTER {
            let _ = std::fs::remove_file(&path);
            continue;
        }
        let Some(file) = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<ReportFile>(&t).ok()) else { continue };
        if file.pid == me {
            continue;
        }
        let all_ended = file.reports.iter().all(|r| r.end.is_some());
        if all_ended && age > SHOW_ENDED_FOR {
            continue;
        }
        let lost = !all_ended && age > STALE;
        out.extend(file.reports.into_iter().map(|report| Seen { pid: file.pid, report, lost }));
    }
    out
}

/// Pause / Resume / Cancel for a job of another Yile.
pub fn send(pid: u32, what: &str, id: u64) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(cmd_path(pid)) {
        let _ = writeln!(f, "{what} {id}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_round_trip() {
        let p = Arc::new(Progress::default());
        p.total.store(10, Ordering::Relaxed);
        p.done.store(4, Ordering::Relaxed);
        let seed = Seed { id: 3, kind: JobKind::Move, what: "2 items".into(), dest: Some("/x".into()), progress: p };
        let file = ReportFile { pid: 1, reports: vec![seed.report(None)] };
        let back: ReportFile = serde_json::from_str(&serde_json::to_string(&file).unwrap()).unwrap();
        assert_eq!(back.reports, file.reports);
        assert_eq!((back.reports[0].done, back.reports[0].kind), (4, JobKind::Move));
    }
}
