use crate::{
    cmd::{Cmd, DragState, DropTarget},
    files::ops::OpRequest,
    nav::drive_key,
    settings::{Settings, Theme},
    ui::theme,
};
use eframe::egui::{self, Align2, Color32, Context, Frame, Order, RichText};
use std::{path::PathBuf, time::Duration};

pub struct Toast {
    pub text: String,
    pub error: bool,
    pub until: f64,
}

pub struct Confirm {
    pub title: String,
    pub text: String,
    pub names: Vec<String>,
    pub yes: String,
    pub danger: bool,
    pub req: OpRequest,
}

pub struct CrumbMenu {
    pub path: PathBuf,
    pub pos: egui::Pos2,
    pub items: Vec<String>,
    pub opened: u64,
}

pub fn toasts(ctx: &Context, list: &mut Vec<Toast>) {
    let now = ctx.input(|i| i.time);
    list.retain(|t| t.until > now);
    if list.is_empty() {
        return;
    }
    egui::Area::new(egui::Id::new("yile_toasts")).anchor(Align2::RIGHT_BOTTOM, [-16.0, -42.0]).order(Order::Foreground).show(ctx, |ui| {
        for t in list.iter() {
            let fill = if t.error { Color32::from_rgb(120, 40, 44) } else { ui.visuals().window_fill };
            Frame::popup(ui.style()).fill(fill).show(ui, |ui| {
                ui.set_max_width(420.0);
                ui.label(RichText::new(&t.text).color(if t.error { Color32::WHITE } else { ui.visuals().text_color() }));
            });
        }
    });
    ctx.request_repaint_after(Duration::from_millis(400));
}

/// Returns `Some(true)` for confirm, `Some(false)` for cancel.
pub fn confirm(ctx: &Context, c: &Confirm) -> Option<bool> {
    let mut result = None;
    egui::Window::new(&c.title).collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
        ui.set_max_width(440.0);
        ui.label(&c.text);
        ui.add_space(4.0);
        for n in c.names.iter().take(6) {
            ui.label(RichText::new(format!("• {n}")).weak());
        }
        if c.names.len() > 6 {
            ui.label(RichText::new(format!("…and {} more", c.names.len() - 6)).weak());
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let yes = egui::Button::new(RichText::new(&c.yes).color(if c.danger { Color32::WHITE } else { ui.visuals().text_color() }));
            let yes = if c.danger { yes.fill(Color32::from_rgb(190, 60, 60)) } else { yes };
            if ui.add(yes).clicked() {
                result = Some(true);
            }
            if ui.button("Cancel").clicked() {
                result = Some(false);
            }
        });
    });
    let (enter, esc) = ctx.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
    if esc {
        result = Some(false);
    } else if enter && !c.danger {
        result = Some(true);
    }
    result
}

pub fn crumb_menu(ctx: &Context, menu: &mut Option<CrumbMenu>, cmds: &mut Vec<Cmd>) {
    let Some(m) = menu.as_ref() else { return };
    let mut nav = None;
    let area = egui::Area::new(egui::Id::new("yile_crumb_menu")).fixed_pos(m.pos).order(Order::Foreground).show(ctx, |ui| {
        Frame::popup(ui.style()).show(ui, |ui| {
            ui.set_min_width(190.0);
            egui::ScrollArea::vertical().max_height(380.0).show(ui, |ui| {
                if m.items.is_empty() {
                    ui.label(RichText::new("No subfolders").weak());
                }
                for name in &m.items {
                    if ui.selectable_label(false, name).clicked() {
                        nav = Some(m.path.join(name));
                    }
                }
            });
        });
    });
    let clicked_outside = ctx.cumulative_pass_nr() > m.opened
        && ctx.input(|i| i.pointer.any_click() && i.pointer.latest_pos().is_some_and(|p| !area.response.rect.contains(p)));
    let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    if let Some(p) = nav {
        cmds.push(Cmd::Navigate(p));
        *menu = None;
    } else if clicked_outside || esc {
        *menu = None;
    }
}

pub fn settings_window(ctx: &Context, open: &mut bool, s: &mut Settings) -> bool {
    let before = s.clone();
    egui::Window::new("Settings").open(open).collapsible(false).resizable(false).show(ctx, |ui| {
        ui.horizontal(|ui| {
            ui.label("Theme");
            ui.selectable_value(&mut s.theme, Theme::Dark, "Dark");
            ui.selectable_value(&mut s.theme, Theme::Light, "Light");
        });
        ui.horizontal(|ui| {
            ui.label("Row height");
            ui.add(egui::Slider::new(&mut s.row_height, 20.0..=40.0).suffix(" px"));
        });
        ui.checkbox(&mut s.restore_session, "Restore tabs and window on start");
        ui.checkbox(&mut s.confirm_trash, "Ask before moving to the Recycle Bin");
        ui.checkbox(&mut s.native_drag_out, "Drag files out of the window into other apps");
        ui.checkbox(&mut s.default_view.show_hidden, "Show hidden files in new tabs");
        ui.add_space(6.0);
        ui.label(RichText::new("Yile is local-only: it never touches network drives and makes no network connections.").weak().small());
    });
    *s != before
}

/// The little label that follows the pointer while dragging files.
pub fn drag_ghost(ctx: &Context, d: &DragState, copy: bool) {
    let Some(p) = ctx.input(|i| i.pointer.latest_pos()) else { return };
    let items = if d.paths.len() == 1 { d.paths[0].file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() } else { format!("{} items", d.paths.len()) };
    let action = match &d.hover {
        Some(DropTarget::Folder(f)) => {
            let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| f.display().to_string());
            format!("{} to {}", if copy { "Copy" } else { "Move" }, name)
        }
        Some(DropTarget::Bookmarks) => "Add to bookmarks".to_owned(),
        None => String::new(),
    };
    egui::Area::new(egui::Id::new("yile_drag_ghost")).fixed_pos(p + egui::vec2(16.0, 16.0)).order(Order::Tooltip).interactable(false).show(ctx, |ui| {
        Frame::popup(ui.style()).fill(theme::accent(ui.visuals().dark_mode).gamma_multiply(0.9)).show(ui, |ui| {
            ui.label(RichText::new(items).color(Color32::WHITE).strong());
            if !action.is_empty() {
                ui.label(RichText::new(action).color(Color32::WHITE).small());
            }
        });
    });
}

#[allow(dead_code)]
fn _keep(_: &str) -> String {
    drive_key(std::path::Path::new("/"))
}
