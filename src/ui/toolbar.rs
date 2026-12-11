use crate::{
    cmd::{Cmd, DragState, DropTarget},
    files::list_subdirs,
    model::ViewMode,
    nav::crumbs,
    ui::{
        dialogs::CrumbMenu,
        glyphs::Glyph,
        menus, theme,
        widgets::icon_button,
    },
    workspace::pane::Pane,
};
use eframe::egui::{self, pos2, text::CCursor, text::CCursorRange, vec2, Color32, FontId, Margin, Rect, Sense, Stroke, Ui};

pub struct BarState<'a> {
    pub path_edit: &'a mut Option<String>,
    pub path_focus: &'a mut bool,
    pub filter_focus: &'a mut bool,
    pub crumb_menu: &'a mut Option<CrumbMenu>,
    pub split: bool,
}

pub fn show(ui: &mut Ui, pane: &mut Pane, st: BarState, cmds: &mut Vec<Cmd>, drag: &mut Option<DragState>) {
    ui.horizontal_centered(|ui| {
        ui.add_space(6.0);
        ui.spacing_mut().item_spacing.x = 4.0;
        if icon_button(ui, Glyph::Back, "Back (Alt+Left)", pane.history.can_back(), false).clicked() {
            cmds.push(Cmd::Back);
        }
        if icon_button(ui, Glyph::Forward, "Forward (Alt+Right)", pane.history.can_forward(), false).clicked() {
            cmds.push(Cmd::Forward);
        }
        if icon_button(ui, Glyph::Up, "Up (Alt+Up)", pane.dir.parent().is_some(), false).clicked() {
            cmds.push(Cmd::Up);
        }
        if icon_button(ui, Glyph::Refresh, "Refresh (F5)", true, false).clicked() {
            cmds.push(Cmd::Refresh);
        }
        ui.add_space(4.0);
        let right_w = 476.0;
        let path_w = (ui.available_width() - right_w).max(180.0);
        pathbar(ui, path_w, pane, st.path_edit, st.path_focus, st.crumb_menu, cmds, drag);
        ui.add_space(6.0);

        let filter_id = egui::Id::new("yile_filter");
        let resp = ui.add(egui::TextEdit::singleline(&mut pane.filter).id(filter_id).hint_text("Filter  (Ctrl+F)").desired_width(150.0).margin(Margin::symmetric(8, 5)));
        if *st.filter_focus {
            resp.request_focus();
            *st.filter_focus = false;
        }
        if resp.changed() {
            pane.dirty = true;
            // Typing restarts the wait; the search begins once the text stops changing for a moment.
            pane.search_changed(std::time::Instant::now(), 300);
        }
        if resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            pane.filter.clear();
            pane.dirty = true;
            pane.search_changed(std::time::Instant::now(), 0);
            resp.surrender_focus();
        }
        let tip = if pane.recursive { "Include subfolders: on\nThe filter searches every folder below this one" } else { "Include subfolders: off\nThe filter only looks in this folder" };
        if icon_button(ui, Glyph::Subfolders, tip, true, pane.recursive).clicked() {
            cmds.push(Cmd::ToggleRecursive);
        }
        ui.add_space(4.0);
        for (m, g) in [(ViewMode::Details, Glyph::Details), (ViewMode::List, Glyph::List), (ViewMode::Icons, Glyph::Icons)] {
            if icon_button(ui, g, m.label(), true, pane.view.mode == m).clicked() {
                cmds.push(Cmd::SetView(m));
            }
        }
        ui.menu_button("View", |ui| menus::view_menu(ui, cmds, &pane.view));
        if icon_button(ui, Glyph::Split, "Split view (F3)", true, st.split).clicked() {
            cmds.push(Cmd::ToggleSplit);
        }
        if icon_button(ui, Glyph::Gear, "Settings", true, false).clicked() {
            cmds.push(Cmd::OpenSettings);
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn pathbar(ui: &mut Ui, width: f32, pane: &Pane, edit: &mut Option<String>, focus: &mut bool, crumb_menu: &mut Option<CrumbMenu>, cmds: &mut Vec<Cmd>, drag: &mut Option<DragState>) {
    let v = ui.visuals().clone();
    let accent = theme::accent(v.dark_mode);
    let (rect, bg) = ui.allocate_exact_size(vec2(width, 30.0), Sense::click());
    ui.painter().rect_filled(rect, 6.0, v.extreme_bg_color);
    ui.painter().rect_stroke(rect, 6.0, Stroke::new(1.0, theme::border(&v)), eframe::egui::StrokeKind::Middle);

    let mut submit: Option<String> = None;
    let mut finish = false;
    if let Some(text) = edit.as_mut() {
        let id = egui::Id::new("yile_path_edit");
        let te = egui::TextEdit::singleline(text).id(id).frame(egui::Frame::NONE).margin(Margin::symmetric(10, 6)).desired_width(rect.width() - 8.0);
        let resp = ui.put(rect.shrink2(vec2(2.0, 0.0)), te);
        if *focus {
            resp.request_focus();
            if let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), id) {
                st.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(text.chars().count()))));
                st.store(ui.ctx(), id);
            }
            *focus = false;
        } else {
            let (enter, esc) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
            if enter {
                submit = Some(text.clone());
                finish = true;
            } else if esc || resp.lost_focus() {
                finish = true;
            }
        }
    }
    if let Some(s) = submit {
        cmds.push(Cmd::NavigateText(s));
    }
    if finish {
        *edit = None;
    }
    if edit.is_some() {
        return;
    }

    let list = crumbs(&pane.dir);
    let font = FontId::proportional(14.0);
    let widths: Vec<f32> = list.iter().map(|c| ui.painter().layout_no_wrap(c.label.clone(), font.clone(), Color32::WHITE).size().x + 14.0).collect();
    let chev = 18.0;
    let avail = rect.width() - 16.0;
    let mut start = list.len();
    let mut used = 0.0;
    while start > 0 {
        let add = widths[start - 1] + chev;
        if used + add > avail - if start > 1 { 28.0 } else { 0.0 } && start < list.len() {
            break;
        }
        used += add;
        start -= 1;
    }
    let mut x = rect.left() + 8.0;
    let ptr = drag.as_ref().and_then(|d| d.ext_pos).or_else(|| ui.input(|i| i.pointer.latest_pos()));
    if start > 0 {
        let r = Rect::from_min_size(pos2(x, rect.top() + 3.0), vec2(24.0, rect.height() - 6.0));
        let resp = ui.interact(r, ui.id().with("crumb_more"), Sense::click());
        if resp.hovered() {
            ui.painter().rect_filled(r, 4.0, theme::hover_fill(&v));
        }
        ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, "…", font.clone(), v.weak_text_color());
        if resp.on_hover_text("Show full path").clicked() {
            *edit = Some(pane.dir.to_string_lossy().into_owned());
            *focus = true;
        }
        x += 26.0;
    }
    let n = list.len();
    for i in start..n {
        let c = &list[i];
        let r = Rect::from_min_size(pos2(x, rect.top() + 3.0), vec2(widths[i], rect.height() - 6.0));
        let resp = ui.interact(r, ui.id().with(("crumb", i)), Sense::click());
        let mut over = false;
        if let (Some(d), Some(p)) = (drag.as_mut(), ptr) {
            if r.contains(p) && d.from_dir != c.path {
                d.hover = Some(DropTarget::Folder(c.path.clone()));
                over = true;
            }
        }
        if resp.hovered() || over {
            ui.painter().rect_filled(r, 4.0, theme::hover_fill(&v));
        }
        if over {
            ui.painter().rect_stroke(r, 4.0, Stroke::new(1.5, accent), eframe::egui::StrokeKind::Middle);
        }
        ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, &c.label, font.clone(), if i == n - 1 { v.strong_text_color() } else { v.text_color() });
        if resp.clicked() {
            cmds.push(Cmd::Navigate(c.path.clone()));
        }
        x += widths[i];
        let cr = Rect::from_min_size(pos2(x, rect.top() + 3.0), vec2(chev, rect.height() - 6.0));
        let cresp = ui.interact(cr, ui.id().with(("crumb_chev", i)), Sense::click());
        if cresp.hovered() {
            ui.painter().rect_filled(cr, 4.0, theme::hover_fill(&v));
        }
        crate::ui::glyphs::paint(ui.painter(), cr.shrink2(vec2(2.0, 5.0)), Glyph::ChevronRight, v.weak_text_color());
        if cresp.clicked() {
            let same = crumb_menu.as_ref().is_some_and(|m| m.path == c.path);
            *crumb_menu = if same {
                None
            } else {
                Some(CrumbMenu { path: c.path.clone(), pos: pos2(cr.left(), rect.bottom() + 2.0), items: list_subdirs(&c.path, 400), opened: ui.ctx().cumulative_pass_nr() })
            };
        }
        x += chev;
    }
    if bg.clicked() {
        *edit = Some(pane.dir.to_string_lossy().into_owned());
        *focus = true;
    }
}
