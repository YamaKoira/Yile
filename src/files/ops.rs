use super::naming::unique_path;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpKind {
    Copy,
    Move,
    /// Recycle Bin.
    Trash,
    /// Permanent delete.
    Delete,
    /// Put items back from the Recycle Bin (used by undo).
    Restore,
    /// Move into Yile's own trash.
    YileTrash,
    /// Put items back from Yile's trash.
    TrashRestore,
    /// Delete items from Yile's trash for good.
    TrashPurge,
}

impl OpKind {
    pub fn is_yile_trash_op(self) -> bool {
        matches!(self, OpKind::YileTrash | OpKind::TrashRestore | OpKind::TrashPurge)
    }
}

/// Runs one of the Yile-trash operations; returns the paths it produced (where items ended up).
pub fn run_trash_op(req: &OpRequest) -> Result<Vec<PathBuf>, String> {
    match req.kind {
        OpKind::YileTrash => crate::trash::move_to_trash(&req.sources),
        OpKind::TrashRestore => crate::trash::restore(&req.sources),
        OpKind::TrashPurge => crate::trash::purge(&req.sources).map(|_| Vec::new()),
        _ => Err("not a trash operation".into()),
    }
}

impl OpKind {
    pub fn verb(self) -> &'static str {
        match self {
            OpKind::Copy => "Copied",
            OpKind::Move => "Moved",
            OpKind::Trash => "Moved to the Recycle Bin:",
            OpKind::Delete => "Deleted",
            OpKind::Restore | OpKind::TrashRestore => "Restored",
            OpKind::YileTrash => "Moved to trash",
            OpKind::TrashPurge => "Deleted",
        }
    }
}

#[derive(Clone, Debug)]
pub struct OpRequest {
    pub kind: OpKind,
    pub sources: Vec<PathBuf>,
    pub dest: Option<PathBuf>,
    /// Whether a successful run should be recorded for Ctrl+Z.
    pub record: bool,
}

pub struct OpResult {
    pub request: OpRequest,
    pub error: Option<String>,
    /// New entries that appeared in the destination (copies), so undo knows exactly what to remove.
    pub created: Vec<PathBuf>,
}

fn is_inside(dir: &Path, folder: &Path) -> bool {
    dir.starts_with(folder)
}

pub fn copy_item(src: &Path, dest_dir: &Path) -> io::Result<PathBuf> {
    let name = src.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "item has no name"))?;
    let is_dir = src.is_dir();
    if is_dir && is_inside(dest_dir, src) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "A folder can't be copied into itself."));
    }
    let target = unique_path(dest_dir, &name.to_string_lossy(), is_dir);
    copy_recursive(src, &target)?;
    Ok(target)
}

fn copy_recursive(src: &Path, dst: &Path) -> io::Result<()> {
    if src.is_dir() {
        fs::create_dir(dst)?;
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            copy_recursive(&entry.path(), &dst.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        fs::copy(src, dst).map(|_| ())
    }
}

pub fn move_item(src: &Path, dest_dir: &Path) -> io::Result<PathBuf> {
    if src.parent() == Some(dest_dir) {
        return Ok(src.to_path_buf());
    }
    let name = src.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "item has no name"))?;
    let is_dir = src.is_dir();
    if is_dir && is_inside(dest_dir, src) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "A folder can't be moved into itself."));
    }
    let target = unique_path(dest_dir, &name.to_string_lossy(), is_dir);
    if fs::rename(src, &target).is_ok() {
        return Ok(target);
    }
    copy_recursive(src, &target)?;
    remove_any(src)?;
    Ok(target)
}

pub fn remove_any(path: &Path) -> io::Result<()> {
    let md = fs::symlink_metadata(path)?;
    if md.is_dir() {
        fs::remove_dir_all(path)
    } else if md.file_type().is_symlink() {
        fs::remove_file(path).or_else(|_| fs::remove_dir(path))
    } else {
        fs::remove_file(path)
    }
}

/// Plain `std::fs` implementation. Windows uses the Shell's IFileOperation instead (progress UI, conflict dialogs,
/// Recycle Bin); this one backs other platforms and the tests.
pub fn run_portable(req: &OpRequest) -> Result<(), String> {
    let mut first_error: Option<String> = None;
    for src in &req.sources {
        let result = match (req.kind, req.dest.as_deref()) {
            (OpKind::Copy, Some(d)) => copy_item(src, d).map(|_| ()),
            (OpKind::Move, Some(d)) => move_item(src, d).map(|_| ()),
            (OpKind::Delete, _) => remove_any(src),
            (OpKind::Restore | OpKind::YileTrash | OpKind::TrashRestore | OpKind::TrashPurge, _) => return Err("Restoring from the Recycle Bin is only available on Windows.".into()),
            (OpKind::Trash, _) => {
                return Err("The Recycle Bin isn't available on this platform. Use Shift+Delete to delete permanently.".into())
            }
            _ => Err(io::Error::new(io::ErrorKind::InvalidInput, "missing destination")),
        };
        if let Err(e) = result {
            first_error.get_or_insert(format!("{}: {e}", src.display()));
        }
    }
    match first_error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("yile-ops-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn copies_folders_recursively_and_never_overwrites() {
        let root = temp("copy");
        fs::create_dir_all(root.join("src/inner")).unwrap();
        fs::write(root.join("src/inner/f.txt"), b"data").unwrap();
        fs::create_dir_all(root.join("dst")).unwrap();
        let a = copy_item(&root.join("src"), &root.join("dst")).unwrap();
        let b = copy_item(&root.join("src"), &root.join("dst")).unwrap();
        assert_eq!(a, root.join("dst/src"));
        assert_eq!(b, root.join("dst/src (2)"));
        assert_eq!(fs::read(b.join("inner/f.txt")).unwrap(), b"data");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn refuses_to_copy_into_itself() {
        let root = temp("self");
        fs::create_dir_all(root.join("a/b")).unwrap();
        assert!(copy_item(&root.join("a"), &root.join("a/b")).is_err());
        assert!(move_item(&root.join("a"), &root.join("a/b")).is_err());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn moves_and_deletes() {
        let root = temp("move");
        fs::create_dir_all(root.join("dst")).unwrap();
        fs::write(root.join("x.txt"), b"1").unwrap();
        let moved = move_item(&root.join("x.txt"), &root.join("dst")).unwrap();
        assert!(moved.exists() && !root.join("x.txt").exists());
        let req = OpRequest { kind: OpKind::Delete, sources: vec![moved.clone()], dest: None, record: true };
        run_portable(&req).unwrap();
        assert!(!moved.exists());
        fs::remove_dir_all(&root).unwrap();
    }
}
