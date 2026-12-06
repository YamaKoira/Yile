#![cfg_attr(windows, windows_subsystem = "windows")]

mod app;
mod cmd;
mod config;
mod files;
mod model;
mod nav;
mod places;
mod platform;
mod session;
mod settings;
mod ui;
mod workspace;

use eframe::egui;

/// With no console on Windows, a panic would vanish silently; leave a note next to the settings instead.
fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = std::fs::create_dir_all(config::config_dir());
        let _ = std::fs::write(config::config_dir().join("crash.log"), format!("{info}\n"));
        default(info);
    }));
}

fn main() -> eframe::Result<()> {
    install_panic_hook();
    let settings = settings::Settings::load();
    let session = if settings.restore_session { session::Session::load() } else { None };
    let mut vp = egui::ViewportBuilder::default().with_inner_size([1200.0, 760.0]).with_min_inner_size([720.0, 460.0]).with_title("Yile").with_drag_and_drop(true);
    if let Some(w) = session.as_ref().and_then(|s| s.window) {
        vp = vp.with_inner_size([w.w.max(720.0), w.h.max(460.0)]);
        if w.x > -10000.0 && w.y > -10000.0 {
            vp = vp.with_position([w.x, w.y]);
        }
        if w.maximized {
            vp = vp.with_maximized(true);
        }
    }
    let options = eframe::NativeOptions { viewport: vp, ..Default::default() };
    eframe::run_native("Yile", options, Box::new(move |cc| Ok(Box::new(app::YileApp::new(cc, settings, session)))))
}
