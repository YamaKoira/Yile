//! Jobs: copies and moves by Yile's own engine, shown behind the jobs button in the toolbar (Nautilus style).
//!
//! A job is registered the moment it starts, but the button only appears once a job has been running for
//! [`SHOW_AFTER`] (one timestamp check per frame), so quick copies never flash it. Each Yile window is its own process:
//! a window only knows the jobs it started.

use crate::{
    files::engine::{Conflict, Resolution},
    progress::{phase, Progress},
};
use std::{
    collections::{HashSet, VecDeque},
    path::PathBuf,
    sync::{atomic::Ordering, Arc, Mutex},
    time::{Duration, Instant},
};

/// A job has to run this long before the button shows up.
pub const SHOW_AFTER: Duration = Duration::from_millis(1500);
/// After the last job: the check mark shows this long...
const CHECK_FOR: Duration = Duration::from_secs(2);
/// ...and the button stays this long, so what just finished can still be looked at.
const LINGER: Duration = Duration::from_secs(60);
/// Finished jobs kept in the window (this session only).
const KEEP_FINISHED: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobKind {
    Copy,
    Move,
    /// Overwrite, then delete.
    Shred,
    /// A link dropped from a browser.
    Download,
}

impl JobKind {
    /// Copies and moves can be paused (the others just run or get cancelled).
    pub fn pausable(self) -> bool {
        matches!(self, JobKind::Copy | JobKind::Move)
    }
}

#[derive(Debug, Clone)]
pub struct JobEnd {
    pub text: String,
    pub cancelled: bool,
    pub errors: Vec<(PathBuf, String)>,
}

/// The window closed with jobs still running ("Finish in background"): nobody can answer conflicts any more, so
/// names that already exist are kept side by side (nothing overwritten, nothing skipped).
static BACKGROUND: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_background() {
    BACKGROUND.store(true, Ordering::Relaxed);
}

/// Conflicts waiting for an answer: the worker puts them here and waits; the jobs window answers them one by one.
#[derive(Default)]
pub struct Ask {
    pub inner: Mutex<AskInner>,
}

#[derive(Default)]
pub struct AskInner {
    pub conflicts: Vec<Conflict>,
    pub answers: Vec<Option<Resolution>>,
    /// The one being shown.
    pub current: usize,
    /// "Do the same for the rest".
    pub same_for_rest: bool,
    /// All answered.
    pub done: bool,
}

impl AskInner {
    /// Answers the current conflict (and, with "the same for the rest", all after it).
    pub fn answer(&mut self, r: Resolution) {
        let n = self.conflicts.len();
        let upto = if self.same_for_rest { n } else { (self.current + 1).min(n) };
        for a in self.answers.iter_mut().take(upto).skip(self.current) {
            *a = Some(r);
        }
        self.current = upto;
        self.done = self.current >= n;
    }
}

impl Ask {
    /// Worker side: shows `list` and waits for every answer. None if the job was cancelled meanwhile.
    pub fn ask(&self, list: &[Conflict], p: &Progress, wake: &dyn Fn()) -> Option<Vec<Resolution>> {
        {
            let mut g = self.inner.lock().unwrap();
            *g = AskInner { conflicts: list.to_vec(), answers: vec![None; list.len()], ..Default::default() };
        }
        wake();
        loop {
            if BACKGROUND.load(Ordering::Relaxed) {
                *self.inner.lock().unwrap() = AskInner::default();
                return Some(vec![Resolution::KeepBoth; list.len()]);
            }
            std::thread::sleep(Duration::from_millis(100));
            if p.cancelled() {
                return None;
            }
            let mut g = self.inner.lock().unwrap();
            if g.done {
                let answers = g.answers.iter().map(|a| a.unwrap_or(Resolution::KeepBoth)).collect();
                *g = AskInner::default();
                return Some(answers);
            }
        }
    }
}

pub struct Job {
    pub id: u64,
    /// Conflicts to answer (copy engine).
    pub ask: Arc<Ask>,
    pub kind: JobKind,
    pub progress: Arc<Progress>,
    /// "3 items" or the one item's name.
    pub what: String,
    pub dest: Option<PathBuf>,
    pub started: Instant,
    pub ended: Option<Instant>,
    pub end: Option<JobEnd>,
    /// (when, bytes done) over the last few seconds, for the speed.
    samples: VecDeque<(Instant, u64)>,
}

impl Job {
    pub fn running(&self) -> bool {
        self.ended.is_none()
    }

    pub fn dest_name(&self) -> String {
        self.dest.as_deref().map(|d| d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| d.display().to_string())).unwrap_or_default()
    }

    /// "Copying 3 items to Pictures" / "Copied 3 items to Pictures"
    #[cfg(test)]
    pub fn title(&self) -> String {
        let (a, b, c) = self.title_parts();
        format!("{a}{b}{c}")
    }

    /// The title in three parts: before the name, the name (or "3 items"), after it. Only the name gets shortened
    /// when the window is too narrow.
    pub fn title_parts(&self) -> (String, String, String) {
        let verb = match (self.kind, self.running()) {
            (JobKind::Copy, true) => "Copying",
            (JobKind::Copy, false) => "Copied",
            (JobKind::Move, true) => "Moving",
            (JobKind::Move, false) => "Moved",
            (JobKind::Shred, true) => "Shredding",
            (JobKind::Shred, false) => "Shredded",
            (JobKind::Download, true) => "Downloading",
            (JobKind::Download, false) => "Downloaded",
        };
        let (open, name, close) = match self.what.strip_prefix('"').and_then(|w| w.strip_suffix('"')) {
            Some(n) => ("\"", n.to_owned(), "\""),
            None => ("", self.what.clone(), ""),
        };
        let dest = self.dest_name();
        let tail = if self.kind == JobKind::Download && !dest.is_empty() {
            format!("{close} into {dest}")
        } else if dest.is_empty() || self.kind == JobKind::Shred {
            close.to_owned()
        } else {
            format!("{close} to {dest}")
        };
        (format!("{verb} {open}"), name, tail)
    }

    /// Bytes per second over the last few seconds (None until there's enough to tell).
    pub fn speed(&self) -> Option<f64> {
        let (t0, b0) = *self.samples.front()?;
        let (t1, b1) = *self.samples.back()?;
        let dt = t1.duration_since(t0).as_secs_f64();
        (dt >= 0.75).then(|| b1.saturating_sub(b0) as f64 / dt)
    }

    pub fn seconds_left(&self) -> Option<f64> {
        let speed = self.speed().filter(|s| *s > 1.0)?;
        let p = &self.progress;
        let total = p.total.load(Ordering::Relaxed);
        if total == 0 {
            return None;
        }
        let left = total.saturating_sub(p.done.load(Ordering::Relaxed));
        Some(left as f64 / speed)
    }

    fn sample(&mut self, now: Instant) {
        let p = &self.progress;
        if p.paused.load(Ordering::Relaxed) || p.phase() != phase::RUNNING {
            self.samples.clear();
            return;
        }
        // (A download's size isn't known: its bytes-so-far still give a speed.)
        if self.samples.back().is_some_and(|(t, _)| now.duration_since(*t) < Duration::from_millis(250)) {
            return;
        }
        self.samples.push_back((now, p.done.load(Ordering::Relaxed)));
        while self.samples.front().is_some_and(|(t, _)| now.duration_since(*t) > Duration::from_secs(5)) {
            self.samples.pop_front();
        }
    }

    fn waiting_for_you(&self) -> bool {
        self.running() && self.progress.phase() == phase::CONFLICTS
    }

    pub fn failed(&self) -> bool {
        self.end.as_ref().is_some_and(|e| !e.errors.is_empty())
    }
}

/// What the toolbar button shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ButtonState {
    Hidden,
    /// Combined progress of the running jobs (0..1).
    Running(f32),
    /// A job waits for you (conflicts): pulses in another colour.
    Attention,
    /// All done just now.
    Done,
    /// Done a while ago (or some of it failed): still there to look at.
    Idle { failed: bool },
}

#[derive(Default)]
pub struct Jobs {
    pub list: Vec<Job>,
    next_id: u64,
    /// The jobs window is open.
    pub open: bool,
    /// The button was showing (so the check mark and the linger apply when the last job ends).
    shown: bool,
    /// When the last job that had the button showing ended.
    last_end: Option<Instant>,
    /// A failed job that hasn't been looked at keeps the button around.
    unseen_failure: bool,
    /// Jobs whose conflicts already opened the window by themselves (once is enough).
    popped: HashSet<u64>,
    /// The window opened by itself (for conflicts): it closes again once they're answered.
    auto_opened: bool,
}

impl Jobs {
    pub fn add(&mut self, kind: JobKind, progress: Arc<Progress>, ask: Arc<Ask>, sources: &[PathBuf], dest: Option<PathBuf>) -> u64 {
        self.next_id += 1;
        let what = match sources {
            [one] => one.file_name().map(|n| format!("\"{}\"", n.to_string_lossy())).unwrap_or_else(|| "1 item".into()),
            many => format!("{} items", many.len()),
        };
        self.list.push(Job { id: self.next_id, ask, kind, progress, what, dest, started: Instant::now(), ended: None, end: None, samples: VecDeque::new() });
        self.next_id
    }

    /// The worker reported back. Returns whether the job ever showed in the button (then a toast isn't needed).
    pub fn finish(&mut self, id: u64, end: JobEnd) -> bool {
        let now = Instant::now();
        let mut was_visible = false;
        if let Some(j) = self.list.iter_mut().find(|j| j.id == id) {
            was_visible = self.shown || now.duration_since(j.started) >= SHOW_AFTER;
            if !end.errors.is_empty() {
                self.unseen_failure = true;
            }
            j.progress.finished.store(true, Ordering::Relaxed);
            j.ended = Some(now);
            j.end = Some(end);
        }
        if was_visible {
            self.shown = true;
        }
        if self.list.iter().all(|j| !j.running()) {
            self.last_end = Some(now);
        }
        self.trim();
        was_visible
    }

    /// Running jobs plus the last few finished ones.
    fn trim(&mut self) {
        let finished = self.list.iter().filter(|j| !j.running()).count();
        let mut drop = finished.saturating_sub(KEEP_FINISHED);
        self.list.retain(|j| {
            if drop > 0 && !j.running() {
                drop -= 1;
                false
            } else {
                true
            }
        });
    }

    pub fn clear_finished(&mut self) {
        self.list.retain(Job::running);
        self.unseen_failure = false;
    }

    pub fn remove(&mut self, id: u64) {
        self.list.retain(|j| j.id != id || j.running());
        if !self.list.iter().any(Job::failed) {
            self.unseen_failure = false;
        }
    }

    pub fn any_running(&self) -> bool {
        self.list.iter().any(Job::running)
    }

    pub fn toggle(&mut self) {
        self.open = !self.open;
        self.auto_opened = false;
        if self.open {
            self.unseen_failure = false;
        }
    }

    pub fn close(&mut self) {
        self.open = false;
        self.auto_opened = false;
    }

    /// Opened by itself for conflicts ("Automatically show for conflicts").
    pub fn open_for_conflicts(&mut self) {
        if !self.open {
            self.toggle();
            self.auto_opened = true;
        }
    }

    /// Seconds since the last job ended (for the check mark drawing itself).
    pub fn done_for(&self) -> f32 {
        self.last_end.map(|t| t.elapsed().as_secs_f32()).unwrap_or(10.0)
    }

    /// Once per frame: speed samples and what the button looks like. `always`: Settings → "Always show the jobs
    /// button" (it never hides; idle it's the plain transfers icon).
    pub fn tick(&mut self, always: bool) -> ButtonState {
        // The window opened by itself for conflicts: shut again once nothing waits for you any more.
        if self.auto_opened && self.open && !self.list.iter().any(Job::waiting_for_you) {
            self.close();
        }
        let state = self.state();
        if always && state == ButtonState::Hidden {
            ButtonState::Idle { failed: false }
        } else {
            state
        }
    }

    fn state(&mut self) -> ButtonState {
        let now = Instant::now();
        for j in self.list.iter_mut().filter(|j| j.running()) {
            j.sample(now);
        }
        let running: Vec<&Job> = self.list.iter().filter(|j| j.running()).collect();
        if running.iter().any(|j| j.waiting_for_you()) {
            self.shown = true;
            return ButtonState::Attention;
        }
        if running.iter().any(|j| now.duration_since(j.started) >= SHOW_AFTER) || (self.shown && !running.is_empty()) {
            self.shown = true;
            let (done, total) = running.iter().fold((0u64, 0u64), |(d, t), j| (d + j.progress.done.load(Ordering::Relaxed), t + j.progress.total.load(Ordering::Relaxed)));
            let f = if total == 0 { 0.0 } else { (done as f32 / total as f32).clamp(0.0, 1.0) };
            return ButtonState::Running(f);
        }
        if !running.is_empty() {
            return ButtonState::Hidden;
        }
        let failed = self.unseen_failure;
        if self.open || failed {
            return ButtonState::Idle { failed };
        }
        match self.last_end {
            Some(t) if self.shown && now.duration_since(t) < CHECK_FOR => ButtonState::Done,
            Some(t) if self.shown && now.duration_since(t) < LINGER => ButtonState::Idle { failed: false },
            _ => {
                self.shown = false;
                ButtonState::Hidden
            }
        }
    }

    /// A conflict is waiting and the window isn't open yet.
    #[cfg(test)]
    pub fn wants_attention(&self) -> bool {
        self.list.iter().any(Job::waiting_for_you)
    }

    /// "Automatically show for conflicts": true once for each job that starts waiting for you.
    pub fn take_new_attention(&mut self) -> bool {
        let mut new = false;
        for j in self.list.iter().filter(|j| j.waiting_for_you()) {
            new |= self.popped.insert(j.id);
        }
        new
    }
}

/// "1 min 20 s", "45 s", "2 h 5 min"
pub fn format_secs(s: f64) -> String {
    let s = s.round().max(0.0) as u64;
    match s {
        0..=59 => format!("{s} s"),
        60..=3599 => format!("{} min {} s", s / 60, s % 60),
        _ => format!("{} h {} min", s / 3600, (s % 3600) / 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_jobs_never_show_the_button() {
        let mut jobs = Jobs::default();
        let id = jobs.add(JobKind::Copy, Arc::new(Progress::default()), Arc::default(), &[PathBuf::from("/a/x.txt")], Some("/b".into()));
        assert_eq!(jobs.tick(false), ButtonState::Hidden);
        assert!(!jobs.finish(id, JobEnd { text: "Copied".into(), cancelled: false, errors: vec![] }));
        assert_eq!(jobs.tick(false), ButtonState::Hidden);
        assert_eq!(jobs.list[0].title(), "Copied \"x.txt\" to b");
    }

    #[test]
    fn long_jobs_show_progress_then_a_check_mark() {
        let mut jobs = Jobs::default();
        let p = Arc::new(Progress::default());
        p.total.store(100, Ordering::Relaxed);
        p.done.store(25, Ordering::Relaxed);
        let id = jobs.add(JobKind::Move, p, Arc::default(), &[PathBuf::from("a"), PathBuf::from("b")], None);
        jobs.list[0].started -= SHOW_AFTER;
        assert_eq!(jobs.tick(false), ButtonState::Running(0.25));
        assert!(jobs.finish(id, JobEnd { text: "Moved".into(), cancelled: false, errors: vec![] }));
        assert_eq!(jobs.tick(false), ButtonState::Done);
        jobs.last_end = Some(Instant::now() - CHECK_FOR);
        assert_eq!(jobs.tick(false), ButtonState::Idle { failed: false });
        jobs.last_end = Some(Instant::now() - LINGER);
        assert_eq!(jobs.tick(false), ButtonState::Hidden);
    }

    #[test]
    fn a_failed_quick_job_stays_until_looked_at_and_conflicts_pulse_at_once() {
        let mut jobs = Jobs::default();
        let id = jobs.add(JobKind::Copy, Arc::new(Progress::default()), Arc::default(), &[PathBuf::from("a")], None);
        jobs.finish(id, JobEnd { text: "x".into(), cancelled: false, errors: vec![("a".into(), "denied".into())] });
        assert_eq!(jobs.tick(false), ButtonState::Idle { failed: true });
        jobs.toggle();
        jobs.toggle();
        assert_eq!(jobs.tick(false), ButtonState::Hidden);
        let p = Arc::new(Progress::default());
        p.set_phase(phase::CONFLICTS);
        jobs.add(JobKind::Copy, p, Arc::default(), &[PathBuf::from("a")], None);
        assert_eq!(jobs.tick(false), ButtonState::Attention);
        assert!(jobs.wants_attention());
        assert!(jobs.take_new_attention());
        assert!(!jobs.take_new_attention());
    }

    #[test]
    fn answers_one_by_one_or_the_same_for_the_rest() {
        let c = |n: &str| Conflict { src: n.into(), dst: n.into(), src_dir: false, dst_dir: false, src_size: 0, dst_size: 0, src_time: None, dst_time: None };
        let mut a = AskInner { conflicts: vec![c("a"), c("b"), c("c")], answers: vec![None; 3], ..Default::default() };
        a.answer(Resolution::Skip);
        assert_eq!((a.current, a.done), (1, false));
        a.same_for_rest = true;
        a.answer(Resolution::Replace);
        assert!(a.done);
        assert_eq!(a.answers, [Some(Resolution::Skip), Some(Resolution::Replace), Some(Resolution::Replace)]);
        // The worker side returns them in order.
        let ask = Arc::new(Ask::default());
        let p = Arc::new(Progress::default());
        let (ask2, p2) = (ask.clone(), p.clone());
        let t = std::thread::spawn(move || ask2.ask(&[c("x"), c("y")], &p2, &|| {}));
        std::thread::sleep(Duration::from_millis(150));
        {
            let mut g = ask.inner.lock().unwrap();
            assert_eq!(g.conflicts.len(), 2);
            g.answer(Resolution::KeepBoth);
            g.answer(Resolution::Skip);
        }
        assert_eq!(t.join().unwrap(), Some(vec![Resolution::KeepBoth, Resolution::Skip]));
    }

    #[test]
    fn always_shows_when_asked_and_closes_after_conflicts_only_if_it_opened_by_itself() {
        let mut jobs = Jobs::default();
        assert_eq!(jobs.tick(true), ButtonState::Idle { failed: false });
        let p = Arc::new(Progress::default());
        p.set_phase(phase::CONFLICTS);
        jobs.add(JobKind::Copy, p.clone(), Arc::default(), &[PathBuf::from("a")], None);
        jobs.open_for_conflicts();
        assert!(jobs.open);
        p.set_phase(phase::RUNNING);
        jobs.tick(false);
        assert!(!jobs.open, "answered: closes again");
        p.set_phase(phase::CONFLICTS);
        jobs.toggle();
        p.set_phase(phase::RUNNING);
        jobs.tick(false);
        assert!(jobs.open, "opened by hand: stays");
    }

    #[test]
    fn keeps_the_last_five_finished() {
        let mut jobs = Jobs::default();
        let running = jobs.add(JobKind::Copy, Arc::new(Progress::default()), Arc::default(), &[], None);
        for _ in 0..8 {
            let id = jobs.add(JobKind::Copy, Arc::new(Progress::default()), Arc::default(), &[], None);
            jobs.finish(id, JobEnd { text: String::new(), cancelled: false, errors: vec![] });
        }
        assert_eq!(jobs.list.len(), 6);
        assert!(jobs.list.iter().any(|j| j.id == running && j.running()));
        assert_eq!(format_secs(83.0), "1 min 23 s");
    }
}
