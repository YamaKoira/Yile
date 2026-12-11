pub mod dialogs;
pub mod fileicon;
pub mod glyphs;
pub mod menus;
pub mod pane_view;
pub mod sidebar;
pub mod status;
pub mod tabs;
pub mod theme;
pub mod toolbar;
pub mod util;
pub mod widgets;

use crate::{app::YileApp, cmd::Cmd};
use eframe::egui::{self, pos2, vec2, Context, Frame, Rect, Stroke, UiBuilder};

/// Draws the whole window. Widgets only record what the user asked for in `cmds`; the app executes them afterwards.
pub fn draw(app: &mut YileApp, ctx: &Context, cmds: &mut Vec<Cmd>) {
    let v = ctx.style().visuals.clone();
    if let Some(d) = app.drag.as_mut() {
        d.hover = None;
    }

    if !(app.settings.hide_single_tab_bar && app.ws.tabs.len() == 1) {
        egui::TopBottomPanel::top("tabs").frame(Frame::none().fill(v.faint_bg_color)).exact_height(36.0).show_separator_line(false).show(ctx, |ui| {
            tabs::show(ui, &app.ws, cmds, &mut app.drag);
        });
    }

    egui::TopBottomPanel::top("toolbar").exact_height(46.0).show(ctx, |ui| {
        let split = app.ws.tab().panes.len() > 1;
        let st = toolbar::BarState { path_edit: &mut app.path_edit, path_focus: &mut app.path_focus, filter_focus: &mut app.filter_focus, crumb_menu: &mut app.crumb_menu, split };
        toolbar::show(ui, app.ws.pane_mut(), st, cmds, &mut app.drag);
    });

    egui::TopBottomPanel::bottom("status").exact_height(26.0).show(ctx, |ui| {
        status::show(ui, app.ws.pane(), &app.drives, app.ops_running, &app.shreds);
    });

    let side = egui::SidePanel::left("sidebar").resizable(true).default_width(app.sidebar_width).width_range(160.0..=420.0).frame(Frame::none().fill(v.panel_fill)).show(ctx, |ui| {
        let current = app.ws.pane().dir.clone();
        let mut env = sidebar::SideEnv { cfg: &mut app.sidebar, drives: &app.drives, current: &current, cmds: &mut *cmds, drag: &mut app.drag, side_drag: &mut app.side_drag, changed: &mut app.sidebar_changed, trash_dirs: &app.trash_dirs, loose: app.settings.loose_files };
        sidebar::show(ui, &mut env);
    });
    app.sidebar_width = side.response.rect.width();

    egui::CentralPanel::default().frame(Frame::none().fill(v.extreme_bg_color)).show(ctx, |ui| {
        let full = ui.max_rect();
        let n = app.ws.tab().panes.len();
        let active = app.ws.tab().active;
        app.pane_rects.clear();
        let section_titles: Vec<String> = app.sidebar.sections.iter().map(|s| if s.kind == crate::sidebar_cfg::SectionKind::Normal { s.title.clone() } else { String::new() }).collect();
        let mut new_active = None;
        for i in 0..n {
            let rect = if n == 1 {
                full
            } else {
                let half = (full.width() - 6.0) / 2.0;
                Rect::from_min_size(pos2(full.left() + i as f32 * (half + 6.0), full.top()), vec2(half, full.height()))
            };
            app.pane_rects.push(rect);
            let mut child = ui.new_child(UiBuilder::new().max_rect(rect));
            let mut env = pane_view::PaneEnv { cmds: &mut *cmds, drag: &mut app.drag, cut: &app.cut, clip_has_files: app.clip_has_files, metrics: pane_view::Metrics { row_size: app.settings.row_size, icon_size: app.settings.icon_size, step: app.settings.spacing.step(), minimal: app.settings.spacing == crate::settings::Spacing::Minimal, label_chars: app.settings.label_len.chars() }, list_thumbs: app.settings.list_thumbnails && app.settings.thumbnails, sections: &section_titles, in_trash: false, loose: app.settings.loose_files, thumbs: if app.settings.thumbnails { Some(&mut app.thumbs) } else { None }, templates: &app.templates, active: i == active, split: n > 1 };
            let pane = &mut app.ws.tab_mut().panes[i];
            env.in_trash = crate::trash::is_trash_dir(&pane.dir);
            let out = pane_view::show(&mut child, pane, &mut env);
            if out.activate {
                new_active = Some(i);
            }
        }
        if n > 1 {
            let x = full.left() + (full.width() - 6.0) / 2.0 + 3.0;
            ui.painter().line_segment([pos2(x, full.top()), pos2(x, full.bottom())], Stroke::new(1.0_f32, theme::border(&v)));
        }
        if let Some(i) = new_active {
            app.ws.tab_mut().active = i;
        }
    });

    dialogs::crumb_menu(ctx, &mut app.crumb_menu, cmds);
    dialogs::toasts(ctx, &mut app.toasts);
}
