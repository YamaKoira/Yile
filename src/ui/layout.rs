use crate::{app::YileApp, filesystem::format_size, navigation::path_parts};
use eframe::egui;
use std::path::PathBuf;

pub fn draw(app: &mut YileApp, ctx: &egui::Context) {
    egui::TopBottomPanel::top("toolbar").show(ctx, |ui| {
        ui.horizontal(|ui| {
            if ui.button("← Back").clicked() { app.go_parent(); }
            ui.separator();
            let response = ui.allocate_response(ui.available_size(), egui::Sense::click());
            let rect = response.rect;
            if app.editing_path {
                let mut path_text = app.path_text.clone();
                let edit = ui.put(rect, egui::TextEdit::singleline(&mut path_text).desired_width(rect.width()).hint_text("Enter a path…"));
                app.path_text = path_text;
                if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) { app.navigate_text_path(); }
                if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) { app.editing_path = false; }
            } else {
                let mut cursor_x = rect.left();
                let path_items = path_parts(&app.current_path);
                for (i, (label, path)) in path_items.iter().enumerate() {
                    let button = egui::Button::new(label).frame(false);
                    let response = ui.put(egui::Rect::from_min_size(egui::pos2(cursor_x, rect.top()), egui::vec2(ui.fonts(|fonts| fonts.layout_no_wrap(label.clone(), egui::FontId::default(), ui.visuals().text_color()).size().x) + 12.0, rect.height())), button);
                    cursor_x = response.rect.right();
                    if response.clicked() { app.navigate(path.clone()); }
                    if i + 1 < path_items.len() {
                        let sep = ui.put(egui::Rect::from_min_size(egui::pos2(cursor_x, rect.top()), egui::vec2(12.0, rect.height())), egui::Label::new("›"));
                        cursor_x = sep.rect.right();
                    }
                }
                if response.clicked() { app.editing_path = true; app.path_text = app.current_path.to_string_lossy().into_owned(); }
            }
        });
    });

    egui::SidePanel::left("sidebar").resizable(true).default_width(210.0).show(ctx, |ui| {
        ui.heading("Bookmarks");
        ui.horizontal(|ui| {
            if ui.button("＋ Add current").clicked() { app.add_bookmark(); }
        });
        ui.separator();
        let mut remove_index = None;
        for (index, bookmark) in app.bookmarks.iter().enumerate() {
            ui.horizontal(|ui| {
                if ui.selectable_label(app.current_path == bookmark.path, format!("📁 {}", bookmark.name)).clicked() {
                    app.navigate(bookmark.path.clone());
                }
                if ui.small_button("×").on_hover_text("Remove bookmark").clicked() { remove_index = Some(index); }
            });
        }
        if let Some(index) = remove_index { app.remove_bookmark(index); }
        ui.separator();
        ui.heading("Drives");
        for drive in app.drives.clone() {
            if ui.selectable_label(app.current_path == drive, format!("▣ {}", drive.display())).clicked() {
                app.navigate(drive);
            }
        }
    });

    egui::CentralPanel::default().show(ctx, |ui| {
        ui.horizontal(|ui| {
            ui.strong("Name");
            ui.add_space(ui.available_width() - 110.0);
            ui.strong("Size");
        });
        ui.separator();
        if app.loading { ui.label("Loading directory…"); }
        if let Some(error) = &app.error { ui.colored_label(egui::Color32::LIGHT_RED, error); }
        egui::ScrollArea::vertical().show(ui, |ui| {
            for entry in app.entries.clone() {
                let label = if entry.is_dir { format!("📁  {}", entry.name) } else { format!("📄  {}", entry.name) };
                let row = ui.horizontal(|ui| {
                    let name_response = ui.add_sized([ui.available_width() - 105.0, 20.0], egui::Label::new(label).sense(egui::Sense::click()));
                    ui.add_sized([95.0, 20.0], egui::Label::new(if entry.is_dir { String::new() } else { entry.size.map(format_size).unwrap_or_default() }));
                    name_response
                });
                let response = row.inner;
                if response.double_clicked() {
                    if entry.is_dir { app.navigate(entry.path.clone()); }
                    else if let Err(e) = crate::platform::windows::shell_open(&entry.path) { app.error = Some(format!("Could not open file: {e}")); }
                }
                response.context_menu(|ui| {
                    if ui.button("Open").clicked() {
                        if entry.is_dir { app.navigate(entry.path.clone()); }
                        else if let Err(e) = crate::platform::windows::shell_open(&entry.path) { app.error = Some(format!("Could not open file: {e}")); }
                        ui.close_menu();
                    }
                    if ui.button("Open containing folder").clicked() {
                        if let Some(parent) = entry.path.parent() { app.navigate(parent.to_path_buf()); }
                        ui.close_menu();
                    }
                    if ui.button("Copy path").clicked() { ui.ctx().copy_text(entry.path.to_string_lossy().into_owned()); ui.close_menu(); }
                });
            }
        });
    });

    egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
        ui.horizontal(|ui| { ui.label(format!("{} items", app.entries.len())); if app.loading { ui.label("· Working in background"); } });
    });
}

#[allow(dead_code)]
fn _pathbuf(_: PathBuf) {}
