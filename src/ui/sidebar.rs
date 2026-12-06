use crate::{
    cmd::{Cmd, DragState, DropTarget},
    nav::drive_key,
    places::{Bookmark, Place, PlaceKind},
    platform::DriveInfo,
    ui::{
        fileicon,
        glyphs::{self, Glyph},
        theme, util,
    },
};
use eframe::egui::{pos2, vec2, Align2, Color32, FontId, Rect, Response, Sense, Stroke, Ui};
use std::path::Path;

pub struct SideData<'a> {
    pub places: &'a [Place],
    pub bookmarks: &'a [Bookmark],
    pub drives: &'a [DriveInfo],
    pub current: &'a Path,
}

fn section(ui: &mut Ui, title: &str) -> Rect {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
    ui.painter().text(pos2(r.left() + 12.0, r.bottom() - 6.0), Align2::LEFT_BOTTOM, title, FontId::proportional(11.5), ui.visuals().weak_text_color());
    r
}

/// Draws one clickable, droppable row. Returns the response and its rect.
fn row(ui: &mut Ui, height: f32, selected: bool, drag: &mut Option<DragState>, target: Option<DropTarget>) -> (Response, Rect) {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    let v = ui.visuals().clone();
    let inner = r.shrink2(vec2(6.0, 1.0));
    let mut over = false;
    if let (Some(d), Some(t), Some(p)) = (drag.as_mut(), target, ui.input(|i| i.pointer.latest_pos())) {
        if r.contains(p) {
            d.hover = Some(t);
            over = true;
        }
    }
    if selected {
        ui.painter().rect_filled(inner, 5.0, theme::select_fill(&v));
    } else if (resp.hovered() && drag.is_none()) || over {
        ui.painter().rect_filled(inner, 5.0, theme::hover_fill(&v));
    }
    if over {
        ui.painter().rect_stroke(inner, 5.0, Stroke::new(1.5, theme::accent(v.dark_mode)));
    }
    (resp, r)
}

pub fn show(ui: &mut Ui, d: &SideData, cmds: &mut Vec<Cmd>, drag: &mut Option<DragState>) {
    let v = ui.visuals().clone();
    let accent = theme::accent(v.dark_mode);
    ui.add_space(4.0);
    egui_scroll(ui, |ui| {
        section(ui, "PLACES");
        for p in d.places {
            let (resp, r) = row(ui, 28.0, d.current == p.path, drag, Some(DropTarget::Folder(p.path.clone())));
            let c = pos2(r.left() + 24.0, r.center().y);
            match p.kind {
                PlaceKind::Home => glyphs::paint(ui.painter(), Rect::from_center_size(c, vec2(18.0, 18.0)), Glyph::Home, accent),
                _ => fileicon::paint(ui.painter(), Rect::from_center_size(c, vec2(18.0, 18.0)), fileicon::Kind::Folder, "", false),
            }
            ui.painter().text(pos2(r.left() + 42.0, r.center().y), Align2::LEFT_CENTER, p.name, FontId::proportional(14.0), v.text_color());
            nav_clicks(&resp, &p.path, cmds);
        }

        let hdr = section(ui, "BOOKMARKS");
        let plus = Rect::from_center_size(pos2(hdr.right() - 18.0, hdr.center().y + 4.0), vec2(20.0, 20.0));
        let pr = ui.interact(plus, ui.id().with("addbm"), Sense::click());
        if pr.hovered() {
            ui.painter().rect_filled(plus, 4.0, theme::hover_fill(&v));
        }
        glyphs::paint(ui.painter(), plus.shrink(4.0), Glyph::Plus, v.weak_text_color());
        if pr.on_hover_text("Bookmark the current folder").clicked() {
            cmds.push(Cmd::AddBookmark(d.current.to_path_buf()));
        }
        if let (Some(dr), Some(p)) = (drag.as_mut(), ui.input(|i| i.pointer.latest_pos())) {
            if hdr.expand2(vec2(0.0, 2.0)).contains(p) {
                dr.hover = Some(DropTarget::Bookmarks);
                ui.painter().rect_stroke(hdr.shrink2(vec2(6.0, 2.0)), 5.0, Stroke::new(1.5, accent));
            }
        }
        if d.bookmarks.is_empty() {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
            ui.painter().text(pos2(r.left() + 14.0, r.center().y), Align2::LEFT_CENTER, "Drag a folder here", FontId::proportional(12.5), v.weak_text_color());
        }
        for (i, b) in d.bookmarks.iter().enumerate() {
            let (resp, r) = row(ui, 28.0, d.current == b.path, drag, Some(DropTarget::Folder(b.path.clone())));
            fileicon::paint(ui.painter(), Rect::from_center_size(pos2(r.left() + 24.0, r.center().y), vec2(18.0, 18.0)), fileicon::Kind::Folder, "", false);
            util::text_elided(ui.painter(), pos2(r.left() + 42.0, r.center().y), r.width() - 54.0, &b.name, FontId::proportional(14.0), v.text_color());
            nav_clicks(&resp, &b.path, cmds);
            resp.context_menu(|ui| {
                if ui.button("Open in new tab").clicked() {
                    cmds.push(Cmd::OpenInNewTab(b.path.clone()));
                    ui.close_menu();
                }
                if ui.button("Remove bookmark").clicked() {
                    cmds.push(Cmd::RemoveBookmark(i));
                    ui.close_menu();
                }
            });
        }

        section(ui, "DRIVES");
        for dr in d.drives {
            let here = drive_key(d.current) == drive_key(&dr.path);
            let (resp, r) = row(ui, 46.0, here, drag, Some(DropTarget::Folder(dr.path.clone())));
            glyphs::paint(ui.painter(), Rect::from_center_size(pos2(r.left() + 24.0, r.top() + 17.0), vec2(20.0, 20.0)), Glyph::Drive, accent);
            let letter = dr.path.to_string_lossy().trim_end_matches(['\\', '/']).to_owned();
            let label = if dr.label.is_empty() { if dr.removable { "Removable Disk".to_owned() } else { "Local Disk".to_owned() } } else { dr.label.clone() };
            util::text_elided(ui.painter(), pos2(r.left() + 42.0, r.top() + 16.0), r.width() - 54.0, &format!("{label} ({letter})"), FontId::proportional(14.0), v.text_color());
            if dr.total > 0 {
                let used = (dr.total - dr.free.min(dr.total)) as f32 / dr.total as f32;
                let bar = Rect::from_min_size(pos2(r.left() + 42.0, r.top() + 29.0), vec2(r.width() - 58.0, 4.0));
                ui.painter().rect_filled(bar, 2.0, theme::border(&v));
                let col = if used > 0.9 { Color32::from_rgb(226, 84, 84) } else { accent };
                ui.painter().rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * used, 4.0)), 2.0, col);
                ui.painter().text(pos2(r.left() + 42.0, r.top() + 41.0), Align2::LEFT_CENTER, format!("{} free of {}", util::format_size(dr.free), util::format_size(dr.total)), FontId::proportional(11.5), v.weak_text_color());
            }
            nav_clicks(&resp, &dr.path, cmds);
            resp.context_menu(|ui| {
                if ui.button("Open in new tab").clicked() {
                    cmds.push(Cmd::OpenInNewTab(dr.path.clone()));
                    ui.close_menu();
                }
                if ui.button("Properties").clicked() {
                    cmds.push(Cmd::Properties(vec![dr.path.clone()]));
                    ui.close_menu();
                }
            });
        }
    });
}

fn nav_clicks(resp: &Response, path: &Path, cmds: &mut Vec<Cmd>) {
    if resp.clicked() {
        cmds.push(Cmd::Navigate(path.to_path_buf()));
    }
    if resp.middle_clicked() {
        cmds.push(Cmd::OpenInNewTab(path.to_path_buf()));
    }
}

fn egui_scroll(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    eframe::egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        add(ui);
    });
}
