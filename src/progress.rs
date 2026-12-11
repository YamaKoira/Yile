use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Mutex,
};

/// Shared between a long-running worker and the status bar.
#[derive(Default)]
pub struct Progress {
    pub label: Mutex<String>,
    pub done: AtomicU64,
    pub total: AtomicU64,
    pub cancel: AtomicBool,
    /// Set by the worker when it has finished (successfully or not).
    pub finished: AtomicBool,
}

impl Progress {
    pub fn new(label: &str) -> Self {
        Self { label: Mutex::new(label.to_owned()), ..Default::default() }
    }

    #[allow(dead_code)]
    pub fn fraction(&self) -> f32 {
        let total = self.total.load(Ordering::Relaxed);
        if total == 0 {
            0.0
        } else {
            (self.done.load(Ordering::Relaxed) as f32 / total as f32).clamp(0.0, 1.0)
        }
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

/// Several jobs of the same kind (shreds) shown as one: "Shredding (2) 37%", where 37 % is the combined progress.
pub fn combined(jobs: &[std::sync::Arc<Progress>]) -> Option<(String, f32)> {
    let first = jobs.first()?;
    let label = first.label.lock().unwrap().clone();
    let (done, total) = jobs.iter().fold((0u64, 0u64), |(d, t), p| (d + p.done.load(Ordering::Relaxed), t + p.total.load(Ordering::Relaxed)));
    let fraction = if total == 0 { 0.0 } else { (done as f32 / total as f32).clamp(0.0, 1.0) };
    let label = if jobs.len() > 1 { format!("{label} ({})", jobs.len()) } else { label };
    Some((label, fraction))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn combined_progress() {
        let a = Arc::new(Progress::new("Shredding"));
        a.done.store(50, Ordering::Relaxed);
        a.total.store(100, Ordering::Relaxed);
        assert_eq!(combined(&[a.clone()]), Some(("Shredding".to_owned(), 0.5)));
        let b = Arc::new(Progress::new("Shredding"));
        b.total.store(300, Ordering::Relaxed);
        let (label, f) = combined(&[a, b]).unwrap();
        assert_eq!(label, "Shredding (2)");
        assert!((f - 0.125).abs() < 1e-6);
        assert_eq!(combined(&[]), None);
    }
}
