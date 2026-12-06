#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod app;
mod filesystem;
mod navigation;
mod platform;
mod state;
mod ui;

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1100.0, 720.0])
            .with_min_inner_size([720.0, 480.0]),
        ..Default::default()
    };

    eframe::run_native(
        "Yile",
        options,
        Box::new(|cc| Ok(Box::new(app::YileApp::new(cc)))),
    )
}
