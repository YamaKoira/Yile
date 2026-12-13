pub mod dialogs;
pub mod fileicon;
pub mod foldericon_dlg;
pub mod glyphs;
pub mod menus;
pub mod pane_view;
pub mod rename_dlg;
pub mod sidebar;
pub mod status;
pub mod tabs;
pub mod theme;
pub mod toolbar;
pub mod util;
pub mod widgets;

use crate::{app::YileApp, cmd::Cmd};
use eframe::egui::{self, pos2, vec2, Frame, Rect, Stroke, UiBuilder};

/// Draws the whole window. Widgets only record what the user asked for in `cmds`; the app executes them afterwards.
pub fn draw(app: &mut YileApp, root: &mut egui::Ui, cmds: &mut Vec<Cmd>) {
    let ctx_owned = root.ctx().clone();
    let ctx = &ctx_owned;
    let v = root.style().visuals.clone();
    if let Some(d) = app.drag.as_mut() {
        d.hover = None;
    }

    if !(app.settings.hide_single_tab_bar && app.ws.tabs.len() == 1) {
        egui::Panel::top("tabs").frame(Frame::NONE.fill(v.faint_bg_color)).exact_size(tabs::BAR_H).show_separator_line(false).show(root, |ui| {
            tabs::show(ui, &app.ws, cmds, &mut app.drag);
        });
    }

    egui::Panel::top("toolbar").exact_size(46.0).show(root, |ui| {
        let split = app.ws.tab().panes.len() > 1;
        let in_trash = crate::trash::is_trash_dir(&app.ws.pane().dir);
        let st = toolbar::BarState { path_edit: &mut app.path_edit, path_focus: &mut app.path_focus, filter_focus: &mut app.filter_focus, crumb_menu: &mut app.crumb_menu, split, templates: &app.templates, in_trash };
        toolbar::show(ui, app.ws.pane_mut(), st, cmds, &mut app.drag);
    });

    egui::Panel::bottom("status").exact_size(26.0).show(root, |ui| {
        status::show(ui, app.ws.pane(), &app.drives, app.ops_running, &app.shreds, cmds);
    });

    let side = egui::Panel::left("sidebar").resizable(true).default_size(app.sidebar_width).size_range(160.0..=420.0).frame(Frame::NONE.fill(v.panel_fill)).show(root, |ui| {
        let current = app.ws.pane().dir.clone();
        let mut env = sidebar::SideEnv { cfg: &mut app.sidebar, drives: &app.drives, current: &current, cmds: &mut *cmds, drag: &mut app.drag, side_drag: &mut app.side_drag, changed: &mut app.sidebar_changed, trash_dirs: &app.trash_dirs, loose: app.settings.loose_files, launch_drops: app.settings.drop_on_programs };
        sidebar::show(ui, &mut env);
    });
    app.sidebar_width = side.response.rect.width();

    egui::CentralPanel::default().frame(Frame::NONE.fill(v.extreme_bg_color)).show(root, |ui| {
        let full = ui.max_rect();
        let n = app.ws.tab().panes.len();
        let active = app.ws.tab().active;
        app.pane_rects.clear();
        let section_titles: Vec<String> = app.sidebar.sections.iter().map(|s| if s.kind == crate::sidebar_cfg::SectionKind::Normal { s.title.clone() } else { String::new() }).collect();
        let mut new_active = None;
        // Split view: the divider between the panes can be dragged (double-click: back to halves).
        const GAP: f32 = 6.0;
        const MIN_PANE: f32 = 180.0;
        let usable = (full.width() - GAP).max(1.0);
        let min_ratio = (MIN_PANE / usable).min(0.5);
        let ratio = app.split_ratio.clamp(min_ratio, 1.0 - min_ratio);
        let left_w = (usable * ratio).round();
        for i in 0..n {
            let rect = if n == 1 {
                full
            } else if i == 0 {
                Rect::from_min_size(full.min, vec2(left_w, full.height()))
            } else {
                Rect::from_min_max(pos2(full.left() + left_w + GAP, full.top()), full.max)
            };
            app.pane_rects.push(rect);
            let mut child = ui.new_child(UiBuilder::new().max_rect(rect));
            // Each pane is clipped to its own half. Without this both panes' clip rects covered the whole area, so in
            // split view the right pane claimed every drop (files from 7-Zip landed there wherever they were aimed).
            child.set_clip_rect(rect.intersect(ui.clip_rect()));
            let mut env = pane_view::PaneEnv { cmds: &mut *cmds, drag: &mut app.drag, cut: &app.cut, clip_has_files: app.clip_has_files, metrics: pane_view::Metrics { row_size: app.settings.row_size, icon_size: app.settings.icon_size, step: app.settings.spacing.step(), minimal: app.settings.spacing == crate::settings::Spacing::Minimal, label_chars: app.settings.label_len.chars() }, list_thumbs: app.settings.list_thumbnails && app.settings.thumbnails, sections: &section_titles, in_trash: false, loose: app.settings.loose_files, launch_drops: app.settings.drop_on_programs, search_view: (!app.settings.search_view_default).then_some(app.settings.search_view), thumbs: if app.settings.thumbnails { Some(&mut app.thumbs) } else { None }, templates: &app.templates, active: i == active, split: n > 1 };
            let pane = &mut app.ws.tab_mut().panes[i];
            env.in_trash = crate::trash::is_trash_dir(&pane.dir);
            let out = pane_view::show(&mut child, pane, &mut env);
            if out.activate {
                new_active = Some(i);
            }
        }
        if n > 1 {
            let x = full.left() + left_w + GAP / 2.0;
            let grip = Rect::from_center_size(pos2(x, full.center().y), vec2(GAP + 4.0, full.height()));
            let resp = ui.interact(grip, egui::Id::new("yile_split_divider"), egui::Sense::click_and_drag());
            let resp = resp.on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
            if resp.dragged() {
                if let Some(p) = resp.interact_pointer_pos() {
                    app.split_ratio = ((p.x - GAP / 2.0 - full.left()) / usable).clamp(min_ratio, 1.0 - min_ratio);
                }
            } else if resp.double_clicked() {
                app.split_ratio = 0.5;
            }
            let active_line = resp.hovered() || resp.dragged();
            let stroke = if active_line { Stroke::new(2.0_f32, theme::accent(v.dark_mode)) } else { Stroke::new(1.0_f32, theme::border(&v)) };
            ui.painter().line_segment([pos2(x, full.top()), pos2(x, full.bottom())], stroke);
        }
        if let Some(i) = new_active {
            app.ws.tab_mut().active = i;
        }
    });

    dialogs::crumb_menu(ctx, &mut app.crumb_menu, cmds);
    dialogs::toasts(ctx, &mut app.toasts);
}
