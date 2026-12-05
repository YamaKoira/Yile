use eframe::egui;

pub fn apply_dark_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = egui::Color32::from_rgb(25, 27, 30);
    visuals.window_fill = egui::Color32::from_rgb(30, 32, 36);
    visuals.extreme_bg_color = egui::Color32::from_rgb(18, 19, 22);
    visuals.widgets.noninteractive.bg_fill = egui::Color32::from_rgb(31, 33, 37);
    visuals.selection.bg_fill = egui::Color32::from_rgb(62, 92, 130);
    ctx.set_visuals(visuals);
}
