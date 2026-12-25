use crate::{
    cmd::{Cmd, DragState, DropTarget},
    files::list_subdirs,
    model::ViewMode,
    nav::crumbs,
    ui::{
        dialogs::CrumbMenu,
        glyphs::Glyph,
        menus, pathcomplete, theme, util,
        widgets::{icon_button, icon_button_id},
    },
    workspace::pane::Pane,
};
use eframe::egui::{self, pos2, text::CCursor, text::CCursorRange, vec2, Color32, FontId, Margin, Rect, Sense, Stroke, Ui};

pub struct BarState<'a> {
    /// Mounted drives in sidebar order (scrolling a root entry cycles them; mount points get a drive mark).
    pub drives: &'a [std::path::PathBuf],
    pub path_edit: &'a mut Option<String>,
    pub path_focus: &'a mut bool,
    pub filter_focus: &'a mut bool,
    pub crumb_menu: &'a mut Option<CrumbMenu>,
    pub split: bool,
    pub templates: &'a [(String, std::path::PathBuf)],
    pub in_trash: bool,
    /// Inside an archive: nothing new can be made there.
    pub in_archive: bool,
    pub settings_open: bool,
    /// Split view: the other pane (its path gets its own bar) and which pane is active (0 = left).
    pub other: Option<&'a Pane>,
    pub active_index: usize,
    /// Split view: where the divider between the panes is (last frame), so the two bars split above it.
    pub divider_x: Option<f32>,
    /// The jobs button (copy engine): hidden unless something has been running a while.
    pub jobs: crate::jobs::ButtonState,
    pub jobs_open: bool,
    /// How far the button has slid in (0..1).
    pub jobs_t: f32,
    /// Seconds since the last job ended (the check mark draws itself).
    pub jobs_done_for: f32,
}

/// Width of the filter field when open.
const FILTER_W: f32 = 240.0;
/// The path bar never gets narrower than this; past it, buttons move into the "…" menu.
const MIN_PATH: f32 = 120.0;
const BTN: f32 = 30.0;

fn view_glyph(m: ViewMode) -> Glyph {
    match m {
        ViewMode::Details => Glyph::Details,
        ViewMode::List => Glyph::List,
        ViewMode::Icons => Glyph::Icons,
    }
}

/// Back, Forward, Up, Refresh, + | path bar | filter, view | split, settings. When the window is narrow the view
/// button drops its label first; then it and the split button move into a "…" menu, so nothing hides behind the
/// edge.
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
        let plus = icon_button(ui, Glyph::Plus, "New folder or file", !st.in_trash && !st.in_archive, false);
        egui::Popup::menu(&plus).show(|ui| {
            ui.set_min_width(200.0);
            menus::new_items(ui, cmds, st.templates);
        });
        ui.add_space(4.0);

        // What fits on the right decides how wide the path bar can be.
        let filter_open = filter_is_open(ui, pane, *st.filter_focus);
        // Settings > "Include subfolders when the filter opens": each time the box opens (Ctrl+F or a click), the
        // subfolder toggle starts the way the setting says; it can still be flipped by hand while it's open.
        let was_open_id = filter_open_id(pane).with("was_open");
        let was_open = ui.data(|d| d.get_temp::<bool>(was_open_id)).unwrap_or(false);
        if filter_open && !was_open && pane.filter.is_empty() {
            let want = crate::workspace::pane::SEARCH_SUBFOLDERS_DEFAULT.load(std::sync::atomic::Ordering::Relaxed);
            if pane.recursive != want {
                pane.recursive = want;
                pane.dirty = true;
            }
        }
        ui.data_mut(|d| d.insert_temp(was_open_id, filter_open));
        // The field slides open, and slides shut again when it closes empty.
        let slide = ui.ctx().animate_bool_with_time(filter_open_id(pane).with("slide"), filter_open, 0.14);
        let filter_w = BTN + (FILTER_W - BTN) * slide;
        let filter_closing = !filter_open && slide > 0.0;
        let label = pane.view.mode.label();
        let label_w = ui.painter().layout_no_wrap(label.to_owned(), FontId::proportional(14.0), Color32::WHITE).size().x;
        let views_full = 8.0 + 18.0 + 6.0 + label_w + 6.0 + 12.0 + 8.0;
        let views_small = 8.0 + 18.0 + 4.0 + 12.0 + 6.0;
        let gaps = 6.0 + 4.0 + 4.0 + 4.0 + 10.0;
        let avail = ui.available_width();
        let jobs_w = (BTN + 4.0) * st.jobs_t;
        let need = |views: f32| filter_w + jobs_w + views + BTN * 2.0 + gaps;
        let (views_w, overflow) = if avail - need(views_full) >= MIN_PATH {
            (Some(views_full), false)
        } else if avail - need(views_small) >= MIN_PATH {
            (Some(views_small), false)
        } else {
            (None, true)
        };
        let right_w = if overflow { filter_w + jobs_w + BTN * 2.0 + gaps } else { need(views_w.unwrap_or(0.0)) };
        let path_w = (avail - right_w).max(MIN_PATH);
        if let Some(other) = st.other {
            // Split view: one bar per pane, split above the panes' divider when it fits.
            const GAP: f32 = 6.0;
            let x0 = ui.cursor().left();
            let half = ((path_w - GAP) / 2.0).floor();
            let left_w = st.divider_x.map_or(half, |x| (x - GAP / 2.0 - x0).floor()).clamp(MIN_PATH / 2.0, (path_w - GAP - MIN_PATH / 2.0).max(MIN_PATH / 2.0));
            let widths = [left_w, (path_w - GAP - left_w).max(MIN_PATH / 2.0)];
            for i in 0..2 {
                if i == 1 {
                    ui.add_space(GAP);
                }
                let active = i == st.active_index;
                let p: &Pane = if active { &*pane } else { other };
                if active {
                    let r = ui.push_id(("yile_pathbar", i), |ui| pathbar(ui, widths[i], p, st.drives, st.path_edit, st.path_focus, st.crumb_menu, cmds, drag)).inner;
                    underline(ui, r);
                } else {
                    // The other pane's bar: anything done here first makes that pane the active one.
                    let (mut edit, mut focus, mut local) = (None, false, Vec::new());
                    let r = ui.push_id(("yile_pathbar", i), |ui| pathbar(ui, widths[i], p, st.drives, &mut edit, &mut focus, st.crumb_menu, &mut local, drag)).inner;
                    let pressed = ui.input(|inp| inp.pointer.any_pressed() && inp.pointer.interact_pos().is_some_and(|q| r.contains(q)));
                    if pressed || edit.is_some() || !local.is_empty() {
                        cmds.push(Cmd::FocusPane(i));
                    }
                    cmds.extend(local);
                    if edit.is_some() {
                        *st.path_edit = edit;
                        *st.path_focus = true;
                    }
                }
            }
        } else {
            pathbar(ui, path_w, pane, st.drives, st.path_edit, st.path_focus, st.crumb_menu, cmds, drag);
        }
        ui.add_space(6.0);

        filter_box(ui, pane, st.filter_focus, cmds, filter_open, filter_closing, filter_w);
        ui.add_space(4.0);
        // Jobs sit right of the filter: the filter grows to the left, so this button never moves.
        if st.jobs_t > 0.0 {
            crate::ui::jobs_view::button(ui, st.jobs, st.jobs_t, st.jobs_done_for, st.jobs_open, cmds);
            ui.add_space(4.0 * st.jobs_t);
        }
        if let Some(w) = views_w {
            views_button(ui, pane, cmds, w, w >= views_full);
        }

        // Split and Settings sit in the far right corner.
        let tail = BTN * 2.0 + 4.0 + 6.0;
        let pad = ui.available_width() - tail;
        if pad > 0.0 {
            ui.add_space(pad);
        }
        if overflow {
            let more = icon_button_id(ui, egui::Id::new("yile_tb_more"), Glyph::More, "View, sorting and split view", true, false);
            egui::Popup::menu(&more).show(|ui| menus::view_menu(ui, cmds, &pane.view, Some(st.split)));
        } else if icon_button_id(ui, egui::Id::new("yile_tb_split"), Glyph::Split, "Split view (F3)", true, st.split).clicked() {
            cmds.push(Cmd::ToggleSplit);
        }
        if icon_button_id(ui, egui::Id::new("yile_tb_gear"), Glyph::Gear, "Settings", true, st.settings_open).clicked() {
            cmds.push(Cmd::OpenSettings);
        }
    });
}

fn filter_open_id(pane: &Pane) -> egui::Id {
    egui::Id::new(("yile_filter_open", pane.id))
}

/// The filter shows as a magnifier until it's used; with text in it, it stays open.
fn filter_is_open(ui: &Ui, pane: &Pane, focus_asked: bool) -> bool {
    focus_asked || !pane.filter.is_empty() || ui.data(|d| d.get_temp::<bool>(filter_open_id(pane))).unwrap_or(false)
}

fn filter_box(ui: &mut Ui, pane: &mut Pane, filter_focus: &mut bool, cmds: &mut Vec<Cmd>, open: bool, closing: bool, width: f32) {
    let open_id = filter_open_id(pane);
    if closing {
        // Sliding shut: just the empty field shrinking back to the magnifier (a click opens it again).
        let v = ui.visuals().clone();
        let (rect, resp) = ui.allocate_exact_size(vec2(width, 30.0), Sense::click());
        ui.painter().rect_filled(rect, 6.0, v.extreme_bg_color);
        ui.painter().rect_stroke(rect, 6.0, Stroke::new(1.0, theme::border(&v)), eframe::egui::StrokeKind::Middle);
        crate::ui::glyphs::paint(ui.painter(), Rect::from_center_size(pos2(rect.left() + 14.0, rect.center().y), vec2(18.0, 18.0)), Glyph::Search, v.weak_text_color());
        if resp.clicked() {
            ui.data_mut(|d| d.insert_temp(open_id, true));
            *filter_focus = true;
        }
        return;
    }
    if !open {
        let tip = if pane.recursive { "Filter (Ctrl+F)\nIncludes subfolders" } else { "Filter (Ctrl+F)" };
        if icon_button_id(ui, egui::Id::new("yile_tb_filter"), Glyph::Search, tip, true, false).clicked() {
            ui.data_mut(|d| d.insert_temp(open_id, true));
            *filter_focus = true;
        }
        return;
    }
    let v = ui.visuals().clone();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 30.0), Sense::hover());
    let filter_id = egui::Id::new("yile_filter");
    let focused = ui.memory(|m| m.has_focus(filter_id));
    ui.painter().rect_filled(rect, 6.0, v.extreme_bg_color);
    let border = if focused { theme::accent(v.dark_mode) } else { theme::border(&v) };
    ui.painter().rect_stroke(rect, 6.0, Stroke::new(1.0, border), eframe::egui::StrokeKind::Middle);
    crate::ui::glyphs::paint(ui.painter(), Rect::from_center_size(pos2(rect.left() + 14.0, rect.center().y), vec2(18.0, 18.0)), Glyph::Search, v.weak_text_color());

    // The subfolder toggle lives inside the field, at its right edge.
    let toggle_rect = Rect::from_min_size(pos2(rect.right() - BTN - 1.0, rect.top() + 1.0), vec2(BTN, 28.0));
    // Mid-slide the field is narrow: never let the text area's width go below zero.
    let edit_right = (toggle_rect.left() - 2.0).max(rect.left() + 27.0);
    let edit_rect = Rect::from_min_max(pos2(rect.left() + 26.0, rect.center().y - 10.0), pos2(edit_right, rect.center().y + 10.0));
    let edit = egui::TextEdit::singleline(&mut pane.filter).id(filter_id).frame(egui::Frame::NONE).hint_text("Filter  (Ctrl+F)").margin(Margin::symmetric(2, 2)).desired_width(edit_rect.width());
    let resp = ui.put(edit_rect, edit);
    if *filter_focus {
        resp.request_focus();
        *filter_focus = false;
    }
    if resp.changed() {
        pane.dirty = true;
        // Typing restarts the wait; the search begins once the text stops changing for a moment.
        pane.search_changed(std::time::Instant::now(), 300);
    }
    let mut escaped = false;
    if resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        pane.filter.clear();
        pane.dirty = true;
        pane.search_changed(std::time::Instant::now(), 0);
        resp.surrender_focus();
        escaped = true;
    }
    let tip = if pane.recursive { "Include subfolders: on\nThe filter searches every folder below this one" } else { "Include subfolders: off\nThe filter only looks in this folder" };
    let toggled = ui.scope_builder(egui::UiBuilder::new().max_rect(toggle_rect), |ui| icon_button_id(ui, egui::Id::new("yile_tb_subfolders"), Glyph::Subfolders, tip, true, pane.recursive)).inner;
    if toggled.clicked() {
        cmds.push(Cmd::ToggleRecursive);
    }
    // Empty and clicked away from: back to the magnifier.
    let clicked_outside = ui.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !rect.contains(p)));
    let still_open = !escaped && (!pane.filter.is_empty() || resp.has_focus() || !(clicked_outside || resp.lost_focus() && !ui.rect_contains_pointer(rect)));
    ui.data_mut(|d| d.insert_temp(open_id, still_open));
}

/// Shows the current view (icon and name) and opens the view menu.
fn views_button(ui: &mut Ui, pane: &Pane, cmds: &mut Vec<Cmd>, width: f32, with_label: bool) {
    let v = ui.visuals().clone();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 28.0), Sense::hover());
    let resp = ui.interact(rect, egui::Id::new("yile_tb_views"), Sense::click());
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&resp));
    if open {
        ui.painter().rect_filled(rect, 5.0, theme::select_fill(&v));
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, 5.0, theme::hover_fill(&v));
    }
    let color = v.text_color();
    let icon = Rect::from_min_size(pos2(rect.left() + 8.0, rect.center().y - 9.0), vec2(18.0, 18.0));
    crate::ui::glyphs::paint(ui.painter(), icon.shrink(1.0), view_glyph(pane.view.mode), color);
    if with_label {
        ui.painter().text(pos2(icon.right() + 6.0, rect.center().y), egui::Align2::LEFT_CENTER, pane.view.mode.label(), FontId::proportional(14.0), color);
    }
    crate::ui::glyphs::paint(ui.painter(), Rect::from_center_size(pos2(rect.right() - 13.0, rect.center().y), vec2(12.0, 12.0)), Glyph::ChevronDown, v.weak_text_color());
    let resp = resp.on_hover_text("View, sorting and grouping\nCtrl+1 / 2 / 3 switch views");
    egui::Popup::menu(&resp).show(|ui| menus::view_menu(ui, cmds, &pane.view, None));
}

/// The active pane's bar in split view: an accent line along its bottom edge.
fn underline(ui: &Ui, r: Rect) {
    let accent = theme::accent(ui.visuals().dark_mode);
    ui.painter().line_segment([pos2(r.left() + 6.0, r.bottom() + 2.0), pos2(r.right() - 6.0, r.bottom() + 2.0)], Stroke::new(2.0, accent));
}

#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
fn pathbar(ui: &mut Ui, width: f32, pane: &Pane, drives: &[std::path::PathBuf], edit: &mut Option<String>, focus: &mut bool, crumb_menu: &mut Option<CrumbMenu>, cmds: &mut Vec<Cmd>, drag: &mut Option<DragState>) -> Rect {
    let v = ui.visuals().clone();
    let accent = theme::accent(v.dark_mode);
    let (rect, bg) = ui.allocate_exact_size(vec2(width, 30.0), Sense::click());
    ui.painter().rect_filled(rect, 6.0, v.extreme_bg_color);
    ui.painter().rect_stroke(rect, 6.0, Stroke::new(1.0, theme::border(&v)), eframe::egui::StrokeKind::Middle);

    let mut submit: Option<String> = None;
    let mut finish = false;
    if let Some(text) = edit.as_mut() {
        let id = egui::Id::new("yile_path_edit");
        // Same font, same left edge and the same vertical centre as the breadcrumbs, so the path doesn't jump when
        // the bar turns editable (the first crumb's text starts 15 points in: 8 + its 7-point padding).
        let area = rect.shrink2(vec2(2.0, 0.0));
        // Completion (folders only; never network paths). Tab / Shift+Tab and Down / Up are taken before the text box
        // sees them, so they cycle through the matches instead of moving focus or the cursor.
        let ctx = ui.ctx().clone();
        let view = pathcomplete::update(text, move || ctx.request_repaint());
        let has_focus = ui.memory(|m| m.has_focus(id));
        let mut stepped = None;
        if has_focus && !*focus {
            if let Some(v) = &view {
                // Ctrl+Tab / Down: next match. Shift+Tab / Up: previous. Tab: go into the highlighted (or first) one.
                let (fwd, back, enter) = ui.input_mut(|i| {
                    let fwd = i.consume_key(egui::Modifiers::COMMAND, egui::Key::Tab) | i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown);
                    let back = i.consume_key(egui::Modifiers::SHIFT, egui::Key::Tab) | i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp);
                    let enter = i.consume_key(egui::Modifiers::NONE, egui::Key::Tab);
                    (fwd, back, enter)
                });
                if enter {
                    stepped = pathcomplete::enter(v);
                } else if fwd || back {
                    stepped = pathcomplete::step(v, if fwd { 1 } else { -1 });
                }
            }
        }
        if let Some(t) = &stepped {
            *text = t.clone();
            caret_to_end(ui, id, text);
        }
        let te = egui::TextEdit::singleline(text)
            .id(id)
            // Tab and the arrows belong to completion here, not to moving focus to the next widget.
            .lock_focus(true)
            // (In this egui a frame replaces .margin(), so the inset goes into the frame itself.)
            .frame(egui::Frame::NONE.inner_margin(Margin { left: 13, right: 8, top: 0, bottom: 0 }))
            .font(FontId::proportional(14.0))
            .vertical_align(egui::Align::Center)
            .min_size(area.size())
            .desired_width(area.width());
        let resp = ui.put(area, te);
        if resp.changed() {
            pathcomplete::reset();
        }
        // A faint accent edge says "typing here" without moving anything.
        ui.painter().rect_stroke(rect, 6.0, Stroke::new(1.0, accent.gamma_multiply(0.7)), eframe::egui::StrokeKind::Middle);
        // The ghost: the rest of the first matching folder, right after the text (only while it all fits).
        let view = if stepped.is_some() || resp.changed() { None } else { view };
        if let Some(g) = view.as_ref().and_then(|v| pathcomplete::ghost(text, v)) {
            let font = FontId::proportional(14.0);
            let tw = ui.painter().layout_no_wrap(text.clone(), font.clone(), Color32::WHITE).size().x;
            let x = area.left() + 13.0 + tw;
            if x + 20.0 < area.right() {
                ui.painter().text(pos2(x, rect.center().y), egui::Align2::LEFT_CENTER, g, font, v.weak_text_color());
            }
        }
        // The matches under the bar. Clicking one takes it and goes on typing inside it.
        let list_id = egui::Id::new("yile_path_complete_list");
        let list_rect: Option<Rect> = ui.data(|d| d.get_temp(list_id));
        let mut list_shown = None;
        if let Some(pv) = view.as_ref().filter(|pv| !pv.matches.is_empty() && !(pv.matches.len() == 1 && pathcomplete::split(text).is_some_and(|(_, l)| l == pv.matches[0]))) {
            let r = egui::Area::new(list_id).order(egui::Order::Foreground).fixed_pos(pos2(rect.left() + 8.0, rect.bottom() + 2.0)).show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_min_width(260.0_f32.min(rect.width() - 16.0));
                    for (k, name) in pv.matches.iter().take(pathcomplete::MAX_SHOWN).enumerate() {
                        if ui.selectable_label(pv.current == Some(k), name).clicked() {
                            *text = pathcomplete::accept(&pv.typed, name, true);
                            pathcomplete::reset();
                            caret_to_end(ui, id, text);
                            ui.memory_mut(|m| m.request_focus(id));
                        }
                    }
                    if pv.matches.len() > pathcomplete::MAX_SHOWN {
                        ui.label(egui::RichText::new(format!("… {} more  (Ctrl+Tab cycles)", pv.matches.len() - pathcomplete::MAX_SHOWN)).weak().small());
                    }
                });
            });
            list_shown = Some(r.response.rect);
        }
        ui.data_mut(|d| match list_shown {
            Some(r) => {
                d.insert_temp(list_id, r);
            }
            None => d.remove::<Rect>(list_id),
        });
        // A press on the list takes focus from the box for a moment: that isn't leaving the bar.
        let on_list = list_rect.is_some_and(|r| ui.input(|i| i.pointer.interact_pos().is_some_and(|p| r.contains(p))));
        if resp.lost_focus() && on_list {
            resp.request_focus();
        }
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
            } else if esc || (resp.lost_focus() && !on_list) {
                finish = true;
            }
        }
    }
    if let Some(s) = submit {
        cmds.push(Cmd::NavigateText(s));
    }
    if finish {
        *edit = None;
        pathcomplete::clear();
    }
    if edit.is_some() {
        return rect;
    }

    // While you type a path it's out of the way, above.
    let badge = if crate::archfs::is_place(&pane.dir) {
        ui.painter().rect_stroke(rect, 6.0, Stroke::new(1.0, crate::ui::tint::archive(v.dark_mode).gamma_multiply(0.7)), eframe::egui::StrokeKind::Middle);
        crate::ui::tint::badge(ui, rect)
    } else {
        0.0
    };
    let list = crumbs(&pane.dir);
    let font = FontId::proportional(14.0);
    // A folder some drive is mounted on (Linux: /mnt/data, /run/media/...) gets a small drive mark before its name.
    // Roots are drives anyway (C:, /), so they don't.
    let mounted: Vec<bool> = list.iter().map(|c| c.path.parent().is_some() && drives.iter().any(|d| *d == c.path)).collect();
    let widths: Vec<f32> = list
        .iter()
        .zip(&mounted)
        .map(|(c, &m)| ui.painter().layout_no_wrap(c.label.clone(), font.clone(), Color32::WHITE).size().x + 14.0 + if m { MARK } else { 0.0 })
        .collect();
    let chev = 18.0;
    let avail = rect.width() - 16.0 - badge;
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
    // Wheeling through folders on an entry: the bar doesn't re-fit itself while the pointer is still on it, or a
    // shorter (or longer) name would slide the entries along and put a different one under the cursor. The first
    // entry shown stays where it was, until the pointer leaves the bar.
    let lock_id = egui::Id::new(("yile_crumb_lock", pane.id));
    let on_bar = ui.input(|i| i.pointer.latest_pos()).is_some_and(|p| rect.contains(p));
    if on_bar {
        if let Some(locked) = ui.data(|d| d.get_temp::<usize>(lock_id)) {
            start = locked.min(list.len().saturating_sub(1));
        }
    } else {
        ui.data_mut(|d| d.remove::<usize>(lock_id));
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
    // Everything stays inside the bar: a name too long for it (a single huge folder name, say) is cut with "…"
    // instead of running over the filter and view buttons.
    let painter = ui.painter().with_clip_rect(rect.shrink(1.0));
    let right_edge = rect.right() - 6.0 - badge;
    for i in start..n {
        let c = &list[i];
        let w = widths[i].min((right_edge - chev - x).max(36.0));
        let cut = w < widths[i];
        let r = Rect::from_min_size(pos2(x, rect.top() + 3.0), vec2(w, rect.height() - 6.0));
        let resp = ui.interact(r, ui.id().with(("crumb", i)), Sense::click());
        let mut over = false;
        if let (Some(d), Some(p)) = (drag.as_mut(), ptr) {
            if r.contains(p) && d.from_dir != c.path {
                d.hover = Some(DropTarget::Folder(c.path.clone()));
                over = true;
            }
        }
        if resp.hovered() || over {
            painter.rect_filled(r, 4.0, theme::hover_fill(&v));
        }
        if over {
            painter.rect_stroke(r, 4.0, Stroke::new(1.5, accent), eframe::egui::StrokeKind::Middle);
        }
        let plain = if i == n - 1 { v.strong_text_color() } else { v.text_color() };
        let color = crate::foldericons::color_periodic(&c.path).unwrap_or(plain);
        let look = util::NameLook::new(color, plain, crate::colorrules::style_for(&c.path, &c.label, true));
        let mark = if mounted[i] { MARK } else { 0.0 };
        if mounted[i] {
            let g = Rect::from_center_size(pos2(r.left() + 6.0 + MARK / 2.0, r.center().y), vec2(14.0, 14.0));
            crate::ui::glyphs::paint(&painter, g, Glyph::Drive, accent);
        }
        let r = Rect::from_min_max(pos2(r.left() + mark, r.top()), r.max);
        if cut {
            let galley = util::look_galley(&painter, &c.label, font.clone(), &look, w - 14.0 - mark);
            painter.galley(pos2(r.left() + 7.0, r.center().y - galley.size().y / 2.0), galley, color);
        } else {
            let galley = util::look_galley(&painter, &c.label, font.clone(), &look, f32::INFINITY);
            painter.galley(r.center() - galley.size() / 2.0, galley, color);
        }
        let resp = if cut { resp.on_hover_text(&c.label) } else { resp };
        if resp.clicked() {
            cmds.push(Cmd::Navigate(c.path.clone()));
        } else if resp.middle_clicked() {
            cmds.push(Cmd::OpenInNewTab(c.path.clone()));
        }
        if resp.hovered() {
            if let Some(next) = crumb_scroll(ui, &c.path, &pane.dir, drives) {
                ui.data_mut(|d| d.insert_temp(lock_id, start));
                cmds.push(Cmd::Navigate(next));
            }
        }
        resp.context_menu(|ui| {
            if ui.button("Open").clicked() {
                cmds.push(Cmd::Navigate(c.path.clone()));
                ui.close();
            }
            if ui.button("Open in new tab").clicked() {
                cmds.push(Cmd::OpenInNewTab(c.path.clone()));
                ui.close();
            }
            if ui.button("Open in new window").clicked() {
                cmds.push(Cmd::OpenInNewWindow(c.path.clone()));
                ui.close();
            }
        });
        x += w;
        let cr = Rect::from_min_size(pos2(x, rect.top() + 3.0), vec2(chev, rect.height() - 6.0));
        let cresp = ui.interact(cr, ui.id().with(("crumb_chev", i)), Sense::click());
        if cresp.hovered() {
            painter.rect_filled(cr, 4.0, theme::hover_fill(&v));
        }
        crate::ui::glyphs::paint(&painter, cr.shrink2(vec2(2.0, 5.0)), Glyph::ChevronRight, v.weak_text_color());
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
    rect
}

/// Room for the drive mark in front of a mount point's name.
const MARK: f32 = 16.0;

/// Mouse wheel over a path bar entry: step to the folder next to it (same parent, same order as the chevron
/// menu). Down = next, up = previous; stops at the ends, no wrap. A root (C:, /) steps through the mounted drives
/// instead, in the sidebar's order, starting from the drive the current folder is on.
fn crumb_scroll(ui: &Ui, path: &std::path::Path, dir: &std::path::Path, drives: &[std::path::PathBuf]) -> Option<std::path::PathBuf> {
    let dy: f32 = ui.input(|i| {
        i.raw.events.iter().map(|e| match e {
            egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta, .. } => delta.y * 50.0,
            egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Page, delta, .. } => delta.y * 200.0,
            egui::Event::MouseWheel { delta, .. } => delta.y,
            _ => 0.0,
        }).sum()
    });
    if dy == 0.0 {
        return None;
    }
    // One wheel notch is about 50 points; touchpads send many small steps, so add them up.
    let id = egui::Id::new("yile_crumb_scroll");
    let mut acc: f32 = ui.data(|d| d.get_temp(id).unwrap_or(0.0));
    if acc.signum() != dy.signum() {
        acc = 0.0;
    }
    acc += dy;
    if acc.abs() < 40.0 {
        ui.data_mut(|d| d.insert_temp(id, acc));
        return None;
    }
    ui.data_mut(|d| d.insert_temp(id, 0.0f32));
    let Some(parent) = path.parent() else {
        // The drive the open folder is on: the longest drive path it's under (/run/media/... beats /).
        let here = drives.iter().enumerate().filter(|(_, d)| dir.starts_with(d)).max_by_key(|(_, d)| d.as_os_str().len()).map(|(i, _)| i)?;
        let target = if acc > 0.0 { here.checked_sub(1)? } else { here + 1 };
        return drives.get(target).cloned();
    };
    let name = path.file_name()?.to_string_lossy().into_owned();
    let list = list_subdirs(parent, usize::MAX);
    let pos = list.iter().position(|n| n.eq_ignore_ascii_case(&name))?;
    // Wheel up gives a positive delta.
    let target = if acc > 0.0 { pos.checked_sub(1)? } else { pos + 1 };
    list.get(target).map(|n| parent.join(n))
}

/// Puts the text cursor at the end of the address bar's text (after a completion was put in).
fn caret_to_end(ui: &Ui, id: egui::Id, text: &str) {
    let mut st = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
    let n = text.chars().count();
    st.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(n))));
    st.store(ui.ctx(), id);
}
