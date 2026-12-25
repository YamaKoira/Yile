//! Archives, the parts another program shows: Yile's own way with them (opening, unpacking, packing) is in `archfs` and
//! `sevenzip`. On Windows, if 7-Zip is installed this adds the actions 7-Zip
//! puts in Explorer's menu (Windows 11 hides them under "Show more options"), driving `7zG.exe`, so the progress and
//! overwrite prompts are 7-Zip's own. On Linux the same actions go to KDE's Ark, the way Dolphin's do.

use crate::files::naming::unique_path;
use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::Mutex,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum ArchiveAction {
    AddSevenZ,
    AddZip,
    AddDialog,
    ExtractHere,
    ExtractToFolder,
    ExtractDialog,
    Open,
}

#[derive(Clone, Debug)]
pub struct SevenZip {
    pub gui: PathBuf,
    pub fm: Option<PathBuf>,
    /// `gui` is KDE's Ark (Linux), not 7-Zip.
    pub ark: bool,
}

/// The archive submenu's title.
pub fn menu_title(z: &SevenZip) -> &'static str {
    if z.ark { "Archive" } else { "7-Zip" }
}

static FOUND: Mutex<Option<Option<SevenZip>>> = Mutex::new(None);

/// Re-detects 7-Zip; `custom` is an optional folder or exe chosen in Settings.
pub fn configure(custom: &str) {
    *FOUND.lock().unwrap() = Some(find(custom));
    *CLI.lock().unwrap() = find_cli(custom);
}

static CLI: Mutex<Option<PathBuf>> = Mutex::new(None);

/// 7-Zip's command line program, which does the work behind Yile's own archive actions.
pub fn cli() -> Option<PathBuf> {
    CLI.lock().unwrap().clone()
}

#[cfg(windows)]
fn find_cli(custom: &str) -> Option<PathBuf> {
    seven_zip_dirs(custom).into_iter().map(|d| d.join("7z.exe")).find(|p| p.is_file())
}

#[cfg(not(windows))]
fn find_cli(_custom: &str) -> Option<PathBuf> {
    let dirs: Vec<PathBuf> = std::env::split_paths(&std::env::var_os("PATH")?).collect();
    ["7z", "7zz", "7za"].iter().find_map(|n| dirs.iter().map(|d| d.join(n)).find(|p| p.is_file()))
}

pub fn available() -> Option<SevenZip> {
    let mut g = FOUND.lock().unwrap();
    if g.is_none() {
        *g = Some(find(""));
    }
    g.clone().flatten()
}

#[cfg(not(windows))]
fn find(custom: &str) -> Option<SevenZip> {
    let custom = custom.trim().trim_matches('"');
    let candidates = std::iter::once(PathBuf::from(custom))
        .filter(|p| !custom.is_empty() && p.is_file())
        .chain(std::env::var_os("PATH").into_iter().flat_map(|p| std::env::split_paths(&p).map(|d| d.join("ark")).collect::<Vec<_>>()));
    candidates.into_iter().find(|p| p.is_file()).map(|gui| SevenZip { gui, fm: None, ark: true })
}

#[cfg(windows)]
fn seven_zip_dirs(custom: &str) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let custom = custom.trim().trim_matches('"');
    if !custom.is_empty() {
        let p = PathBuf::from(custom);
        dirs.push(if p.is_file() { p.parent().map(Path::to_path_buf).unwrap_or(p) } else { p });
    }
    for var in ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"] {
        if let Some(v) = std::env::var_os(var) {
            dirs.push(PathBuf::from(v).join("7-Zip"));
        }
    }
    dirs
}

#[cfg(windows)]
fn find(custom: &str) -> Option<SevenZip> {
    seven_zip_dirs(custom).into_iter().find(|d| d.join("7zG.exe").is_file()).map(|d| SevenZip { gui: d.join("7zG.exe"), fm: Some(d.join("7zFM.exe")).filter(|f| f.is_file()), ark: false })
}

pub fn is_archive(ext: &str) -> bool {
    matches!(ext, "7z" | "zip" | "rar" | "tar" | "gz" | "tgz" | "bz2" | "tbz2" | "xz" | "txz" | "zst" | "tzst" | "iso" | "cab" | "wim" | "lzh" | "arj" | "cpio" | "rpm" | "deb" | "vhd" | "vhdx" | "jar" | "apk")
}

/// "photos.7z" for one item, otherwise the parent folder's name.
pub fn default_stem(paths: &[PathBuf]) -> String {
    let one = if paths.len() == 1 { paths[0].file_stem().or_else(|| paths[0].file_name()) } else { paths.first().and_then(|p| p.parent()).and_then(|p| p.file_name()) };
    one.map(|n| n.to_string_lossy().into_owned()).filter(|s| !s.is_empty()).unwrap_or_else(|| "Archive".into())
}

/// Folder name to extract an archive into ("a.tar.gz" -> "a").
pub fn extract_folder_name(archive: &Path) -> String {
    let stem = archive.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Extracted".into());
    stem.strip_suffix(".tar").map(str::to_owned).unwrap_or(stem)
}

pub fn run(z: &SevenZip, action: ArchiveAction, paths: &[PathBuf]) -> Result<(), String> {
    if z.ark {
        return run_ark(z, action, paths);
    }
    let first = paths.first().ok_or("Nothing is selected.")?;
    let parent = first.parent().map(Path::to_path_buf).unwrap_or_default();
    let spawn = |cmd: &mut Command| cmd.current_dir(&parent).spawn().map(|_| ()).map_err(|e| format!("Couldn't start 7-Zip: {e}"));
    match action {
        ArchiveAction::Open => {
            let fm = z.fm.as_ref().ok_or("7zFM.exe wasn't found.")?;
            spawn(Command::new(fm).arg(first))
        }
        ArchiveAction::AddSevenZ | ArchiveAction::AddZip | ArchiveAction::AddDialog => {
            let (ext, kind) = if action == ArchiveAction::AddZip { ("zip", "-tzip") } else { ("7z", "-t7z") };
            let archive = unique_path(&parent, &format!("{}.{ext}", default_stem(paths)), false);
            let mut cmd = Command::new(&z.gui);
            cmd.arg("a").arg(kind);
            if action == ArchiveAction::AddDialog {
                cmd.arg("-ad");
            }
            cmd.arg(&archive).args(paths);
            spawn(&mut cmd)
        }
        ArchiveAction::ExtractHere | ArchiveAction::ExtractToFolder | ArchiveAction::ExtractDialog => {
            for p in paths {
                let dir = p.parent().map(Path::to_path_buf).unwrap_or_default();
                let mut cmd = Command::new(&z.gui);
                cmd.arg("x");
                match action {
                    ArchiveAction::ExtractHere => {
                        cmd.arg(format!("-o{}", dir.display()));
                    }
                    ArchiveAction::ExtractToFolder => {
                        cmd.arg(format!("-o{}", unique_path(&dir, &extract_folder_name(p), true).display()));
                    }
                    _ => {
                        cmd.arg("-ad");
                    }
                }
                cmd.arg(p);
                cmd.current_dir(&dir).spawn().map_err(|e| format!("Couldn't start 7-Zip: {e}"))?;
            }
            Ok(())
        }
    }
}

/// Ark's command line (the same calls Dolphin's Compress / Extract menus make).
fn run_ark(z: &SevenZip, action: ArchiveAction, paths: &[PathBuf]) -> Result<(), String> {
    let first = paths.first().ok_or("Nothing is selected.")?;
    let parent = first.parent().map(Path::to_path_buf).unwrap_or_default();
    let spawn = |cmd: &mut Command| cmd.current_dir(&parent).spawn().map(|_| ()).map_err(|e| format!("Couldn't start Ark: {e}"));
    match action {
        ArchiveAction::Open => spawn(Command::new(&z.gui).arg(first)),
        ArchiveAction::AddDialog => spawn(Command::new(&z.gui).arg("--changetofirstpath").arg("--add").args(paths)),
        ArchiveAction::AddSevenZ | ArchiveAction::AddZip => {
            let ext = if action == ArchiveAction::AddZip { "zip" } else { "7z" };
            let archive = unique_path(&parent, &format!("{}.{ext}", default_stem(paths)), false);
            spawn(Command::new(&z.gui).arg("--changetofirstpath").arg("--add-to").arg(&archive).args(paths))
        }
        ArchiveAction::ExtractHere | ArchiveAction::ExtractToFolder | ArchiveAction::ExtractDialog => {
            for p in paths {
                let dir = p.parent().map(Path::to_path_buf).unwrap_or_default();
                let mut cmd = Command::new(&z.gui);
                cmd.arg("--batch");
                match action {
                    ArchiveAction::ExtractHere => {
                        cmd.arg("--destination").arg(&dir);
                    }
                    ArchiveAction::ExtractToFolder => {
                        let target = unique_path(&dir, &extract_folder_name(p), true);
                        std::fs::create_dir_all(&target).map_err(|e| format!("Couldn't create {}: {e}", target.display()))?;
                        cmd.arg("--destination").arg(&target);
                    }
                    _ => {
                        cmd.arg("--dialog");
                    }
                }
                cmd.arg(p);
                cmd.current_dir(&dir).spawn().map_err(|e| format!("Couldn't start Ark: {e}"))?;
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(default_stem(&[PathBuf::from("/a/b/photo.png")]), "photo");
        assert_eq!(default_stem(&[PathBuf::from("/a/b/x"), PathBuf::from("/a/b/y")]), "b");
        assert_eq!(extract_folder_name(Path::new("/q/data.tar.gz")), "data");
        assert_eq!(extract_folder_name(Path::new("/q/data.zip")), "data");
        assert!(is_archive("7z") && !is_archive("txt"));
    }
}
