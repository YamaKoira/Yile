use crate::{
    cmd::{Cmd, DragState, DropTarget},
    ui::{
        glyphs::{self, Glyph},
        theme, util,
    },
    workspace::Workspace,
};
use eframe::egui::{pos2, vec2, Color32, FontId, Rect, Sense, Stroke, Ui};

pub fn show(ui: &mut Ui, ws: &Workspace, cmds: &mut Vec<Cmd>, drag: &mut Option<DragState>) {
    let v = ui.visuals().clone();
    let accent = theme::accent(v.dark_mode);
    let bar = ui.available_rect_before_wrap();
    let n = ws.tabs.len();
    let plus_w = 32.0;
    let tab_w = ((bar.width() - plus_w - 12.0) / n as f32).clamp(70.0, 210.0);
    let pointer = ui.input(|i| i.pointer.latest_pos());
    let mut x = bar.left() + 6.0;
    let h = 32.0;
    let strip = Rect::from_min_size(bar.min, vec2(bar.width(), h));
    ui.allocate_rect(strip, Sense::hover());
    let empty = ui.interact(strip, ui.id().with("tabbar_bg"), Sense::click());
    if empty.double_clicked() {
        cmds.push(Cmd::NewTab);
    }
    for (i, tab) in ws.tabs.iter().enumerate() {
        let r = Rect::from_min_size(pos2(x, bar.top() + 4.0), vec2(tab_w - 2.0, h - 4.0));
        x += tab_w;
        let resp = ui.interact(r, ui.id().with(("tab", tab.id)), Sense::click());
        let active = i == ws.active;
        let fill = if active { v.extreme_bg_color } else if resp.hovered() { theme::hover_fill(&v) } else { Color32::TRANSPARENT };
        ui.painter().rect_filled(r, eframe::egui::Rounding { nw: 7.0, ne: 7.0, sw: 0.0, se: 0.0 }, fill);
        if active {
            ui.painter().rect_filled(Rect::from_min_size(r.min, vec2(r.width(), 2.0)), 0.0, accent);
        }
        let dir = tab.pane().dir.clone();
        let drag_ptr = drag.as_ref().and_then(|d| d.ext_pos).or(pointer);
        if let (Some(d), Some(p)) = (drag.as_mut(), drag_ptr) {
            if r.contains(p) && d.from_dir != dir {
                d.hover = Some(DropTarget::Folder(dir.clone()));
                ui.painter().rect_stroke(r, 5.0, Stroke::new(1.5_f32, accent));
            }
        }
        let close_rect = Rect::from_center_size(pos2(r.right() - 14.0, r.center().y), vec2(18.0, 18.0));
        let show_close = active || resp.hovered();
        util::text_elided(ui.painter(), pos2(r.left() + 12.0, r.center().y + 1.0), r.width() - if show_close { 40.0 } else { 22.0 }, &tab.title(), FontId::proportional(13.5), if active { v.text_color() } else { v.weak_text_color() });
        if show_close {
            let cr = ui.interact(close_rect, ui.id().with(("tabclose", tab.id)), Sense::click());
            if cr.hovered() {
                ui.painter().rect_filled(close_rect, 4.0, theme::hover_fill(&v));
            }
            glyphs::paint(ui.painter(), close_rect.shrink(2.0), Glyph::Close, v.weak_text_color());
            if cr.clicked() {
                cmds.push(Cmd::CloseTab(i));
            }
        }
        if resp.clicked() && !resp.dragged() {
            cmds.push(Cmd::SelectTab(i));
        }
        if resp.middle_clicked() {
            cmds.push(Cmd::CloseTab(i));
        }
        let full = dir.to_string_lossy().into_owned();
        resp.clone().on_hover_text(full);
        resp.context_menu(|ui| {
            if ui.button("Duplicate tab").clicked() {
                cmds.push(Cmd::DuplicateTab(i));
                ui.close_menu();
            }
            if ui.add_enabled(n > 1, eframe::egui::Button::new("Move to new window")).clicked() {
                cmds.push(Cmd::DetachTab(i));
                ui.close_menu();
            }
            if ui.button("Close tab").clicked() {
                cmds.push(Cmd::CloseTab(i));
                ui.close_menu();
            }
            if ui.add_enabled(n > 1, eframe::egui::Button::new("Close other tabs")).clicked() {
                cmds.push(Cmd::CloseOtherTabs(i));
                ui.close_menu();
            }
            if ui.add_enabled(!ws.closed.is_empty(), eframe::egui::Button::new("Reopen closed tab")).clicked() {
                cmds.push(Cmd::ReopenTab);
                ui.close_menu();
            }
        });
    }
    let pr = Rect::from_min_size(pos2(x + 2.0, bar.top() + 6.0), vec2(28.0, 26.0));
    let pr_resp = ui.interact(pr, ui.id().with("newtab"), Sense::click());
    if pr_resp.hovered() {
        ui.painter().rect_filled(pr, 5.0, theme::hover_fill(&v));
    }
    glyphs::paint(ui.painter(), pr.shrink(5.0), Glyph::Plus, v.text_color());
    if pr_resp.on_hover_text("New tab (Ctrl+T)").clicked() {
        cmds.push(Cmd::NewTab);
    }
}
