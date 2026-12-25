#![cfg_attr(windows, windows_subsystem = "windows")]

mod animated;
mod app;
mod archfs;
mod archive;
mod cmd;
mod colorrules;
mod config;
mod files;
mod fontfix;
mod foldericons;
mod iconlib;
mod instance;
mod jobs;
mod jobs_bg;
mod launch;
mod loose;
mod wallpaper;
mod yuva;
mod yuva_follow;
mod edit;
mod model;
mod nav;
mod places;
mod progress;
mod props;
mod platform;
mod selsize;
mod session;
mod sevenzip;
mod settings;
mod tile;
mod shred;
mod sidebar_cfg;
mod specialfolders;
mod thumbs;
mod trash;
mod ui;
mod urldrop;
mod workspace;
mod ycore;
mod anonlog;
#[cfg(target_os = "linux")]
mod wl_dnd;

use eframe::egui;

/// With no console on Windows, a panic would vanish silently; leave a note next to the settings instead.
fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = std::fs::create_dir_all(config::config_dir());
        // Without real paths or file names (see anonlog.rs).
        let _ = std::fs::write(config::config_dir().join("crash.log"), format!("{}\n", anonlog::anonymize(&info.to_string())));
        default(info);
    }));
}

/// `--pos x,y` (given when a tab is dragged out into a new window).
fn arg_pos() -> Option<[f32; 2]> {
    let args: Vec<String> = std::env::args().collect();
    let at = args.iter().position(|a| a == "--pos")?;
    let (x, y) = args.get(at + 1)?.split_once(',')?;
    Some([x.trim().parse().ok()?, y.trim().parse().ok()?])
}

/// The path Yile was started with: `yile <path>`, or `yile --tab <path>` (a new tab in the running Yile).
fn start_arg() -> Option<std::ffi::OsString> {
    let mut args = std::env::args_os().skip(1);
    let first = args.next()?;
    let path = if first == "--tab" { args.next()? } else { first };
    if path.is_empty() || path == "--pos" || path == "--tile" {
        return None;
    }
    // "yile ." or "yile Pictures" in a terminal: worked out now, before leave_start_folder.
    static START: std::sync::OnceLock<std::ffi::OsString> = std::sync::OnceLock::new();
    Some(START.get_or_init(|| if std::path::Path::new(&path).exists() { std::path::absolute(&path).map(Into::into).unwrap_or(path) } else { path }).clone())
}

/// Whatever started Yile did so *in* some folder (the one that was opened, often), and as long as Yile runs, that
/// folder is in use: a USB stick couldn't be removed until Yile was closed.
fn leave_start_folder() {
    let _ = start_arg();
    let to = if cfg!(windows) { std::env::current_exe().ok().and_then(|e| e.parent().map(std::path::Path::to_path_buf)) } else { Some("/".into()) };
    if let Some(dir) = to {
        let _ = std::env::set_current_dir(dir);
    }
}

/// `yile --version`. Yile has no console window of its own, so on Windows it borrows the one it was started from.
fn print_version() {
    let text = format!("Yile {}\n", env!("CARGO_PKG_VERSION"));
    #[cfg(windows)]
    {
        use std::io::Write;
        #[link(name = "kernel32")]
        extern "system" {
            fn AttachConsole(process: u32) -> i32;
        }
        // SAFETY: plain Win32 call; ATTACH_PARENT_PROCESS = the console of whoever started us.
        if unsafe { AttachConsole(u32::MAX) } != 0 {
            if let Ok(mut console) = std::fs::OpenOptions::new().write(true).open("CONOUT$") {
                let _ = console.write_all(text.as_bytes());
            }
        }
    }
    #[cfg(not(windows))]
    print!("{text}");
}

fn main() -> eframe::Result<()> {
    if std::env::args().nth(1).is_some_and(|a| a == "--version" || a == "-V") {
        print_version();
        return Ok(());
    }
    install_panic_hook();
    // `--tab <path>`: a running Yile opens it in a new tab; only without one does this Yile open a window.
    if std::env::args_os().nth(1).is_some_and(|a| a == "--tab") {
        if let Some(path) = start_arg() {
            if instance::hand_over(std::path::Path::new(&path)) {
                return Ok(());
            }
        }
    }
    leave_start_folder();
    let settings = settings::Settings::load();
    let session = session::Session::load();
    let mut vp = egui::ViewportBuilder::default().with_inner_size([1200.0, 760.0]).with_min_inner_size([720.0, 460.0]).with_title("Yile").with_drag_and_drop(true);
    if let Ok(img) = image::load_from_memory(include_bytes!("../assets/yile.png")) {
        let rgba = img.to_rgba8();
        vp = vp.with_icon(egui::IconData { width: rgba.width(), height: rgba.height(), rgba: rgba.into_raw() });
    }
    let centered = settings.window_start == settings::WindowStart::Centered;
    if let Some(w) = session.as_ref().and_then(|s| s.window) {
        let (mut width, mut height) = (w.w.max(720.0), w.h.max(460.0));
        // Centered: at most 80% of the screen each way, so a window last snapped to half the screen (or nearly
        // full-screen) doesn't hang over the edges once it's in the middle.
        if centered {
            if let Some((sw, sh)) = platform::primary_work_area() {
                width = width.min(sw * 0.8).max(720.0_f32.min(sw));
                height = height.min(sh * 0.8).max(460.0_f32.min(sh));
            }
        }
        vp = vp.with_inner_size([width, height]);
        // Settings > Startup: back where it was (a second window a little lower right, so it doesn't hide the first),
        // or centered (eframe does that, below).
        if !centered && w.x > -10000.0 && w.y > -10000.0 {
            let off = if start_arg().is_some() { 36.0 } else { 0.0 };
            vp = vp.with_position([w.x + off, w.y + off]);
        }
        if w.maximized {
            vp = vp.with_maximized(true);
        }
    }
    // A tab dragged out of another window: open where it was dropped (whatever the setting says).
    let dropped_at = arg_pos();
    if let Some([x, y]) = dropped_at {
        vp = vp.with_position([x, y]).with_maximized(false);
    }
    // Tile-aware spawning: the window moves to its place on the first frame; don't also center or maximise it here.
    let tiled = tile::from_args().is_some();
    if tiled {
        vp = vp.with_maximized(false);
    }
    // Linux: matches yile.desktop (icon, taskbar), and KWin knows the window by it.
    #[cfg(target_os = "linux")]
    {
        vp = vp.with_app_id("yile");
    }
    // Wayland: Yile does the clipboard itself, so eframe's own doesn't take the drops (see wl_dnd.rs).
    #[cfg(target_os = "linux")]
    egui_winit::set_clipboard_hooks(wl_dnd::clipboard_hooks());
    let options = eframe::NativeOptions { viewport: vp, centered: centered && dropped_at.is_none() && !tiled, ..Default::default() };
    let result = eframe::run_native("Yile", options, Box::new(move |cc| Ok(Box::new(app::YileApp::new(cc, settings, session, start_arg().map(std::path::PathBuf::from))))));
    // "Finish in background" (Linux): the window is gone, the jobs aren't done. jobs_bg ends the program when they are.
    while instance::in_background() {
        std::thread::park();
    }
    result
}
