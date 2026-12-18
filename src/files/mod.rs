pub mod batch;
pub mod engine;
pub mod naming;
pub mod ops;
pub mod scan;
pub mod watch;

use std::{cmp::Ordering, path::Path};

/// Lists the sub-folders of `dir` (for breadcrumb drop-downs). Capped so it can never stall the UI.
pub fn list_subdirs(dir: &Path, limit: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for item in rd.flatten().take(20_000) {
            let Ok(ft) = item.file_type() else { continue };
            let is_dir = ft.is_dir() || (ft.is_symlink() && item.path().is_dir());
            if !is_dir {
                continue;
            }
            let name = item.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name.starts_with('$') {
                continue;
            }
            out.push(name);
        }
    }
    out.sort_by(|a, b| -> Ordering { crate::model::sort::natural_cmp(&a.to_lowercase(), &b.to_lowercase()) });
    out.truncate(limit);
    out
}
