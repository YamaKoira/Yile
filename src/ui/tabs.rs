use crate::{
    cmd::{Cmd, DragState, DropTarget},
    ui::{
        glyphs::{self, Glyph},
        theme, util,
    },
    workspace::Workspace,
};
use eframe::egui::{pos2, vec2, Color32, FontId, Rect, Sense, Stroke, Ui};

/// The tab bar's height. The tabs reach its bottom edge, so the active one joins the toolbar under it.
pub const BAR_H: f32 = 30.0;

pub fn show(ui: &mut Ui, ws: &Workspace, cmds: &mut Vec<Cmd>, drag: &mut Option<DragState>) {
    let v = ui.visuals().clone();
    let accent = theme::accent(v.dark_mode);
    let bar = ui.available_rect_before_wrap();
    let n = ws.tabs.len();
    let plus_w = 30.0;
    let tab_w = ((bar.width() - plus_w - 12.0) / n as f32).clamp(70.0, 210.0);
    let pointer = ui.input(|i| i.pointer.latest_pos());
    let mut x = bar.left() + 6.0;
    let h = BAR_H;
    // The active tab has the toolbar's colour (egui panels are filled with panel_fill), so the two read as one piece.
    let joined = v.panel_fill;
    let divider = v.weak_text_color().gamma_multiply(0.35);
    let hovered_tab = pointer.and_then(|p| {
        (p.y >= bar.top() && p.y <= bar.top() + h && p.x >= bar.left() + 6.0).then(|| ((p.x - bar.left() - 6.0) / tab_w) as usize).filter(|&k| k < n)
    });
    let strip = Rect::from_min_size(bar.min, vec2(bar.width(), h));
    ui.allocate_rect(strip, Sense::hover());
    let empty = ui.interact(strip, ui.id().with("tabbar_bg"), Sense::click());
    if empty.double_clicked() {
        cmds.push(Cmd::NewTab);
    }
    for (i, tab) in ws.tabs.iter().enumerate() {
        // From 4 px below the top right down to the bar's bottom edge: no gap above the toolbar.
        let r = Rect::from_min_size(pos2(x, bar.top() + 4.0), vec2(tab_w, h - 4.0));
        x += tab_w;
        let resp = ui.interact(r, ui.id().with(("tab", tab.id)), Sense::click_and_drag());
        let active = i == ws.active;
        let over_tab = hovered_tab == Some(i);
        let fill = if active { joined } else if over_tab { theme::hover_fill(&v) } else { Color32::TRANSPARENT };
        let shape = Rect::from_min_max(r.min, pos2(r.right() - 1.0, r.bottom()));
        ui.painter().rect_filled(shape, eframe::egui::CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 }, fill);
        // An archive's tab has the line in its own colour, fainter while it isn't the open one.
        let line = if crate::archfs::is_place(&tab.pane().dir) { Some(crate::ui::tint::archive(v.dark_mode).gamma_multiply(if active { 1.0 } else { 0.6 })) } else { active.then_some(accent) };
        if let Some(line) = line {
            ui.painter().rect_filled(Rect::from_min_size(shape.min + vec2(4.0, 0.0), vec2(shape.width() - 8.0, 2.0)), 1.0, line);
        }
        // A thin divider after a tab, unless the active or hovered tab is on either side of it (as in browsers).
        let next = i + 1;
        if next < n && !active && !over_tab && ws.active != next && hovered_tab != Some(next) {
            let dx = r.right() - 0.5;
            ui.painter().line_segment([pos2(dx, r.top() + 6.0), pos2(dx, r.bottom() - 6.0)], Stroke::new(1.0_f32, divider));
        }
        let dir = tab.pane().dir.clone();
        let drag_ptr = drag.as_ref().and_then(|d| d.ext_pos).or(pointer);
        if let (Some(d), Some(p)) = (drag.as_mut(), drag_ptr) {
            if r.contains(p) && d.from_dir != dir {
                d.hover = Some(DropTarget::Folder(dir.clone()));
                ui.painter().rect_stroke(r, 5.0, Stroke::new(1.5_f32, accent), eframe::egui::StrokeKind::Middle);
            }
        }
        let close_rect = Rect::from_center_size(pos2(r.right() - 14.0, r.center().y + 1.0), vec2(16.0, 16.0));
        // Whether the pointer is over the tab at all: once it's on the X, the X has the hover, not the tab, and asking
        // `resp.hovered()` made the X vanish before it could be clicked on inactive tabs.
        let show_close = active || pointer.is_some_and(|p| r.contains(p));
        let title = tab.title();
        let folder_color = crate::foldericons::color_periodic(&dir);
        let plain = if active { v.text_color() } else { v.weak_text_color() };
        let look = match crate::colorrules::style_for(&dir, &title, true) {
            // Colour rules' parts and turns: inactive tabs fade them like a folder colour.
            Some(style) => util::NameLook::new(folder_color.unwrap_or(plain), plain, Some(style)).faded(if active { 1.0 } else { 0.7 }),
            None => util::NameLook::new(
                match folder_color {
                    Some(c) if active => c,
                    Some(c) => c.gamma_multiply(0.7),
                    None => plain,
                },
                plain,
                None,
            ),
        };
        util::look_elided(ui.painter(), pos2(r.left() + 11.0, r.center().y + 1.0), r.width() - if show_close { 36.0 } else { 20.0 }, &title, FontId::proportional(13.0), &look, false);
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
        drag_out(ui, &resp, strip, &tab.title(), i, n, tab_w, bar.left() + 6.0, cmds);
        let full = dir.to_string_lossy().into_owned();
        resp.clone().on_hover_text(full);
        crate::ui::widgets::context_menu(&resp, |ui| {
            if ui.button("Duplicate tab").clicked() {
                cmds.push(Cmd::DuplicateTab(i));
                ui.close();
            }
            if ui.add_enabled(n > 1, eframe::egui::Button::new("Move to new window")).clicked() {
                cmds.push(Cmd::DetachTab(i));
                ui.close();
            }
            if ui.button("Close tab").clicked() {
                cmds.push(Cmd::CloseTab(i));
                ui.close();
            }
            if ui.add_enabled(n > 1, eframe::egui::Button::new("Close other tabs")).clicked() {
                cmds.push(Cmd::CloseOtherTabs(i));
                ui.close();
            }
            if ui.add_enabled(!ws.closed.is_empty(), eframe::egui::Button::new("Reopen closed tab")).clicked() {
                cmds.push(Cmd::ReopenTab);
                ui.close();
            }
        });
    }
    let pr = Rect::from_center_size(pos2(x + 15.0, bar.top() + 4.0 + (h - 4.0) / 2.0), vec2(24.0, 22.0));
    let pr_resp = ui.interact(pr, ui.id().with("newtab"), Sense::click());
    if pr_resp.hovered() {
        ui.painter().rect_filled(pr, 5.0, theme::hover_fill(&v));
    }
    glyphs::paint(ui.painter(), pr.shrink(5.0), Glyph::Plus, v.text_color());
    if pr_resp.on_hover_text("New tab (Ctrl+T)").clicked() {
        cmds.push(Cmd::NewTab);
    }
}

/// Drag a tab off the tab bar (anywhere: further down the window, or outside it) and let go: it opens in a new window
/// at that spot, like browser tabs. A label follows the pointer while dragging.
/// Along the tab bar it slides the tab to a new place instead, with a marker showing where it will land.
#[allow(clippy::too_many_arguments)]
fn drag_out(ui: &Ui, resp: &eframe::egui::Response, strip: Rect, title: &str, i: usize, n: usize, tab_w: f32, first_x: f32, cmds: &mut Vec<Cmd>) {
    use eframe::egui::{Id, LayerId, Order};
    let key = resp.id.with("drag_out_pos");
    if resp.dragged() {
        // The pointer can be outside the window by now; keep the last place it was seen.
        if let Some(p) = ui.input(|i| i.pointer.latest_pos()) {
            ui.data_mut(|d| d.insert_temp(key, p));
        }
    }
    let Some(p) = ui.data(|d| d.get_temp::<eframe::egui::Pos2>(key)) else { return };
    let away = !strip.expand(24.0).contains(p);
    // The gap (0..=n) the pointer is nearest to, while sliding along the bar.
    let gap = (((p.x - first_x) / tab_w).round().max(0.0) as usize).min(n);
    // Taking tab i out first shifts the later gaps down by one; dropping next to itself changes nothing.
    let target = if gap > i { gap - 1 } else { gap };
    if resp.dragged() && !away && target != i {
        let x = first_x + gap as f32 * tab_w - 1.0;
        let painter = ui.ctx().layer_painter(LayerId::new(Order::Foreground, Id::new("yile_tab_slot")));
        painter.rect_filled(Rect::from_min_max(eframe::egui::pos2(x - 1.5, strip.top() + 5.0), eframe::egui::pos2(x + 1.5, strip.bottom() - 2.0)), 1.5, theme::accent(ui.visuals().dark_mode));
    }
    if resp.dragged() {
        let painter = ui.ctx().layer_painter(LayerId::new(Order::Tooltip, Id::new("yile_tab_drag")));
        let v = ui.visuals();
        let text = if !away {
            title.to_owned()
        } else if n > 1 {
            format!("{title}  →  new window")
        } else {
            format!("{title}  (the only tab)")
        };
        let galley = painter.layout_no_wrap(text, FontId::proportional(13.0), v.text_color());
        let rect = Rect::from_min_size(p + vec2(14.0, 10.0), galley.size() + vec2(16.0, 8.0));
        painter.rect_filled(rect, 6.0, v.extreme_bg_color);
        painter.rect_stroke(rect, 6.0, Stroke::new(1.0_f32, theme::accent(v.dark_mode)), eframe::egui::StrokeKind::Middle);
        painter.galley(rect.min + vec2(8.0, 4.0), galley, v.text_color());
    }
    if resp.drag_stopped() {
        ui.data_mut(|d| d.remove::<eframe::egui::Pos2>(key));
        if !away && target != i {
            cmds.push(Cmd::MoveTab(i, target));
        } else if away && n > 1 {
            // Screen position: the window's own corner plus where the pointer is inside it.
            let origin = ui.input(|i| i.viewport().outer_rect).map(|r| r.min).unwrap_or_default();
            cmds.push(Cmd::DetachTabAt(i, [origin.x + p.x - 40.0, origin.y + p.y - 20.0]));
        }
    }
}
