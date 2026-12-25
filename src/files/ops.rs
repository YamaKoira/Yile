use super::naming::{fold, same_dir, unique_path};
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
    /// Overwrite, then delete.
    Shred,
    /// Merge a folder into one with the same name (rename onto an existing folder).
    Merge,
    /// Unpack whole archives. A lone item in one comes out as it is, several get a folder.
    Extract,
    /// The same, always into a folder of its own.
    ExtractToFolder,
    CompressZip,
    Compress7z,
}

impl OpKind {
    pub fn is_archive_op(self) -> bool {
        matches!(self, OpKind::Extract | OpKind::ExtractToFolder | OpKind::CompressZip | OpKind::Compress7z)
    }

    pub fn is_yile_trash_op(self) -> bool {
        matches!(self, OpKind::YileTrash | OpKind::TrashRestore | OpKind::TrashPurge | OpKind::Shred | OpKind::Merge)
    }
}

/// Runs one of the Yile-trash operations. Returns the paths it produced (where items ended up), and an error if
/// something failed: trashing and restoring carry on past a failed item, so both can come back.
pub fn run_trash_op(req: &OpRequest, progress: Option<&crate::progress::Progress>) -> (Vec<PathBuf>, Option<String>) {
    match req.kind {
        OpKind::YileTrash => crate::trash::move_to_trash_partly(&req.sources),
        OpKind::TrashRestore => crate::trash::restore(&req.sources),
        _ => match run_other(req, progress) {
            Ok(v) => (v, None),
            Err(e) => (Vec::new(), Some(e)),
        },
    }
}

fn run_other(req: &OpRequest, progress: Option<&crate::progress::Progress>) -> Result<Vec<PathBuf>, String> {
    match req.kind {
        OpKind::TrashPurge => crate::trash::purge(&req.sources).map(|_| Vec::new()),
        OpKind::Shred => crate::shred::shred_all(&req.sources, progress).map(|_| Vec::new()),
        OpKind::Merge => match (req.sources.first(), req.dest.as_ref()) {
            (Some(src), Some(dst)) => merge_dirs(src, dst).map(|_| Vec::new()).map_err(|e| e.to_string()),
            _ => Err("missing folders".into()),
        },
        _ => Err("not a trash operation".into()),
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
    /// Stopped with Cancel (what was already done stays).
    pub cancelled: bool,
    /// Copy engine: exactly where each top-level item went, (from, to). Undo uses this instead of guessing by name.
    pub moved: Option<Vec<(PathBuf, PathBuf)>>,
    /// Copy engine: the job in the jobs window, and every item that failed (with why).
    pub job: Option<u64>,
    pub errors: Vec<(PathBuf, String)>,
    /// Copy engine: what else to say ("2 skipped, 1 was already there").
    pub note: Option<String>,
    /// Copy engine: what Replace sent to Yile's trash, (where it was, where it is in the trash), for Ctrl+Z.
    pub replaced: Vec<(PathBuf, PathBuf)>,
    /// Copy engine, move: originals of identical files, now in Yile's trash (Ctrl+Z puts them back).
    pub trashed_originals: Vec<PathBuf>,
}

/// `dir` is `folder` or somewhere below it.
pub fn is_inside(dir: &Path, folder: &Path) -> bool {
    if fold(dir).starts_with(fold(folder)) {
        return true;
    }
    // The same place spelled another way (a link in the path).
    matches!((fs::canonicalize(dir), fs::canonicalize(folder)), (Ok(d), Ok(f)) if d.starts_with(&f))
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
    // Links are copied as links: following them would copy what they point to, endlessly if that's a folder above.
    #[cfg(unix)]
    if fs::symlink_metadata(src)?.file_type().is_symlink() {
        return std::os::unix::fs::symlink(fs::read_link(src)?, dst);
    }
    let md = fs::metadata(src)?;
    if md.is_dir() {
        fs::create_dir(dst)?;
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            copy_recursive(&entry.path(), &dst.join(entry.file_name()))?;
        }
        crate::platform::set_folder_like(dst, &md);
        Ok(())
    } else if is_special(&md.file_type()) {
        Err(io::Error::other(format!("{} isn't a normal file (a pipe, socket or device)", src.display())))
    } else {
        fs::copy(src, dst)?;
        // (Windows' own copy keeps the date; Linux' doesn't.)
        #[cfg(unix)]
        if let (Ok(t), Ok(f)) = (md.modified(), fs::File::open(dst)) {
            let _ = f.set_times(fs::FileTimes::new().set_modified(t));
        }
        Ok(())
    }
}

/// The rename failed only because source and destination are on different drives.
pub fn crosses_devices(e: &io::Error) -> bool {
    const EXDEV: i32 = 18; // Linux
    const ERROR_NOT_SAME_DEVICE: i32 = 17; // Windows
    e.kind() == io::ErrorKind::CrossesDevices || e.raw_os_error() == Some(if cfg!(windows) { ERROR_NOT_SAME_DEVICE } else { EXDEV })
}

/// A rename that also works between drives: everything is copied first, and the original only goes once the copy is
/// complete. A copy that fails leaves nothing behind.
pub fn rename_or_copy(src: &Path, dst: &Path) -> io::Result<()> {
    match fs::rename(src, dst) {
        Err(e) if crosses_devices(&e) => {}
        r => return r,
    }
    if let Err(e) = copy_recursive(src, dst) {
        let _ = remove_any(dst);
        return Err(e);
    }
    remove_any(src).map_err(|e| io::Error::new(e.kind(), format!("it was copied, but the original couldn't be removed ({e})")))
}

pub fn move_item(src: &Path, dest_dir: &Path) -> io::Result<PathBuf> {
    if src.parent().is_some_and(|p| same_dir(p, dest_dir)) {
        return Ok(src.to_path_buf());
    }
    let name = src.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "item has no name"))?;
    let is_dir = src.is_dir();
    if is_dir && is_inside(dest_dir, src) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "A folder can't be moved into itself."));
    }
    let target = unique_path(dest_dir, &name.to_string_lossy(), is_dir);
    // Only another drive is a reason to copy: anything else (in use, no permission) would leave two of it.
    rename_or_copy(src, &target)?;
    Ok(target)
}

/// Moves everything from `src` into `dst` and removes `src`. Where both have a folder of the same name the folders are
/// merged too; where both have a file of the same name the incoming one is kept under a free name ("name (2)").
pub fn merge_dirs(src: &Path, dst: &Path) -> io::Result<()> {
    // A folder merged into itself ("Photos" and "photos" are one folder on Windows) would only rename everything in it.
    if same_dir(src, dst) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "That's the same folder."));
    }
    // A link to a folder is moved as the link it is, never emptied into the other folder.
    let real_dir = |p: &Path| fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink());
    // Listed first, moved after: entries that appear under a new name meanwhile aren't gone through again.
    let entries: Vec<_> = fs::read_dir(src)?.collect::<io::Result<_>>()?;
    for entry in entries {
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if fs::symlink_metadata(&to).is_err() {
            fs::rename(&from, &to)?;
        } else if real_dir(&from) && real_dir(&to) {
            merge_dirs(&from, &to)?;
        } else {
            let alt = unique_path(dst, &entry.file_name().to_string_lossy(), from.is_dir());
            fs::rename(&from, &alt)?;
        }
    }
    fs::remove_dir(src)
}

/// Takes "read-only" off. On Linux only for the owner: the standard library's way would let everyone write to it.
pub fn make_writable(path: &Path) -> io::Result<()> {
    let mut p = fs::metadata(path)?.permissions();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if p.mode() & 0o200 != 0 {
            return Ok(());
        }
        p.set_mode(p.mode() | 0o200);
    }
    #[cfg(not(unix))]
    {
        if !p.readonly() {
            return Ok(());
        }
        #[allow(clippy::permissions_set_readonly_false)]
        p.set_readonly(false);
    }
    fs::set_permissions(path, p)
}

/// Linux: pipes, sockets and devices. They hold no data to copy, and just opening a pipe waits forever.
pub fn is_special(ft: &fs::FileType) -> bool {
    !ft.is_file() && !ft.is_dir() && !ft.is_symlink()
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
            (OpKind::Restore | OpKind::YileTrash | OpKind::TrashRestore | OpKind::TrashPurge | OpKind::Shred | OpKind::Merge, _) => return Err("Restoring from the Recycle Bin is only available on Windows.".into()),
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
    fn merges_folders_recursively_without_losing_files() {
        let root = temp("merge");
        fs::create_dir_all(root.join("a/sub")).unwrap();
        fs::create_dir_all(root.join("b/sub")).unwrap();
        fs::write(root.join("a/only_a.txt"), b"a").unwrap();
        fs::write(root.join("a/same.txt"), b"from a").unwrap();
        fs::write(root.join("a/sub/deep.txt"), b"deep").unwrap();
        fs::write(root.join("b/same.txt"), b"from b").unwrap();
        fs::write(root.join("b/sub/other.txt"), b"o").unwrap();
        merge_dirs(&root.join("a"), &root.join("b")).unwrap();
        assert!(!root.join("a").exists());
        assert_eq!(fs::read(root.join("b/same.txt")).unwrap(), b"from b");
        assert_eq!(fs::read(root.join("b/same (2).txt")).unwrap(), b"from a");
        assert!(root.join("b/only_a.txt").exists() && root.join("b/sub/deep.txt").exists() && root.join("b/sub/other.txt").exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn links_are_never_followed() {
        use std::os::unix::fs::symlink;
        let root = temp("links");
        fs::create_dir_all(root.join("a")).unwrap();
        fs::create_dir_all(root.join("b/link")).unwrap();
        fs::create_dir_all(root.join("elsewhere")).unwrap();
        fs::write(root.join("elsewhere/precious.txt"), b"p").unwrap();
        // Merging: b already has a folder where a has a link to somewhere else. The somewhere else stays as it is.
        symlink(root.join("elsewhere"), root.join("a/link")).unwrap();
        merge_dirs(&root.join("a"), &root.join("b")).unwrap();
        assert!(root.join("elsewhere/precious.txt").exists());
        assert!(fs::symlink_metadata(root.join("b/link (2)")).unwrap().file_type().is_symlink());
        // Merging a folder into itself changes nothing.
        fs::write(root.join("b/x.txt"), b"x").unwrap();
        assert!(merge_dirs(&root.join("b"), &root.join("b")).is_err());
        assert!(root.join("b/x.txt").exists() && !root.join("b/x (2).txt").exists());
        // Copying a folder with a link to itself inside ends.
        fs::create_dir_all(root.join("loop")).unwrap();
        symlink(root.join("loop"), root.join("loop/self")).unwrap();
        let copy = copy_item(&root.join("loop"), &root.join("b")).unwrap();
        assert!(fs::symlink_metadata(copy.join("self")).unwrap().file_type().is_symlink());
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
