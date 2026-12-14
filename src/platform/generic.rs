use super::{ClipFiles, DragOutcome, DriveInfo, ExtEvent, OpenWithApp};
use crate::files::ops::{run_portable, OpRequest};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

static CLIPBOARD: Mutex<Option<ClipFiles>> = Mutex::new(None);

pub fn list_drives() -> Vec<DriveInfo> {
    vec![DriveInfo { path: PathBuf::from("/"), label: "File system".into(), total: 0, free: 0, removable: false }]
}

pub fn is_network_path(_path: &Path) -> bool {
    false
}

pub fn open_path(path: &Path) -> Result<(), String> {
    std::process::Command::new("xdg-open").arg(path).spawn().map(|_| ()).map_err(|e| e.to_string())
}

pub fn open_with(_path: &Path) -> Result<(), String> {
    Err("Open with is only available on Windows.".into())
}

pub fn change_default_app(_path: &Path) -> Result<(), String> {
    Err("Changing the default app is only available on Windows.".into())
}

pub fn default_app_name(_ext: &str) -> Option<String> {
    None
}

pub fn show_properties(_hwnd: isize, _paths: &[PathBuf]) -> Result<(), String> {
    Err("The Properties dialog is only available on Windows.".into())
}

pub fn terminal_here(_dir: &Path) -> Result<(), String> {
    Err("Open terminal here is only available on Windows.".into())
}

pub fn run_file_op(req: &OpRequest, _hwnd: isize) -> Result<(), String> {
    run_portable(req)
}

pub fn clipboard_set(paths: &[PathBuf], cut: bool) -> Result<(), String> {
    *CLIPBOARD.lock().unwrap() = Some(ClipFiles { paths: paths.to_vec(), cut });
    Ok(())
}

pub fn clipboard_get() -> Option<ClipFiles> {
    CLIPBOARD.lock().unwrap().clone()
}

pub fn clipboard_clear() {
    *CLIPBOARD.lock().unwrap() = None;
}

pub fn native_menu(_hwnd: isize, _paths: &[PathBuf], _extended: bool) -> Result<(), String> {
    Err("The Windows shell menu is only available on Windows.".into())
}

pub fn native_drag(_hwnd: isize, _paths: &[PathBuf], _label: &str, _accent: [u8; 3]) -> Result<DragOutcome, String> {
    Err("Dragging out of the window is only available on Windows.".into())
}

pub fn native_drag_held(_paths: &[PathBuf], _label: &str, _accent: [u8; 3]) -> Result<DragOutcome, String> {
    Err("Dragging files into other programs is only available on Windows.".into())
}

pub fn left_button_down() -> bool {
    false
}

pub fn cursor_px() -> Option<(f32, f32)> {
    None
}

pub fn type_name(ext: &str, is_dir: bool) -> String {
    if is_dir {
        "File folder".into()
    } else if ext.is_empty() {
        "File".into()
    } else {
        format!("{} file", ext.to_uppercase())
    }
}

pub fn paste_key_edge() -> bool {
    false
}

pub fn install_fonts(_ctx: &eframe::egui::Context) {}

/// Windows only: how a right-click during a drag-out toggles copy / move.
pub fn set_drag_toggle(_mode: u8) {}

/// Windows only: make a dialog window an owned window of Yile's.
pub fn adopt_dialog(_title: &str) -> bool {
    true
}

pub fn window_hwnd(_frame: &eframe::Frame) -> isize {
    0
}

pub fn clipboard_has_files() -> bool {
    CLIPBOARD.lock().unwrap().is_some()
}

pub fn hide_path(_path: &Path) {}

/// Linux has no share modes to tell from: files are never "in use" there.
pub fn being_written(_path: &Path) -> bool {
    false
}

pub fn shell_thumbnail(_path: &Path, _px: u32) -> Option<image::RgbaImage> {
    None
}

pub fn open_with_apps(_ext: &str) -> Vec<OpenWithApp> {
    Vec::new()
}

pub fn open_with_app(_path: &Path, _app: &OpenWithApp) -> Result<(), String> {
    Err("Open with is only available on Windows.".into())
}

pub fn restore_from_trash(_paths: &[PathBuf]) -> Result<(), String> {
    Err("Restoring from the Recycle Bin is only available on Windows.".into())
}

pub fn ext_drag_install(_hwnd: isize, _wake: crate::files::scan::Wake) {}

pub fn ext_drag_take() -> Vec<ExtEvent> {
    Vec::new()
}

pub fn ext_drag_set_effect(_copy: bool) {}

pub fn ext_drag_set_launch(_on: bool) {}

/// Linux: egui's own Focus command does this (see app.rs, take_handed_over).
pub fn raise_window() {}

/// Windows shortcuts only; a symlink to a folder is already a folder here.
pub fn shortcut_folder(_path: &Path) -> Option<PathBuf> {
    None
}

/// Not known before the window exists here; "Start centered" then keeps the size as it is.
pub fn primary_work_area() -> Option<(f32, f32)> {
    None
}

/// Starts a program or script with `args`, from its own folder. Scripts without the executable bit go to their
/// interpreter.
pub fn launch_with(target: &Path, args: &[String]) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let exec = std::fs::metadata(target).is_ok_and(|m| m.permissions().mode() & 0o111 != 0);
    let ext = target.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let mut command = if exec {
        std::process::Command::new(target)
    } else {
        let interp = match ext.as_str() {
            "sh" => "sh",
            "bash" => "bash",
            "lua" => "lua",
            "py" => "python3",
            _ => return Err(format!("{} isn't executable.", target.display())),
        };
        let mut c = std::process::Command::new(interp);
        c.arg(target);
        c
    };
    if let Some(dir) = target.parent() {
        command.current_dir(dir);
    }
    command.args(args).spawn().map(|_| ()).map_err(|e| format!("Couldn't start {}: {e}", target.display()))
}

pub fn file_attrs(path: &Path) -> (bool, bool) {
    let ro = std::fs::metadata(path).map(|m| m.permissions().readonly()).unwrap_or(false);
    (ro, path.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')))
}

pub fn set_file_attrs(path: &Path, readonly: Option<bool>, _hidden: Option<bool>) -> Result<(), String> {
    if let Some(ro) = readonly {
        let mut p = std::fs::metadata(path).map_err(|e| e.to_string())?.permissions();
        p.set_readonly(ro);
        std::fs::set_permissions(path, p).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Development builds on Linux: asks zenity or kdialog, if one is installed. `Ok(None)` = cancelled.
pub fn pick_picture(title: &str, start_dir: Option<&Path>) -> Result<Option<PathBuf>, String> {
    let start = start_dir.map(|d| format!("{}/", d.display())).unwrap_or_default();
    let patterns: Vec<String> = crate::foldericons::PICTURE_EXTS.iter().map(|e| format!("*.{e}")).collect();
    let tries: [(&str, Vec<String>); 2] = [
        ("zenity", vec!["--file-selection".into(), format!("--title={title}"), format!("--filename={start}"), format!("--file-filter=Pictures | {}", patterns.join(" "))]),
        ("kdialog", vec!["--getopenfilename".into(), start.clone(), patterns.join(" "), "--title".into(), title.into()]),
    ];
    for (program, args) in tries {
        match std::process::Command::new(program).args(&args).output() {
            Ok(out) => {
                let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                return Ok((out.status.success() && !path.is_empty()).then(|| PathBuf::from(path)));
            }
            Err(_) => continue,
        }
    }
    Err("No file chooser found (install zenity or kdialog).".into())
}

/// Windows only: tells egui the left button came up after a drag out (see windows_impl.rs).
pub fn release_stuck_left_button(_hwnd: isize, _x: i32, _y: i32) {}
