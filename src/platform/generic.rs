use super::{ClipFiles, DragOutcome, DriveInfo, ExtEvent, OpenWithApp};
use crate::files::ops::{run_portable, OpRequest};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

static CLIPBOARD: Mutex<Option<ClipFiles>> = Mutex::new(None);

/// Windows only: the taskbar Jump List.
#[allow(dead_code)]
pub fn set_jump_list(_items: Vec<(String, PathBuf, bool)>) {}

/// Windows only (Linux unmounts instead).
#[allow(dead_code)]
pub fn eject_drive(_root: &Path) {}

/// Changes when a drive is plugged in, removed, mounted or unmounted: the kernel's own lists of partitions and mounts,
/// boiled down to a number. No drive is touched and no program is started for it.
pub fn drive_mask() -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    for list in ["/proc/partitions", "/proc/self/mountinfo"] {
        std::fs::read(list).unwrap_or_default().hash(&mut h);
    }
    h.finish()
}

/// (Free space and labels; drives coming and going are noticed through `drive_mask`.)
pub const DRIVES_REFRESH: std::time::Duration = std::time::Duration::from_secs(30);

/// Linux: the drives (partitions) lsblk knows: mounted ones where they're mounted ("/" is "Root"), and ones that
/// aren't mounted yet (`mounted: false`; Yile can mount them with udisksctl). System mounts (/boot, swap...) are left
/// out.
pub fn list_drives() -> Vec<DriveInfo> {
    let mut out = super::linux::drives();
    if !out.iter().any(|d| d.mounted && d.path == Path::new("/")) {
        out.insert(0, DriveInfo { path: PathBuf::from("/"), label: "Root".into(), total: 0, free: 0, removable: false, device: String::new(), mounted: true });
    }
    for d in out.iter_mut().filter(|d| d.mounted) {
        if let Some((total, free)) = super::linux::space(&d.path) {
            d.total = total;
            d.free = free;
        }
    }
    out
}

/// Linux: mounts a drive (udisksctl; Plasma asks for the password if it needs one). The result arrives through
/// `take_mount_result`.
pub fn mount_drive(device: &str, wake: crate::files::scan::Wake) {
    super::linux::mount(device, true, wake);
}

/// Linux: unmounts a drive (udisksctl).
pub fn unmount_drive(device: &str, wake: crate::files::scan::Wake) {
    super::linux::mount(device, false, wake);
}

/// Where the last mount went (or why it failed); unmounts give an empty path.
pub fn take_mount_result() -> Option<Result<PathBuf, String>> {
    super::linux::take_mount_result()
}

pub fn is_network_path(_path: &Path) -> bool {
    false
}

pub fn open_path(path: &Path) -> Result<(), String> {
    super::linux::spawn_detached(std::process::Command::new("xdg-open").arg(path)).map_err(|e| format!("Couldn't run xdg-open ({e}). Install xdg-utils."))
}

/// Windows only: errors from the Open with windows, which run on their own threads there.
pub fn take_background_error() -> Option<String> {
    None
}

/// Opens files like `path` with `app` from now on (~/.config/mimeapps.list, which every desktop reads).
pub fn set_default_app(path: &Path, app: &OpenWithApp) -> Result<(), String> {
    super::linux::set_default_app(path, app)
}

/// Linux has no system "choose an app" dialog to call: the menu lists every app instead (`all_apps`).
pub fn open_with(_path: &Path) -> Result<(), String> {
    Err("Pick the app from Open with > All apps.".into())
}

/// Every app that can open files, by name (Linux: from the .desktop files).
pub fn all_apps() -> Vec<OpenWithApp> {
    super::linux::all_apps()
}

pub fn change_default_app(_path: &Path) -> Result<(), String> {
    Err("Right-click the file and pick Open with > Always open with.".into())
}

pub fn default_app_name(ext: &str) -> Option<String> {
    super::linux::apps_for_ext(ext).into_iter().next().map(|a| a.name)
}

pub fn show_properties(_hwnd: isize, _paths: &[PathBuf]) -> Result<(), String> {
    Err("The Properties dialog is only available on Windows.".into())
}

/// Konsole, or $TERMINAL, or the first terminal found, started in `dir`.
pub fn terminal_here(dir: &Path) -> Result<(), String> {
    super::linux::terminal_here(dir)
}

pub fn run_file_op(req: &OpRequest, _hwnd: isize) -> Result<(), String> {
    run_portable(req)
}

/// Copy / cut files: on Wayland onto the real clipboard (Dolphin and others can paste them, and the other way round);
/// elsewhere only within Yile.
pub fn clipboard_set(paths: &[PathBuf], cut: bool) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    if crate::wl_dnd::active() {
        crate::wl_dnd::set_clipboard_files(paths, cut);
        return Ok(());
    }
    *CLIPBOARD.lock().unwrap() = Some(ClipFiles { paths: paths.to_vec(), cut });
    Ok(())
}

pub fn clipboard_get() -> Option<ClipFiles> {
    #[cfg(target_os = "linux")]
    if crate::wl_dnd::active() {
        return crate::wl_dnd::clipboard_files().map(|(paths, cut)| ClipFiles { paths, cut });
    }
    CLIPBOARD.lock().unwrap().clone()
}

pub fn clipboard_clear() {
    #[cfg(target_os = "linux")]
    if crate::wl_dnd::active() {
        crate::wl_dnd::clear_clipboard();
        return;
    }
    *CLIPBOARD.lock().unwrap() = None;
}

pub fn native_menu(_hwnd: isize, _paths: &[PathBuf], _extended: bool) -> Result<(), String> {
    Err("The Windows shell menu is only available on Windows.".into())
}

/// Wayland: starts a real drag of `paths` (Dolphin, browsers, chat apps... can take the drop) and returns at once;
/// the file watcher shows whatever the drop changed. (`Cancelled` here only means "nothing to do now".)
/// `flipped`: you right-clicked on the way out, so it's a copy wherever it lands (see `wl_dnd::start_drag`).
pub fn native_drag(_hwnd: isize, paths: &[PathBuf], _label: &str, accent: [u8; 3], flipped: bool) -> Result<DragOutcome, String> {
    #[cfg(target_os = "linux")]
    {
        let icon = crate::wl_dnd::file_card_icon(paths.len(), accent, flipped);
        crate::wl_dnd::start_drag(paths, Some(&icon), flipped).map(|_| DragOutcome::Cancelled)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (paths, accent, flipped);
        Err("Dragging out of the window isn't available here.".into())
    }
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

/// egui's own fonts have no Chinese, Japanese or Korean: add the system's CJK fonts (Noto Sans CJK and the like)
/// behind them, lined up on the same baseline.
pub fn install_fonts(ctx: &eframe::egui::Context) {
    super::linux::install_fonts(ctx);
}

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
    #[cfg(target_os = "linux")]
    if crate::wl_dnd::active() {
        return crate::wl_dnd::clipboard_has_files();
    }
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

/// The apps registered for this kind of file (the default first), from the .desktop files and mimeapps.list.
pub fn open_with_apps(ext: &str) -> Vec<OpenWithApp> {
    super::linux::apps_for_ext(ext)
}

pub fn open_with_app(path: &Path, app: &OpenWithApp) -> Result<(), String> {
    super::linux::launch_app(&app.id, path)
}

#[allow(dead_code)] // Windows-only path; kept so the platform functions match
pub fn restore_from_trash(_paths: &[PathBuf]) -> Result<(), String> {
    Err("Restoring from the Recycle Bin is only available on Windows.".into())
}

pub fn ext_drag_install(_hwnd: isize, _wake: crate::files::scan::Wake) {}

/// Wayland: files and links dragged over Yile from other apps (wl_dnd.rs).
pub fn ext_drag_take() -> Vec<ExtEvent> {
    #[cfg(target_os = "linux")]
    {
        use super::ExtDragInfo;
        let scale = f32::from_bits(NATIVE_PPP.load(std::sync::atomic::Ordering::Relaxed)).max(0.5);
        // Ctrl / Shift can't be seen during a Wayland drag, but the compositor's choice of action says which was held.
        let info = |pos: (f32, f32), files: Vec<PathBuf>, url: bool, forced: Option<crate::wl_dnd::DragAction>| ExtDragInfo {
            paths: files,
            client_px: (pos.0 * scale, pos.1 * scale),
            ctrl: forced == Some(crate::wl_dnd::DragAction::Copy),
            shift: forced == Some(crate::wl_dnd::DragAction::Move),
            is_url: url,
            staged: false,
            referer: None,
        };
        crate::wl_dnd::take_drop_events()
            .into_iter()
            .map(|e| match e {
                crate::wl_dnd::DropEvent::Hover { pos, files, urls, forced } => {
                    let url = files.is_empty() && !urls.is_empty();
                    ExtEvent::Hover(info(pos, files, url, forced))
                }
                crate::wl_dnd::DropEvent::Leave => ExtEvent::Left,
                crate::wl_dnd::DropEvent::Drop { pos, files, urls, forced } => match urls.into_iter().next() {
                    Some(url) if files.is_empty() => ExtEvent::DroppedUrl(info(pos, Vec::new(), true, forced), url),
                    _ => ExtEvent::Dropped(info(pos, files, false, forced)),
                },
            })
            .collect()
    }
    #[cfg(not(target_os = "linux"))]
    Vec::new()
}

/// The window's own scale (physical pixels per logical one), for turning Wayland's positions into client pixels.
static NATIVE_PPP: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3F80_0000);

pub fn set_native_ppp(ppp: f32) {
    NATIVE_PPP.store(ppp.to_bits(), std::sync::atomic::Ordering::Relaxed);
}

/// Wayland: what a drop here would do on its own, so a different answer from the compositor means Ctrl / Shift.
pub fn ext_drag_set_effect(copy: bool) {
    #[cfg(target_os = "linux")]
    crate::wl_dnd::set_drop_preference(if copy { crate::wl_dnd::DragAction::Copy } else { crate::wl_dnd::DragAction::Move });
    #[cfg(not(target_os = "linux"))]
    let _ = copy;
}

pub fn ext_drag_set_launch(_on: bool) {}

/// Wayland: a window can't bring itself to the front, so on Plasma KWin is asked to. (Elsewhere egui's own Focus
/// command does what the desktop allows.)
pub fn raise_window() {
    #[cfg(target_os = "linux")]
    crate::tile::kwin_raise("yile");
}

/// Windows shortcuts only; a symlink to a folder is already a folder here.
pub fn shortcut_folder(_path: &Path) -> Option<PathBuf> {
    None
}

/// Where a symbolic link points (absolute).
pub fn shortcut_target(path: &Path) -> Option<PathBuf> {
    let target = std::fs::read_link(path).ok()?;
    Some(if target.is_absolute() { target } else { path.parent()?.join(target) })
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
    super::linux::spawn_detached(command.args(args)).map_err(|e| format!("Couldn't start {}: {e}", target.display()))
}

pub fn file_attrs(path: &Path) -> (bool, bool) {
    let ro = std::fs::metadata(path).map(|m| m.permissions().readonly()).unwrap_or(false);
    (ro, path.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')))
}

pub fn set_file_attrs(path: &Path, readonly: Option<bool>, _hidden: Option<bool>) -> Result<(), String> {
    match readonly {
        Some(true) => {
            let mut p = std::fs::metadata(path).map_err(|e| e.to_string())?.permissions();
            p.set_readonly(true);
            std::fs::set_permissions(path, p).map_err(|e| e.to_string())
        }
        Some(false) => crate::files::ops::make_writable(path).map_err(|e| e.to_string()),
        None => Ok(()),
    }
}

/// How many names (hard links) a file has.
pub fn hard_links(path: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(path).map(|m| m.nlink()).unwrap_or(1)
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

/// Free space on the drive holding `path`.
pub fn free_space(path: &Path) -> Option<u64> {
    super::linux::space(path).map(|(_, free)| free)
}

/// Copy engine: gives a folder it made the permissions and date of the one it came from.
pub fn set_folder_like(dir: &Path, md: &std::fs::Metadata) {
    if let Ok(t) = md.modified() {
        let _ = set_folder_time(dir, t);
    }
    let _ = std::fs::set_permissions(dir, md.permissions());
}

pub fn set_folder_time(dir: &Path, t: std::time::SystemTime) -> std::io::Result<()> {
    std::fs::File::open(dir)?.set_times(std::fs::FileTimes::new().set_modified(t))
}

/// Whether the drive holding `path` is an SSD: the kernel's `rotational` flag of the disk behind it
/// (/sys/dev/block/MAJOR:MINOR, or its parent disk for a partition). None when it can't tell (btrfs, LVM...).
pub fn is_ssd(path: &Path) -> Option<bool> {
    use std::os::unix::fs::MetadataExt;
    let dev = std::fs::metadata(path).ok()?.dev();
    let major = ((dev >> 8) & 0xfff) | ((dev >> 32) & !0xfff);
    let minor = (dev & 0xff) | ((dev >> 12) & !0xff);
    let sys = std::fs::canonicalize(format!("/sys/dev/block/{major}:{minor}")).ok()?;
    for dir in [sys.clone(), sys.parent()?.to_path_buf()] {
        if let Ok(v) = std::fs::read_to_string(dir.join("queue/rotational")) {
            return Some(v.trim() == "0");
        }
    }
    None
}
