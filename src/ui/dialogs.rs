use crate::{
    cmd::{Cmd, DragState, DropTarget},
    files::ops::OpRequest,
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

/// A dialog in its own OS window (so it can sit anywhere, even outside the main window). It opens centred on Yile
/// and is an owned window of Yile's (on Windows): it stays above Yile, minimises with it, and can't get lost behind
/// it, without covering other programs.
pub fn detached(ctx: &Context, id: &str, title: &str, size: [f32; 2], add: impl FnMut(&mut egui::Ui)) -> bool {
    detached_min(ctx, id, title, size, [300.0, 140.0], add)
}

/// `detached` with its own smallest size (for dialogs whose contents need the room).
pub fn detached_min(ctx: &Context, id: &str, title: &str, size: [f32; 2], min: [f32; 2], add: impl FnMut(&mut egui::Ui)) -> bool {
    detached_with(ctx, id, title, size, min, true, add)
}

/// `detached` that keeps its size (no resizing, no maximise).
pub fn detached_fixed(ctx: &Context, id: &str, title: &str, size: [f32; 2], add: impl FnMut(&mut egui::Ui)) -> bool {
    detached_with(ctx, id, title, size, size, false, add)
}

fn detached_with(ctx: &Context, id: &str, title: &str, size: [f32; 2], min: [f32; 2], resizable: bool, mut add: impl FnMut(&mut egui::Ui)) -> bool {
    let mut builder = egui::ViewportBuilder::default().with_title(title).with_inner_size(size).with_min_inner_size(min);
    if !resizable {
        builder = builder.with_resizable(false).with_maximize_button(false).with_max_inner_size(size);
    }
    if let Some(parent) = ctx.input_for(egui::ViewportId::ROOT, |i| i.viewport().outer_rect) {
        let c = parent.center();
        builder = builder.with_position([c.x - size[0] / 2.0, c.y - size[1] / 2.0]);
    }
    let mut close = false;
    ctx.show_viewport_immediate(egui::ViewportId::from_hash_of(id), builder, |ui, class| {
        if class == egui::ViewportClass::EmbeddedWindow {
            let ctx = ui.ctx().clone();
            egui::Window::new(title).show(&ctx, |ui| add(ui));
        } else {
            egui::CentralPanel::default().show(ui, |ui| add(ui));
            if ui.input(|i| i.viewport().close_requested()) {
                close = true;
            }
        }
    });
    keep_on_top_of_yile(ctx, id, title);
    close
}

/// Make the dialog's window owned by Yile's, once per opening (its window is new each time it opens).
fn keep_on_top_of_yile(ctx: &Context, id: &str, title: &str) {
    let key = egui::Id::new(("yile_dialog_owned", id));
    let frame = ctx.cumulative_pass_nr();
    let (owned, last_seen) = ctx.data(|d| d.get_temp::<(bool, u64)>(key)).unwrap_or((false, 0));
    // Not shown in the previous frame: it was closed, and this is a new window.
    let mut owned = owned && last_seen + 1 >= frame;
    if !owned {
        owned = crate::platform::adopt_dialog(title);
    }
    ctx.data_mut(|d| d.insert_temp(key, (owned, frame)));
}

/// Returns `Some(true)` for confirm, `Some(false)` for cancel.
pub fn confirm(ctx: &Context, c: &Confirm) -> Option<bool> {
    let mut result = None;
    let height = 150.0 + 18.0 * c.names.len().min(6) as f32 + (c.text.len() as f32 / 55.0) * 18.0;
    let closed = detached(ctx, "yile_confirm", &c.title, [480.0, height], |ui| {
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
        let (enter, esc) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
        if esc {
            result = Some(false);
        } else if enter && !c.danger {
            result = Some(true);
        }
    });
    if closed {
        result = Some(false);
    }
    result
}
pub fn crumb_menu(ctx: &Context, menu: &mut Option<CrumbMenu>, cmds: &mut Vec<Cmd>) {
    let Some(m) = menu.as_ref() else { return };
    let mut nav = None;
    let mut close_after = false;
    // egui remembers an area's (and a scroll area's) size by its id. With one id for every chevron, each menu
    // inherited the size of an earlier one: too wide with the scrollbar in the middle, or too small. So the id
    // is unique per opening and the width is measured from the names themselves.
    let key = (m.path.clone(), m.opened);
    let font = egui::FontId::proportional(14.0);
    let longest = ctx.fonts_mut(|f| m.items.iter().map(|n| f.layout_no_wrap(n.clone(), font.clone(), Color32::WHITE).size().x).fold(0.0_f32, f32::max));
    let screen = ctx.content_rect();
    // Room for the selectable's padding and the scrollbar; never wider than the window allows.
    let width = (longest + 40.0).clamp(190.0, (screen.right() - m.pos.x - 16.0).clamp(190.0, 520.0));
    let room_below = (screen.bottom() - m.pos.y - 24.0).max(120.0);
    let height = 380.0_f32.min(room_below);
    let area = egui::Area::new(egui::Id::new(("yile_crumb_menu", &key))).fixed_pos(m.pos).order(Order::Foreground).show(ctx, |ui| {
        Frame::popup(ui.style()).show(ui, |ui| {
            ui.set_width(width);
            egui::ScrollArea::vertical().id_salt(("yile_crumb_scroll", &key)).auto_shrink([false, true]).max_height(height).show(ui, |ui| {
              ui.with_layout(egui::Layout::top_down_justified(egui::Align::LEFT), |ui| {
                if m.items.is_empty() {
                    ui.label(RichText::new("No subfolders").weak());
                }
                for name in &m.items {
                    let r = ui.add(egui::Button::selectable(false, egui::RichText::new(name).font(font.clone())).truncate());
                    let target = m.path.join(name);
                    if r.clicked() {
                        nav = Some(target.clone());
                    } else if r.middle_clicked() {
                        cmds.push(Cmd::OpenInNewTab(target.clone()));
                        close_after = true;
                    }
                    r.context_menu(|ui| {
                        if ui.button("Open").clicked() {
                            nav = Some(target.clone());
                            ui.close();
                        }
                        if ui.button("Open in new tab").clicked() {
                            cmds.push(Cmd::OpenInNewTab(target.clone()));
                            close_after = true;
                            ui.close();
                        }
                        if ui.button("Open in new window").clicked() {
                            cmds.push(Cmd::OpenInNewWindow(target.clone()));
                            close_after = true;
                            ui.close();
                        }
                    });
                }
              });
            });
        });
    });
    let clicked_outside = ctx.cumulative_pass_nr() > m.opened
        && ctx.input(|i| i.pointer.any_click() && i.pointer.latest_pos().is_some_and(|p| !area.response.rect.contains(p)));
    let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    if let Some(p) = nav {
        cmds.push(Cmd::Navigate(p));
        *menu = None;
    } else if clicked_outside || esc || close_after {
        *menu = None;
    }
}

pub enum PromptKind {
    NewGroup,
    NewSubGroup(usize, usize, u8),
    RenameSection(usize),
    RenameItem(usize, usize),
    /// The password a job or a listing waits for (archfs: which question).
    ArchivePassword(u64),
}

pub struct Prompt {
    pub title: String,
    pub text: String,
    pub kind: PromptKind,
    pub fresh: bool,
}

/// A one-line text prompt. `Some(true)` = OK, `Some(false)` = cancelled.
pub fn prompt(ctx: &Context, p: &mut Prompt) -> Option<bool> {
    let mut result = None;
    let title = p.title.clone();
    let closed = detached(ctx, "yile_prompt", &title, [380.0, 130.0], |ui| {
        let r = ui.add(egui::TextEdit::singleline(&mut p.text).password(matches!(p.kind, PromptKind::ArchivePassword(_))).desired_width(340.0));
        if p.fresh {
            r.request_focus();
            p.fresh = false;
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button("OK").clicked() {
                result = Some(true);
            }
            if ui.button("Cancel").clicked() {
                result = Some(false);
            }
        });
        let (enter, esc) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
        if esc {
            result = Some(false);
        } else if enter {
            result = Some(true);
        }
    });
    if closed {
        result = Some(false);
    }
    result
}
pub struct DropMenu {
    pub paths: Vec<PathBuf>,
    pub dest: PathBuf,
    pub pos: egui::Pos2,
    pub opened: u64,
}

/// Dolphin-style "Move here / Copy here" menu under the cursor after a drop. `Some(None)` = dismissed.
pub fn drop_menu(ctx: &Context, m: &DropMenu) -> Option<Option<bool>> {
    let mut choice: Option<Option<bool>> = None;
    let area = egui::Area::new(egui::Id::new("yile_drop_menu")).fixed_pos(m.pos).order(Order::Foreground).show(ctx, |ui| {
        Frame::popup(ui.style()).show(ui, |ui| {
            ui.set_min_width(170.0);
            let name = m.dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| m.dest.display().to_string());
            ui.label(RichText::new(format!("{} item(s) → {name}", m.paths.len())).weak().small());
            if ui.button("Move here").clicked() {
                choice = Some(Some(false));
            }
            if ui.button("Copy here").clicked() {
                choice = Some(Some(true));
            }
            ui.separator();
            if ui.button("Cancel").clicked() {
                choice = Some(None);
            }
        });
    });
    let outside = ctx.cumulative_pass_nr() > m.opened && ctx.input(|i| i.pointer.any_click() && i.pointer.latest_pos().is_some_and(|p| !area.response.rect.contains(p)));
    if outside || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        choice = Some(None);
    }
    choice
}

/// The little label that follows the pointer while dragging files.
/// What is being dragged, as the drag label says it ("photo.png", "3 items").
pub fn drag_items_label(d: &DragState) -> String {
    if d.url {
        "Web link".to_owned()
    } else if d.paths.is_empty() {
        "Files".to_owned()
    } else if d.paths.len() == 1 {
        d.paths[0].file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    } else {
        format!("{} items", d.paths.len())
    }
}

pub fn drag_ghost(ctx: &Context, d: &DragState, copy: bool) {
    let Some(p) = d.ext_pos.or_else(|| ctx.input(|i| i.pointer.latest_pos())) else { return };
    let items = drag_items_label(d);
    let action = match &d.hover {
        Some(DropTarget::Folder(f)) => {
            let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| f.display().to_string());
            if d.url {
                format!("{} {}", if copy { "Save link in" } else { "Download to" }, name)
            } else {
                format!("{} to {}", if copy { "Copy" } else { "Move" }, name)
            }
        }
        Some(DropTarget::Section(_)) => "Add to sidebar".to_owned(),
        Some(DropTarget::Trash) => "Move to trash".to_owned(),
        Some(DropTarget::Launch(t)) => format!("Open with {}", t.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
        // Right-clicked over nothing in particular: say that it took. (On Linux it goes along out of the window.)
        None if d.flipped => if cfg!(windows) { "Right-click: move / copy switched" } else { "Copy" }.to_owned(),
        None => String::new(),
    };
    egui::Area::new(egui::Id::new("yile_drag_ghost")).fixed_pos(p + egui::vec2(16.0, 16.0)).order(Order::Tooltip).interactable(false).show(ctx, |ui| {
        Frame::popup(ui.style()).fill(theme::accent(ui.visuals().dark_mode).gamma_multiply(0.9)).show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(items).color(Color32::WHITE).strong()).wrap_mode(egui::TextWrapMode::Extend));
            if !action.is_empty() {
                ui.add(egui::Label::new(RichText::new(action).color(Color32::WHITE).small()).wrap_mode(egui::TextWrapMode::Extend));
            }
        });
    });
}

/// Yile's own Properties window (a separate OS window). Returns what the user asked for.
#[derive(Default)]
pub struct PropsOut {
    pub close: bool,
    pub apply: bool,
    pub native: bool,
    /// "Change…" next to Opens with.
    pub change_app: bool,
}

pub fn properties_window(ctx: &Context, w: &mut crate::props::PropsWin, drives: &[crate::platform::DriveInfo]) -> PropsOut {
    use crate::ui::util::{format_size, format_time};
    let mut out = PropsOut::default();
    let title = format!("{} Properties", w.name);
    let counts = w.counts.lock().unwrap().clone();
    let drive = w.drive.as_ref().and_then(|d| drives.iter().find(|x| &x.path == d)).cloned();
    // A fixed size: the contents scroll if they ever need more room.
    let closed = detached_fixed(ctx, "yile_props", &title, [440.0, 600.0], |ui| {
      egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(egui::vec2(40.0, 40.0), egui::Sense::hover());
            let first = w.paths.first().cloned().unwrap_or_default();
            // One item that isn't a folder: its own picture, as Explorer shows it (program and shortcut icons,
            // thumbnails). Otherwise, or where there's none, Yile's drawn icon.
            if w.picture.is_none() {
                let img = (w.paths.len() == 1 && first.is_file()).then(|| crate::thumbs::shell_picture(&first, 96)).flatten();
                w.picture = Some(img.map(|img| {
                    let size = [img.width() as usize, img.height() as usize];
                    ui.ctx().load_texture("yile_props_picture", egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()), egui::TextureOptions::LINEAR)
                }));
            }
            if let Some(Some(tex)) = &w.picture {
                let fit = tex.size_vec2() * (r.width() / tex.size_vec2().max_elem()).min(1.0);
                ui.painter().image(tex.id(), egui::Rect::from_center_size(r.center(), fit), egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
            } else {
                let kind = crate::ui::fileicon::kind_of(&first.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default(), first.is_dir());
                crate::ui::fileicon::paint(ui.painter(), r, kind, "", false);
            }
            ui.add(egui::Label::new(RichText::new(&w.name).heading()).truncate());
        });
        ui.separator();
        egui::Grid::new("props_grid").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
            let row = |ui: &mut egui::Ui, k: &str, v: String| {
                ui.label(RichText::new(k).weak());
                ui.add(egui::Label::new(v).wrap());
                ui.end_row();
            };
            row(ui, "Type", w.kind.clone());
            if let Some(app) = w.opens_with.clone() {
                ui.label(RichText::new("Opens with").weak());
                ui.horizontal(|ui| {
                    ui.add(egui::Label::new(app).truncate());
                    // (Linux: Open with > Always open with.)
                    if cfg!(windows) && ui.small_button("Change…").on_hover_text("Pick the app that opens this type of file").clicked() {
                        out.change_app = true;
                    }
                });
                ui.end_row();
            }
            row(ui, "Location", w.location.clone());
            if let Some((width, height)) = w.dimensions {
                row(ui, "Dimensions", format!("{width} × {height}"));
            }
            let size = if counts.done { format!("{}  ({} bytes)", format_size(counts.bytes), counts.bytes) } else { format!("{}  (counting…)", format_size(counts.bytes)) };
            row(ui, "Size", size);
            if w.paths.iter().any(|p| p.is_dir()) || w.paths.len() > 1 {
                row(ui, "Contains", format!("{} files, {} folders{}", counts.files, counts.dirs, if counts.done { "" } else { "…" }));
            }
            if w.paths.len() == 1 {
                row(ui, "Created", format_time(w.created));
                row(ui, "Modified", format_time(w.modified));
                row(ui, "Accessed", format_time(w.accessed));
            }
        });
        if let Some(d) = &drive {
            ui.separator();
            let used = d.total.saturating_sub(d.free);
            ui.label(format!("Used: {}", format_size(used)));
            ui.label(format!("Free: {}", format_size(d.free)));
            ui.label(format!("Capacity: {}", format_size(d.total)));
            if d.total > 0 {
                ui.add(egui::ProgressBar::new(used as f32 / d.total as f32).desired_width(300.0));
            }
        }
        ui.separator();
        ui.label(RichText::new("Attributes").weak());
        ui.horizontal(|ui| {
            ui.checkbox(&mut w.readonly, "Read-only");
            ui.checkbox(&mut w.hidden, "Hidden");
        });
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui.button("OK").clicked() {
                out.apply = true;
                out.close = true;
            }
            if ui.button("Cancel").clicked() {
                out.close = true;
            }
            if ui.add_enabled(w.changed(), egui::Button::new("Apply")).clicked() {
                out.apply = true;
            }
            if cfg!(windows) && ui.button("Windows properties…").on_hover_text("The native dialog: Security, Details, Previous versions").clicked() {
                out.native = true;
            }
        });
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            out.close = true;
        }
      });
    });
    if closed {
        out.close = true;
    }
    out
}
