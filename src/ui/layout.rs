use crate::{app::YileApp, filesystem::format_size, navigation::path_parts, state::{FileEntry, Grouping, ViewMode}};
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
                    let width = ui.fonts(|fonts| fonts.layout_no_wrap(label.clone(), egui::FontId::default(), ui.visuals().text_color()).size().x) + 12.0;
                    let response = ui.put(egui::Rect::from_min_size(egui::pos2(cursor_x, rect.top()), egui::vec2(width, rect.height())), egui::Button::new(label).frame(false));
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

    let mut bookmark_targets: Vec<egui::Rect> = Vec::new();
    egui::SidePanel::left("sidebar").resizable(true).default_width(210.0).show(ctx, |ui| {
        ui.heading("Bookmarks");
        if ui.button("＋ Add current").clicked() { app.add_bookmark(); }
        ui.separator();
        let bookmarks = app.bookmarks.clone();
        let mut remove_index = None;
        let mut navigate_to = None;
        for (index, bookmark) in bookmarks.iter().enumerate() {
            let dragging_directory = app.drag_path.as_ref().is_some_and(|p| p.is_dir());
            let response = ui.horizontal(|ui| {
                let label = ui.selectable_label(app.current_path == bookmark.path, format!("📁 {}", bookmark.name));
                if label.clicked() { navigate_to = Some(bookmark.path.clone()); }
                if ui.small_button("×").on_hover_text("Remove bookmark").clicked() { remove_index = Some(index); }
                label
            }).inner;
            bookmark_targets.push(response.rect);
            if dragging_directory && response.rect.contains(ui.ctx().input(|i| i.pointer.hover_pos()).unwrap_or(egui::Pos2::ZERO)) {
                ui.painter().rect_stroke(response.rect, 3.0, egui::Stroke::new(2.0_f32, egui::Color32::LIGHT_BLUE));
            }
        }
        if let Some(path) = navigate_to { app.navigate(path); }
        if let Some(index) = remove_index { app.remove_bookmark(index); }
        ui.separator();
        ui.heading("Drives");
        for drive in app.drives.clone() {
            if ui.selectable_label(app.current_path == drive, format!("▣ {}", drive.display())).clicked() { app.navigate(drive); }
        }
    });

    egui::CentralPanel::default().show(ctx, |ui| {
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Min), |ui| {
            egui::ComboBox::from_id_salt("view_mode").selected_text(match app.view_mode { ViewMode::Details => "Details", ViewMode::List => "List", ViewMode::Icons => "Icons" }).show_ui(ui, |ui| {
                ui.selectable_value(&mut app.view_mode, ViewMode::Details, "Details");
                ui.selectable_value(&mut app.view_mode, ViewMode::List, "List");
                ui.selectable_value(&mut app.view_mode, ViewMode::Icons, "Icons");
            });
            ui.add_space(12.0);
            egui::ComboBox::from_id_salt("grouping").selected_text(match app.grouping { Grouping::None => "Group: None", Grouping::Type => "Group: Type", Grouping::Name => "Group: Name", Grouping::Size => "Group: Size" }).show_ui(ui, |ui| {
                ui.selectable_value(&mut app.grouping, Grouping::None, "None");
                ui.selectable_value(&mut app.grouping, Grouping::Type, "Type");
                ui.selectable_value(&mut app.grouping, Grouping::Name, "Name");
                ui.selectable_value(&mut app.grouping, Grouping::Size, "Size");
            });
            ui.add_space(12.0);
            ui.label(format!("{} selected", app.selected_paths.len()));
        });
        ui.separator();
        if app.loading { ui.label("Loading directory…"); }
        if let Some(error) = &app.error { ui.colored_label(egui::Color32::LIGHT_RED, error); }
        let mut entries = app.entries.clone();
        sort_entries(&mut entries, app.grouping);
        // Keep the directory content anchored to the upper-left. ScrollArea's
        // child should occupy the available width rather than shrink/center.
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
            match app.view_mode {
                ViewMode::Details => {
                    ui.horizontal(|ui| {
                        ui.add_sized([ui.available_width() - 105.0, 20.0], egui::Label::new(egui::RichText::new("Name").strong()));
                        ui.add_sized([95.0, 20.0], egui::Label::new(egui::RichText::new("Size").strong()));
                    });
                    ui.separator();
                    let mut previous_group = String::new();
                    for entry in entries {
                        let group = group_label(&entry, app.grouping);
                        if app.grouping != Grouping::None && group != previous_group {
                            ui.add_space(4.0); ui.label(egui::RichText::new(group.clone()).strong().color(egui::Color32::LIGHT_BLUE)); previous_group = group;
                        }
                        draw_entry_row(app, ui, ctx, &entry, true);
                    }
                }
                ViewMode::List => {
                    let mut previous_group = String::new();
                    for entry in entries {
                        let group = group_label(&entry, app.grouping);
                        if app.grouping != Grouping::None && group != previous_group { ui.label(egui::RichText::new(group.clone()).strong().color(egui::Color32::LIGHT_BLUE)); previous_group = group; }
                        draw_entry_row(app, ui, ctx, &entry, false);
                    }
                }
                ViewMode::Icons => {
                    let mut previous_group = String::new();
                    ui.horizontal_wrapped(|ui| {
                        for entry in entries {
                            let group = group_label(&entry, app.grouping);
                            if app.grouping != Grouping::None && group != previous_group { ui.label(egui::RichText::new(group.clone()).strong().color(egui::Color32::LIGHT_BLUE)); previous_group = group; }
                            let selected = app.selected_paths.contains(&entry.path);
                            let icon = if entry.is_dir { "📁" } else { "📄" };
                            let tile_rect = ui.allocate_space(egui::vec2(104.0, 78.0)).1;
                            let hit = ui.interact(tile_rect, egui::Id::new(&entry.path), egui::Sense::click_and_drag());
                            if selected {
                                ui.painter().rect_filled(tile_rect, 3.0, ui.visuals().selection.bg_fill);
                            } else if hit.hovered() {
                                ui.painter().rect_filled(tile_rect, 3.0, ui.visuals().widgets.hovered.bg_fill);
                            }
                            ui.painter().text(tile_rect.center_top() + egui::vec2(0.0, 5.0), egui::Align2::CENTER_TOP, icon, egui::FontId::proportional(28.0), ui.visuals().text_color());
                            // Paint the filename with a clipped, left-aligned text layout.
                            let galley = ui.painter().layout(entry.name.clone(), egui::FontId::proportional(12.0), ui.visuals().text_color(), 96.0);
                            ui.painter().galley(egui::pos2(tile_rect.left() + 4.0, tile_rect.top() + 43.0), galley, ui.visuals().text_color());
                            process_entry_interaction(app, ctx, &entry, hit);
                        }
                    });
                }
            }
            });
        });
    });

    if let (Some(drag_path), Some(pointer)) = (app.drag_path.clone(), ctx.input(|i| i.pointer.hover_pos())) {
        let label = drag_path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| drag_path.display().to_string());
        let overlay = egui::Rect::from_min_size(pointer + egui::vec2(14.0, 14.0), egui::vec2((label.len() as f32 * 8.0).clamp(110.0, 280.0), 28.0));
        ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("yile_drag_overlay"))).rect_filled(overlay, 5.0, egui::Color32::from_rgba_unmultiplied(35, 75, 120, 235));
        ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("yile_drag_overlay"))).text(overlay.left_center() + egui::vec2(8.0, 0.0), egui::Align2::LEFT_CENTER, label, egui::FontId::proportional(14.0), egui::Color32::WHITE);
        let released = ctx.input(|i| i.pointer.any_released());
        if released {
            if drag_path.is_dir() {
                if let Some((index, _)) = bookmark_targets.iter().enumerate().find(|(_, rect)| rect.contains(pointer)) {
                    let _ = index;
                    app.add_bookmark_path(drag_path.clone());
                }
            }
            app.drag_path = None;
        }
    } else if ctx.input(|i| i.pointer.any_released()) { app.drag_path = None; }

    egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
        ui.horizontal(|ui| { ui.label(format!("{} items", app.entries.len())); if app.loading { ui.label("· Working in background"); } });
    });
}

fn draw_entry_row(app: &mut YileApp, ui: &mut egui::Ui, ctx: &egui::Context, entry: &FileEntry, details: bool) {
    let selected = app.selected_paths.contains(&entry.path);
    let width = ui.available_width().max(200.0);
    let row_height = 22.0;
    let rect = ui.allocate_space(egui::vec2(width, row_height)).1;
    // Use one explicit hit target for the entire row. Painter-rendered text is
    // deliberately not selectable, so dragging starts a file drag instead of
    // selecting glyphs in the label.
    let response = ui.interact(rect, egui::Id::new(&entry.path), egui::Sense::click_and_drag());
    if selected {
        ui.painter().rect_filled(rect, 2.0, ui.visuals().selection.bg_fill);
    } else if response.hovered() {
        // Hover is a transient highlight, not selection. Match egui's hover
        // color so rows feel responsive without changing the selection set.
        ui.painter().rect_filled(rect, 2.0, ui.visuals().widgets.hovered.bg_fill);
    }
    let label = if entry.is_dir { format!("📁  {}", entry.name) } else { format!("📄  {}", entry.name) };
    ui.painter().text(egui::pos2(rect.left() + 6.0, rect.center().y), egui::Align2::LEFT_CENTER, label, egui::FontId::proportional(14.0), ui.visuals().text_color());
    if details {
        let size_text = if entry.is_dir { String::new() } else { entry.size.map(format_size).unwrap_or_default() };
        ui.painter().text(egui::pos2(rect.right() - 8.0, rect.center().y), egui::Align2::RIGHT_CENTER, size_text, egui::FontId::proportional(14.0), ui.visuals().text_color());
    }
    process_entry_interaction(app, ctx, entry, response);
}

fn process_entry_interaction(app: &mut YileApp, ctx: &egui::Context, entry: &FileEntry, response: egui::Response) {
    if response.clicked() {
        let modifiers = ctx.input(|i| i.modifiers);
        if modifiers.shift {
            if let Some(anchor) = app.selection_anchor.clone() {
                let anchor_index = app.entries.iter().position(|e| e.path == anchor);
                let clicked_index = app.entries.iter().position(|e| e.path == entry.path);
                if let (Some(a), Some(b)) = (anchor_index, clicked_index) {
                    if !modifiers.ctrl { app.selected_paths.clear(); }
                    for item in app.entries[a.min(b)..=a.max(b)].iter() { app.selected_paths.insert(item.path.clone()); }
                } else { app.selected_paths.insert(entry.path.clone()); }
            } else { app.selected_paths.insert(entry.path.clone()); app.selection_anchor = Some(entry.path.clone()); }
        } else if modifiers.ctrl {
            if !app.selected_paths.remove(&entry.path) { app.selected_paths.insert(entry.path.clone()); }
            app.selection_anchor = Some(entry.path.clone());
        } else {
            app.selected_paths.clear(); app.selected_paths.insert(entry.path.clone()); app.selection_anchor = Some(entry.path.clone());
        }
    }
    if response.drag_started() {
        // A dragged item should visibly become selected even when drag began
        // without a preceding click (for example, pointer-down and move).
        if !app.selected_paths.contains(&entry.path) {
            app.selected_paths.clear();
            app.selected_paths.insert(entry.path.clone());
            app.selection_anchor = Some(entry.path.clone());
        }
        app.drag_path = Some(entry.path.clone());
    }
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
        if ui.button("Open containing folder").clicked() { if let Some(parent) = entry.path.parent() { app.navigate(parent.to_path_buf()); } ui.close_menu(); }
        if ui.button("Copy path").clicked() { ui.ctx().copy_text(entry.path.to_string_lossy().into_owned()); ui.close_menu(); }
    });
}

fn sort_entries(entries: &mut [FileEntry], grouping: Grouping) {
    entries.sort_by(|a, b| {
        let directories = b.is_dir.cmp(&a.is_dir);
        if directories != std::cmp::Ordering::Equal { return directories; }
        let group = match grouping {
            Grouping::Type => extension(&a.name).cmp(&extension(&b.name)),
            Grouping::Name => first_letter(&a.name).cmp(&first_letter(&b.name)),
            Grouping::Size => a.size.unwrap_or(0).cmp(&b.size.unwrap_or(0)),
            Grouping::None => std::cmp::Ordering::Equal,
        };
        group.then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
}
fn group_label(entry: &FileEntry, grouping: Grouping) -> String {
    match grouping { Grouping::None => String::new(), Grouping::Type => if entry.is_dir { "Folders".into() } else { format!("{} files", extension(&entry.name)) }, Grouping::Name => first_letter(&entry.name), Grouping::Size => match entry.size.unwrap_or(0) { 0..=1023 => "Small (bytes)".into(), 1024..=1_048_575 => "Small (KiB)".into(), 1_048_576..=1_073_741_823 => "Medium (MiB)".into(), _ => "Large (GiB+)".to_string() } }
}
fn extension(name: &str) -> String { PathBuf::from(name).extension().map(|s| s.to_string_lossy().to_ascii_uppercase()).unwrap_or_else(|| "No extension".into()) }
fn first_letter(name: &str) -> String { name.chars().next().unwrap_or('#').to_uppercase().to_string() }
