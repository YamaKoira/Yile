pub mod brackets;
pub mod dialogs;
pub mod fileicon;
pub mod foldericon_dlg;
pub mod glyphs;
pub mod jobs_view;
pub mod landed;
pub mod menus;
pub mod pane_view;
pub mod pathcomplete;
pub mod rename_dlg;
pub mod settings_panel;
pub mod sidebar;
pub mod status;
pub mod tabs;
pub mod theme;
pub mod tint;
pub mod toolbar;
pub mod util;
pub mod widgets;

use crate::{app::YileApp, cmd::Cmd};
use eframe::egui::{self, pos2, vec2, Frame, Rect, Stroke, UiBuilder};

/// A file drag can land in one place only: the first row (folder, sidebar entry...) under the pointer claims it for
/// this frame, and the rest stay unlit. Rows next to each other share an edge, and a pointer exactly on it was inside
/// both, so two folders lit up and the files went into the second one.
pub fn claim_drop(ctx: &egui::Context) -> bool {
    let id = egui::Id::new("yile_drop_claimed");
    let pass = ctx.cumulative_pass_nr();
    if ctx.data(|d| d.get_temp::<u64>(id)) == Some(pass) {
        return false;
    }
    ctx.data_mut(|d| d.insert_temp(id, pass));
    true
}

/// Draws the whole window. Widgets only record what the user asked for in `cmds`; the app executes them afterwards.
pub fn draw(app: &mut YileApp, root: &mut egui::Ui, cmds: &mut Vec<Cmd>) {
    let ctx_owned = root.ctx().clone();
    let ctx = &ctx_owned;
    let v = root.style().visuals.clone();
    // Mounted drives in the sidebar's order: the path bar cycles through them, folders that are one get a badge.
    let drive_points: Vec<std::path::PathBuf> =
        app.sidebar.ordered_drives(&app.drives).into_iter().filter(|d| d.mounted && !d.path.as_os_str().is_empty()).map(|d| d.path).collect();
    if let Some(d) = app.drag.as_mut() {
        d.hover = None;
    }

    if !(app.settings.hide_single_tab_bar && app.ws.tabs.len() == 1) {
        egui::Panel::top("tabs").frame(Frame::NONE.fill(v.faint_bg_color)).exact_size(tabs::BAR_H).show_separator_line(false).show(root, |ui| {
            tabs::show(ui, &app.ws, cmds, &mut app.drag);
        });
    }

    app.jobs.set_keep(app.settings.jobs_keep);
    let jobs_state = app.jobs.tick(app.settings.jobs_always_show && app.settings.copy_engine);
    if jobs_state != crate::jobs::ButtonState::Hidden && app.jobs.any_running() || matches!(jobs_state, crate::jobs::ButtonState::Done) {
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
    let jobs_open = app.jobs.open;
    let jobs_t = jobs_view::reveal(ctx, jobs_state);
    let jobs_done_for = app.jobs.done_for();
    // "Minimal": the jobs live in the bottom bar, not the toolbar.
    let jobs_in_bar = app.settings.copy_engine && app.settings.jobs_in_status_bar;
    let toolbar_jobs_t = if jobs_in_bar { 0.0 } else { jobs_t };
    let toolbar = egui::Panel::top("toolbar").exact_size(46.0).show(root, |ui| {
        let split = app.ws.tab().panes.len() > 1;
        let in_trash = crate::trash::is_trash_dir(&app.ws.pane().dir);
        let in_archive = crate::archfs::is_place(&app.ws.pane().dir);
        let divider_x = (app.pane_rects.len() == 2).then(|| (app.pane_rects[0].right() + app.pane_rects[1].left()) / 2.0);
        let tab = app.ws.tab_mut();
        let active_index = tab.active.min(tab.panes.len() - 1);
        let (left, right) = tab.panes.split_at_mut(1);
        let (pane, other): (&mut crate::workspace::pane::Pane, Option<&crate::workspace::pane::Pane>) = match (split, active_index) {
            (true, 0) => (&mut left[0], right.first()),
            (true, _) => (&mut right[0], left.first()),
            _ => (&mut left[0], None),
        };
        let st = toolbar::BarState { drives: &drive_points, path_edit: &mut app.path_edit, path_focus: &mut app.path_focus, filter_focus: &mut app.filter_focus, crumb_menu: &mut app.crumb_menu, split, templates: &app.templates, in_trash, in_archive, settings_open: app.show_settings, other, active_index, divider_x, jobs: jobs_state, jobs_open, jobs_t: toolbar_jobs_t, jobs_done_for };
        toolbar::show(ui, pane, st, cmds, &mut app.drag);
    });

    let status = egui::Panel::bottom("status").exact_size(26.0).show(root, |ui| {
        let engine_jobs = app.jobs.list.iter().filter(|j| j.running()).count();
        let now = ctx.input(|i| i.time);
        let readout = jobs_in_bar.then(|| jobs_view::BarReadout {
            jobs: &app.jobs,
            state: jobs_state,
            t: jobs_t,
            done_for: jobs_done_for,
            open: jobs_open,
            note: app.status_note.as_ref().map(|(text, at)| (text.as_str(), (now - at) as f32)),
        });
        app.sel_size.update(ctx, app.ws.pane(), app.settings.count_folders);
        status::show(ui, app.ws.pane(), app.sel_size.total(), &app.drives, app.ops_running.saturating_sub(engine_jobs), &app.shreds, readout, cmds);
    });
    app.between_bars = Rect::from_min_max(toolbar.response.rect.left_bottom(), status.response.rect.right_top());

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
        let mut left_w = (usable * ratio).round();
        // Opening the split view: the left pane narrows while the new one slides in from the right edge.
        const OPEN_SECS: f64 = 0.2;
        let open_now = ctx.input(|i| i.time);
        if app.split_opening.is_some_and(|(t, tab)| tab != app.ws.active || n != 2 || open_now - t >= OPEN_SECS) {
            app.split_opening = None;
        }
        let right_w_final = full.width() - left_w - GAP;
        if let Some((t, _)) = app.split_opening {
            let k = ((open_now - t) / OPEN_SECS).clamp(0.0, 1.0) as f32;
            let e = 1.0 - (1.0 - k).powi(3); // ease out
            left_w = egui::lerp(full.width()..=left_w, e).round();
            ctx.request_repaint();
        }
        // Closing the split view: for a moment the remaining pane widens while the closed one slides out.
        const CLOSE_SECS: f64 = 0.2;
        let now = ctx.input(|i| i.time);
        if app.split_closing.as_ref().is_some_and(|c| c.tab != app.ws.active || n != 1 || now - c.started >= CLOSE_SECS) {
            app.split_closing = None;
        }
        // (the remaining pane's rect, the closing pane's rect) while it's animating
        let closing_rects = app.split_closing.as_ref().map(|c| {
            let t = ((now - c.started) / CLOSE_SECS).clamp(0.0, 1.0) as f32;
            let e = 1.0 - (1.0 - t).powi(3); // ease out
            let lw = (usable * c.ratio.clamp(min_ratio, 1.0 - min_ratio)).round();
            let was_left = Rect::from_min_size(full.min, vec2(lw, full.height()));
            let was_right = Rect::from_min_max(pos2(full.left() + lw + GAP, full.top()), full.max);
            if c.left {
                let keep_left = egui::lerp(was_right.left()..=full.left(), e);
                let keep = Rect::from_min_max(pos2(keep_left, full.top()), full.max);
                (keep, was_left.translate(vec2(keep_left - GAP - was_left.right(), 0.0)))
            } else {
                let keep_right = egui::lerp(was_left.right()..=full.right(), e);
                let keep = Rect::from_min_max(full.min, pos2(keep_right, full.bottom()));
                (keep, was_right.translate(vec2(keep_right + GAP - was_right.left(), 0.0)))
            }
        });
        if closing_rects.is_some() {
            ctx.request_repaint();
        }
        for i in 0..n {
            let rect = if let Some((keep, _)) = closing_rects {
                keep
            } else if n == 1 {
                full
            } else if i == 0 {
                Rect::from_min_size(full.min, vec2(left_w, full.height()))
            } else {
                // (While it slides in it keeps its final width, so its contents don't reflow.)
                Rect::from_min_size(pos2(full.left() + left_w + GAP, full.top()), vec2(right_w_final, full.height()))
            };
            app.pane_rects.push(rect);
            let mut child = ui.new_child(UiBuilder::new().max_rect(rect));
            // Each pane is clipped to its own half. Without this both panes' clip rects covered the whole area, so in
            // split view the right pane claimed every drop (files from 7-Zip landed there wherever they were aimed).
            child.set_clip_rect(rect.intersect(full).intersect(ui.clip_rect()));
            let mut env = pane_view::PaneEnv { mounts: &drive_points, cmds: &mut *cmds, drag: &mut app.drag, cut: &app.cut, clip_has_files: app.clip_has_files, metrics: pane_view::Metrics { row_size: app.settings.row_size, icon_size: app.settings.icon_size, step: app.settings.spacing.step(), minimal: app.settings.spacing == crate::settings::Spacing::Minimal, label_chars: app.settings.label_len.chars() }, list_thumbs: app.settings.list_thumbnails && app.settings.thumbnails, sections: &section_titles, in_trash: false, in_archive: false, loose: app.settings.loose_files, launch_drops: app.settings.drop_on_programs, search_view: (!app.settings.search_view_default).then_some(app.settings.search_view), thumbs: if app.settings.thumbnails { Some(&mut app.thumbs) } else { None }, templates: &app.templates, active: i == active, split: n > 1 };
            let pane = &mut app.ws.tab_mut().panes[i];
            env.in_trash = crate::trash::is_trash_dir(&pane.dir);
            env.in_archive = crate::archfs::is_place(&pane.dir);
            if env.in_archive {
                // What's in there isn't on the disk: nothing to look into for thumbnails, marks and icons.
                (env.thumbs, env.loose, env.launch_drops) = (None, false, false);
            }
            let in_archive = env.in_archive;
            let out = pane_view::show(&mut child, pane, &mut env);
            if in_archive {
                // Under the line that says which side is active, in split view.
                let top = if n > 1 { 2.0 } else { 0.0 };
                tint::frame(&child, rect.with_min_y(rect.top() + top), i == active);
            }
            if out.activate {
                new_active = Some(i);
            }
        }
        if let (Some((keep, gone)), Some(c)) = (closing_rects, app.split_closing.as_mut()) {
            // The closing pane as it was, sliding away. It can't be used any more: clicks and drags go nowhere.
            let clip = gone.intersect(full).intersect(ui.clip_rect());
            if clip.width() > 0.5 {
                let mut child = ui.new_child(UiBuilder::new().max_rect(gone));
                child.set_clip_rect(clip);
                child.disable();
                let (mut no_cmds, mut no_drag) = (Vec::new(), None);
                let mut env = pane_view::PaneEnv { mounts: &drive_points, cmds: &mut no_cmds, drag: &mut no_drag, cut: &app.cut, clip_has_files: false, metrics: pane_view::Metrics { row_size: app.settings.row_size, icon_size: app.settings.icon_size, step: app.settings.spacing.step(), minimal: app.settings.spacing == crate::settings::Spacing::Minimal, label_chars: app.settings.label_len.chars() }, list_thumbs: app.settings.list_thumbnails && app.settings.thumbnails, sections: &section_titles, in_trash: false, in_archive: false, loose: app.settings.loose_files, launch_drops: false, search_view: (!app.settings.search_view_default).then_some(app.settings.search_view), thumbs: if app.settings.thumbnails { Some(&mut app.thumbs) } else { None }, templates: &app.templates, active: false, split: true };
                let _ = pane_view::show(&mut child, &mut c.pane, &mut env);
            }
            let x = if c.left { keep.left() - GAP / 2.0 } else { keep.right() + GAP / 2.0 };
            if x > full.left() && x < full.right() {
                ui.painter().line_segment([pos2(x, full.top()), pos2(x, full.bottom())], Stroke::new(1.0_f32, theme::border(&v)));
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
    jobs_view::window(ctx, &mut app.jobs, if app.settings.thumbnails { Some(&mut app.thumbs) } else { None }, cmds);
    dialogs::toasts(ctx, &mut app.toasts);
}
