use crate::{
    cmd::{Cmd, DragState, DropTarget},
    files::naming::stem_len,
    model::{FileEntry, Listing, SortKey, ViewMode, ViewSettings},
    platform,
    ui::{
        fileicon,
        glyphs::{self, Glyph},
        menus, theme, util,
    },
    workspace::pane::{Band, Pane, Rename},
};
use eframe::egui::{
    self, pos2, text::CCursor, text::CCursorRange, vec2, Align2, Color32, FontId, Margin, PointerButton, Rect, Sense, Stroke, TextStyle, Ui,
};
use std::{collections::HashSet, path::PathBuf};

pub const GROUP_H: f32 = 32.0;
pub const COL_HEADER_H: f32 = 28.0;

#[derive(Clone, Copy)]
pub enum VKind {
    Header(usize),
    Items { start: usize, end: usize },
}

#[derive(Clone, Copy)]
pub struct VRow {
    pub y: f32,
    pub h: f32,
    pub kind: VKind,
}

#[derive(Default)]
pub struct LayoutCache {
    pub key: (u64, u32, u8, u32, u32),
    pub rows: Vec<VRow>,
    pub total_h: f32,
    pub cols: usize,
    pub cell_w: f32,
    pub item_h: f32,
}

fn build_layout(listing: &Listing, view: &ViewSettings, width: f32, row_h: f32) -> LayoutCache {
    let (item_h, cols, cell_w) = match view.mode {
        ViewMode::Details => (row_h, 1, width),
        ViewMode::List => ((row_h * 0.85).round(), 1, width),
        ViewMode::Icons => {
            let cw = view.icon_size + 40.0;
            (view.icon_size + 36.0, (((width - 8.0) / cw).floor() as usize).max(1), cw)
        }
    };
    let mut rows = Vec::new();
    let mut y = 0.0;
    let mut pos = 0;
    for (gi, g) in listing.groups.iter().enumerate() {
        if listing.grouped {
            rows.push(VRow { y, h: GROUP_H, kind: VKind::Header(gi) });
            y += GROUP_H;
        }
        if g.collapsed {
            continue;
        }
        let n = g.items.len();
        let mut i = 0;
        while i < n {
            let end = (i + cols).min(n);
            rows.push(VRow { y, h: item_h, kind: VKind::Items { start: pos + i, end: pos + end } });
            y += item_h;
            i = end;
        }
        pos += n;
    }
    LayoutCache { key: (0, 0, 0, 0, 0), rows, total_h: y + 8.0, cols, cell_w, item_h }
}

struct Cols {
    size: (f32, f32),
    ty: Option<(f32, f32)>,
    modified: Option<(f32, f32)>,
    name_right: f32,
}

fn columns(left: f32, right: f32, v: &ViewSettings) -> Cols {
    let width = right - left;
    let details = v.mode == ViewMode::Details;
    let mut r = right - 12.0;
    let size = (r - v.col_size, r);
    r -= v.col_size + 10.0;
    let ty = (details && width >= 640.0).then(|| {
        let c = (r - v.col_type, r);
        r -= v.col_type + 10.0;
        c
    });
    let modified = (details && width >= 460.0).then(|| {
        let c = (r - v.col_modified, r);
        r -= v.col_modified + 10.0;
        c
    });
    Cols { size, ty, modified, name_right: r }
}

pub struct PaneEnv<'a> {
    pub cmds: &'a mut Vec<Cmd>,
    pub drag: &'a mut Option<DragState>,
    pub cut: &'a HashSet<PathBuf>,
    pub clip_has_files: bool,
    pub row_h: f32,
    pub active: bool,
    pub split: bool,
}

pub struct PaneOut {
    pub activate: bool,
}

enum Ev {
    Click(String, bool, bool),
    SelectOnly(String),
    Open(PathBuf),
    DragStart(String),
    ClearSel,
    ToggleGroup(String),
    SelectGroup(usize),
    Band(Vec<String>),
    RenameCommit(String),
    RenameCancel,
}

fn selected_paths(listing: &Listing, selected: &HashSet<String>) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = listing.raw.iter().filter(|e| selected.contains(&e.name)).map(|e| e.path.clone()).collect();
    v.sort();
    v
}

pub fn show(ui: &mut Ui, pane: &mut Pane, env: &mut PaneEnv) -> PaneOut {
    let full = ui.max_rect();
    let pointer = ui.input(|i| i.pointer.latest_pos());
    let mut out = PaneOut { activate: ui.input(|i| i.pointer.any_pressed()) && ui.rect_contains_pointer(full) };
    let visuals = ui.visuals().clone();
    let accent = theme::accent(visuals.dark_mode);
    let dim = visuals.weak_text_color();

    if env.split {
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click());
        if resp.clicked() {
            out.activate = true;
        }
        ui.painter().rect_filled(r, 0.0, visuals.faint_bg_color);
        ui.painter().rect_filled(Rect::from_min_size(r.left_bottom() - vec2(0.0, 2.0), vec2(r.width(), 2.0)), 0.0, if env.active { accent } else { theme::border(&visuals) });
        util::text_elided(ui.painter(), pos2(r.left() + 10.0, r.center().y), r.width() - 20.0, &pane.dir.to_string_lossy(), FontId::proportional(13.0), if env.active { visuals.text_color() } else { dim });
    }

    if ui.rect_contains_pointer(full) && pane.view.mode == ViewMode::Icons {
        let z = ui.input(|i| i.zoom_delta());
        if (z - 1.0).abs() > 0.001 {
            pane.view.icon_size = (pane.view.icon_size * z).clamp(32.0, 160.0);
        }
    }

    let width = ui.available_width();
    let mode = pane.view.mode;
    let text_font = TextStyle::Body.resolve(ui.style());
    let cols = columns(full.left(), full.left() + width, &pane.view);

    if mode == ViewMode::Details {
        let (hr, _) = ui.allocate_exact_size(vec2(width, COL_HEADER_H), Sense::hover());
        ui.painter().line_segment([hr.left_bottom(), hr.right_bottom()], Stroke::new(1.0, theme::border(&visuals)));
        let mut cells: Vec<(SortKey, f32, f32, bool)> = vec![(SortKey::Name, hr.left() + 38.0, cols.name_right, false)];
        if let Some((a, b)) = cols.modified {
            cells.push((SortKey::Modified, a, b, true));
        }
        if let Some((a, b)) = cols.ty {
            cells.push((SortKey::Type, a, b, true));
        }
        cells.push((SortKey::Size, cols.size.0, cols.size.1, true));
        for (key, x0, x1, resizable) in cells {
            let cell = Rect::from_min_max(pos2(x0 - 4.0, hr.top()), pos2(x1 + 4.0, hr.bottom()));
            let resp = ui.interact(cell, ui.id().with(("colhdr", pane.id, key as u8)), Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(cell.shrink2(vec2(0.0, 2.0)), 4.0, theme::hover_fill(&visuals));
            }
            let active = pane.view.sort == key;
            let label_pos = if key == SortKey::Size { pos2(x1 - 14.0, hr.center().y) } else { pos2(x0, hr.center().y) };
            let anchor = if key == SortKey::Size { Align2::RIGHT_CENTER } else { Align2::LEFT_CENTER };
            let txt = ui.painter().text(label_pos, anchor, key.label(), FontId::proportional(13.0), if active { visuals.text_color() } else { dim });
            if active {
                let g = if pane.view.ascending { Glyph::SortUp } else { Glyph::SortDown };
                let gx = if key == SortKey::Size { txt.left() - 8.0 } else { txt.right() + 8.0 };
                glyphs::paint(ui.painter(), Rect::from_center_size(pos2(gx, hr.center().y), vec2(14.0, 14.0)), g, dim);
            }
            if resp.clicked() {
                env.cmds.push(Cmd::SetSort(key));
            }
            if resizable {
                let handle = Rect::from_min_max(pos2(x0 - 9.0, hr.top() + 4.0), pos2(x0 - 3.0, hr.bottom() - 4.0));
                let hr_resp = ui.interact(handle, ui.id().with(("colresize", pane.id, key as u8)), Sense::drag());
                if hr_resp.hovered() || hr_resp.dragged() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeColumn);
                    ui.painter().line_segment([handle.center_top(), handle.center_bottom()], Stroke::new(1.0, dim));
                }
                if hr_resp.dragged() {
                    let dx = hr_resp.drag_delta().x;
                    let slot = match key {
                        SortKey::Modified => &mut pane.view.col_modified,
                        SortKey::Type => &mut pane.view.col_type,
                        _ => &mut pane.view.col_size,
                    };
                    *slot = (*slot - dx).clamp(60.0, 420.0);
                }
            }
        }
    }

    if let Some(err) = &pane.error {
        let r = ui.available_rect_before_wrap();
        ui.painter().text(r.center(), Align2::CENTER_CENTER, err, FontId::proportional(16.0), dim);
        return out;
    }

    let row_h = env.row_h;
    let key = (pane.listing.gen, width as u32, mode as u8, row_h.to_bits(), pane.view.icon_size.to_bits());
    if pane.layout.key != key {
        pane.layout = build_layout(&pane.listing, &pane.view, width, row_h);
        pane.layout.key = key;
    }

    let mut evs: Vec<Ev> = Vec::new();
    let mods = ui.input(|i| i.modifiers);
    let base = ui.id().with(("pane", pane.id));
    let mut sa = egui::ScrollArea::vertical().id_salt(("yile_scroll", pane.id)).auto_shrink([false, false]);
    if pane.reset_scroll {
        sa = sa.vertical_scroll_offset(0.0);
        pane.reset_scroll = false;
    }
    let active = env.active;
    let out_area = sa.show_viewport(ui, |ui, viewport| {
        let w = ui.available_width();
        let total_h = pane.layout.total_h.max(viewport.height());
        let (content, bg) = ui.allocate_exact_size(vec2(w, total_h), Sense::click_and_drag());
        let origin = content.min;
        let ptr = ui.input(|i| i.pointer.latest_pos());
        let clip = ui.clip_rect();

        // The pane itself is a drop target for "move here".
        if let (Some(d), Some(p)) = (env.drag.as_mut(), ptr) {
            if clip.contains(p) && d.from_dir != pane.dir {
                d.hover = Some(DropTarget::Folder(pane.dir.clone()));
            }
        }

        if bg.clicked() && !mods.command && !mods.shift {
            evs.push(Ev::ClearSel);
        }
        if bg.drag_started_by(PointerButton::Primary) && env.drag.is_none() {
            if let Some(p) = ptr {
                let base_sel = if mods.command || mods.shift { pane.selected.clone() } else { HashSet::new() };
                pane.band = Some(Band { start: p - origin.to_vec2(), base: base_sel });
            }
        }
        if bg.drag_stopped() {
            pane.band = None;
        }
        bg.context_menu(|ui| {
            menus::background_menu(ui, env.cmds, &pane.view, env.clip_has_files, &pane.dir);
        });

        if pane.listing.shown.is_empty() && !pane.loading {
            let msg = if !pane.filter.is_empty() { "No items match the filter" } else { "This folder is empty" };
            ui.painter().text(pos2(clip.center().x, clip.top() + 70.0), Align2::CENTER_CENTER, msg, FontId::proportional(15.0), dim);
        } else if pane.loading && pane.listing.shown.is_empty() {
            ui.painter().text(pos2(clip.center().x, clip.top() + 70.0), Align2::CENTER_CENTER, "Loading…", FontId::proportional(15.0), dim);
        }

        let rows = &pane.layout.rows;
        let first = rows.partition_point(|r| r.y + r.h < viewport.min.y);
        let last = rows.partition_point(|r| r.y <= viewport.max.y);
        let cell_w = pane.layout.cell_w;
        let item_h = pane.layout.item_h;
        let isz = pane.view.icon_size;

        for row in &rows[first..last.min(rows.len())] {
            match row.kind {
                VKind::Header(gi) => {
                    let g = &pane.listing.groups[gi];
                    let r = Rect::from_min_size(origin + vec2(0.0, row.y), vec2(w, row.h));
                    let resp = ui.interact(r, base.with(("hdr", gi)), Sense::click());
                    if resp.hovered() {
                        ui.painter().rect_filled(r, 0.0, theme::hover_fill(&visuals));
                    }
                    let chev = if g.collapsed { Glyph::ChevronRight } else { Glyph::ChevronDown };
                    glyphs::paint(ui.painter(), Rect::from_center_size(pos2(r.left() + 18.0, r.center().y + 2.0), vec2(16.0, 16.0)), chev, dim);
                    let t = ui.painter().text(pos2(r.left() + 32.0, r.center().y + 2.0), Align2::LEFT_CENTER, &g.label, FontId::proportional(14.5), accent);
                    let count = if g.total_size > 0 { format!("{}  ·  {}", g.items.len(), util::format_size(g.total_size)) } else { g.items.len().to_string() };
                    ui.painter().text(pos2(t.right() + 10.0, r.center().y + 2.0), Align2::LEFT_CENTER, count, FontId::proportional(12.5), dim);
                    ui.painter().line_segment([pos2(r.left() + 12.0, r.bottom() - 2.0), pos2(r.right() - 12.0, r.bottom() - 2.0)], Stroke::new(1.0, theme::border(&visuals)));
                    if resp.clicked() {
                        evs.push(Ev::ToggleGroup(g.label.clone()));
                    }
                    if resp.double_clicked() {
                        evs.push(Ev::SelectGroup(gi));
                    }
                    resp.context_menu(|ui| {
                        if ui.button("Select all in group").clicked() {
                            evs.push(Ev::SelectGroup(gi));
                            ui.close_menu();
                        }
                        if ui.button("Collapse all groups").clicked() {
                            env.cmds.push(Cmd::CollapseGroups(true));
                            ui.close_menu();
                        }
                        if ui.button("Expand all groups").clicked() {
                            env.cmds.push(Cmd::CollapseGroups(false));
                            ui.close_menu();
                        }
                    });
                }
                VKind::Items { start, end } => {
                    for k in start..end {
                        let e = &pane.listing.raw[pane.listing.shown[k]];
                        let rect = match mode {
                            ViewMode::Icons => Rect::from_min_size(origin + vec2(4.0 + (k - start) as f32 * cell_w, row.y), vec2(cell_w, item_h)),
                            _ => Rect::from_min_size(origin + vec2(0.0, row.y), vec2(w, row.h)),
                        };
                        let name = &e.name;
                        let selected = pane.selected.contains(name);
                        let is_cursor = active && pane.cursor.as_deref() == Some(name.as_str());
                        let resp = ui.interact(rect, base.with(name), Sense::click_and_drag());
                        let mut drop_target = false;
                        if let (Some(d), Some(p)) = (env.drag.as_mut(), ptr) {
                            if e.is_dir && clip.contains(p) && resp.contains_pointer() && !d.paths.contains(&e.path) {
                                d.hover = Some(DropTarget::Folder(e.path.clone()));
                                drop_target = true;
                            }
                        }
                        let hovered = resp.hovered() && env.drag.is_none();
                        let rounding = if mode == ViewMode::Icons { 8.0 } else { 3.0 };
                        let inner = if mode == ViewMode::Icons { rect.shrink(2.0) } else { rect.shrink2(vec2(4.0, 0.5)) };
                        if selected {
                            ui.painter().rect_filled(inner, rounding, theme::select_fill(&visuals));
                        } else if hovered || drop_target {
                            ui.painter().rect_filled(inner, rounding, theme::hover_fill(&visuals));
                        }
                        if drop_target {
                            ui.painter().rect_stroke(inner, rounding, Stroke::new(1.5, accent));
                        } else if is_cursor {
                            ui.painter().rect_stroke(inner, rounding, Stroke::new(1.0, accent.gamma_multiply(0.7)));
                        }
                        let dimmed = e.hidden || (!env.cut.is_empty() && env.cut.contains(&e.path));
                        let text_color = if dimmed { visuals.text_color().gamma_multiply(0.55) } else { visuals.text_color() };
                        let kind = fileicon::kind_of(&e.ext, e.is_dir);
                        let renaming = pane.rename.as_ref().is_some_and(|r| r.original == *name);

                        if mode == ViewMode::Icons {
                            let icon_rect = Rect::from_center_size(pos2(rect.center().x, rect.top() + 8.0 + isz / 2.0), vec2(isz, isz));
                            fileicon::paint(ui.painter(), icon_rect, kind, &e.ext, dimmed);
                            let name_top = pos2(rect.center().x, icon_rect.bottom() + 5.0);
                            if renaming {
                                if let Some(r) = pane.rename.as_mut() {
                                    let er = Rect::from_center_size(pos2(rect.center().x, name_top.y + 10.0), vec2(rect.width() - 6.0, 22.0));
                                    rename_editor(ui, base, er, r, e.is_dir, &mut evs);
                                }
                            } else {
                                util::text_elided_centered(ui.painter(), name_top, rect.width() - 10.0, name, FontId::proportional(13.0), text_color);
                            }
                        } else {
                            let isize_ = if mode == ViewMode::List { 16.0 } else { 18.0 };
                            let icon_rect = Rect::from_center_size(pos2(rect.left() + 21.0, rect.center().y), vec2(isize_, isize_));
                            fileicon::paint(ui.painter(), icon_rect, kind, &e.ext, dimmed);
                            let name_x = rect.left() + 38.0;
                            let name_right = cols.name_right.min(rect.right() - 12.0);
                            if renaming {
                                if let Some(r) = pane.rename.as_mut() {
                                    let er = Rect::from_min_max(pos2(name_x - 4.0, rect.top() + 2.0), pos2(name_right.max(name_x + 120.0), rect.bottom() - 2.0));
                                    rename_editor(ui, base, er, r, e.is_dir, &mut evs);
                                }
                            } else {
                                util::text_elided(ui.painter(), pos2(name_x, rect.center().y), name_right - name_x, name, text_font.clone(), text_color);
                            }
                            if !e.is_dir {
                                ui.painter().text(pos2(cols.size.1, rect.center().y), Align2::RIGHT_CENTER, util::format_size(e.size), text_font.clone(), dim);
                            }
                            if let Some((a, b)) = cols.modified {
                                util::text_elided(ui.painter(), pos2(a, rect.center().y), b - a, &util::format_time(e.modified), text_font.clone(), dim);
                            }
                            if let Some((a, b)) = cols.ty {
                                util::text_elided(ui.painter(), pos2(a, rect.center().y), b - a, &platform::type_name(&e.ext, e.is_dir), text_font.clone(), dim);
                            }
                        }

                        if mode == ViewMode::Icons && !renaming {
                            resp.clone().on_hover_text(name);
                        }
                        if resp.clicked() {
                            evs.push(Ev::Click(name.clone(), mods.shift, mods.command));
                        }
                        if resp.double_clicked() {
                            evs.push(Ev::Open(e.path.clone()));
                        }
                        if resp.middle_clicked() && e.is_dir {
                            env.cmds.push(Cmd::OpenInNewTab(e.path.clone()));
                        }
                        if resp.secondary_clicked() && !selected {
                            evs.push(Ev::SelectOnly(name.clone()));
                        }
                        if resp.drag_started_by(PointerButton::Primary) {
                            evs.push(Ev::DragStart(name.clone()));
                        }
                        resp.context_menu(|ui| {
                            let targets = if selected { selected_paths(&pane.listing, &pane.selected) } else { vec![e.path.clone()] };
                            let single_dir = targets.len() == 1 && e.is_dir;
                            menus::item_menu(ui, env.cmds, &menus::ItemMenu { targets, single_dir, clip_has_files: env.clip_has_files, split: env.split });
                        });
                    }
                }
            }
        }

        // Rubber-band selection.
        if let (Some(band), Some(p)) = (pane.band.as_ref(), ptr) {
            let cur = p - origin.to_vec2();
            let band_rect = Rect::from_two_pos(band.start, cur);
            let screen = band_rect.translate(origin.to_vec2());
            ui.painter().rect(screen, 2.0, theme::select_fill(&visuals), Stroke::new(1.0, accent));
            let first = rows.partition_point(|r| r.y + r.h < band_rect.min.y);
            let last = rows.partition_point(|r| r.y <= band_rect.max.y);
            let mut names = Vec::new();
            for row in &rows[first..last.min(rows.len())] {
                if let VKind::Items { start, end } = row.kind {
                    for k in start..end {
                        let r = match mode {
                            ViewMode::Icons => Rect::from_min_size(pos2(4.0 + (k - start) as f32 * cell_w, row.y), vec2(cell_w, item_h)).shrink(6.0),
                            _ => Rect::from_min_size(pos2(0.0, row.y), vec2(w, row.h)),
                        };
                        if r.intersects(band_rect) {
                            names.push(pane.listing.raw[pane.listing.shown[k]].name.clone());
                        }
                    }
                }
            }
            evs.push(Ev::Band(names));
        }

        // Keep the keyboard cursor on screen.
        if pane.reveal {
            pane.reveal = false;
            if let Some(k) = pane.cursor.as_deref().and_then(|c| pane.listing.shown_pos(c)) {
                if let Some(row) = rows.iter().find(|r| matches!(r.kind, VKind::Items { start, end } if k >= start && k < end)) {
                    let r = Rect::from_min_size(origin + vec2(0.0, row.y), vec2(w, row.h));
                    ui.scroll_to_rect(r, None);
                }
            }
        }
    });
    pane.page_rows = ((out_area.inner_rect.height() / pane.layout.item_h.max(1.0)) as usize).max(1) * pane.layout.cols.max(1);

    for ev in evs {
        match ev {
            Ev::Click(n, shift, ctrl) => pane.click(&n, shift, ctrl),
            Ev::SelectOnly(n) => pane.select_only(&n),
            Ev::Open(p) => env.cmds.push(Cmd::Open(p)),
            Ev::DragStart(n) => {
                if !pane.selected.contains(&n) {
                    pane.select_only(&n);
                }
                *env.drag = Some(DragState { paths: pane.selected_paths(), from_dir: pane.dir.clone(), hover: None });
            }
            Ev::ClearSel => pane.clear_selection(),
            Ev::ToggleGroup(label) => {
                if !pane.collapsed.remove(&label) {
                    pane.collapsed.insert(label);
                }
                pane.dirty = true;
            }
            Ev::SelectGroup(gi) => pane.select_group(gi),
            Ev::Band(names) => pane.set_band_selection(names),
            Ev::RenameCommit(t) => env.cmds.push(Cmd::CommitRename(t)),
            Ev::RenameCancel => env.cmds.push(Cmd::CancelRename),
        }
    }
    let _ = pointer;
    out
}

fn rename_editor(ui: &mut Ui, base: egui::Id, rect: Rect, r: &mut Rename, is_dir: bool, evs: &mut Vec<Ev>) {
    let id = base.with("rename_edit");
    let edit = egui::TextEdit::singleline(&mut r.text).id(id).margin(Margin::symmetric(4.0, 2.0)).desired_width(rect.width());
    let resp = ui.put(rect, edit);
    if r.fresh {
        resp.request_focus();
        if let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), id) {
            let end = stem_len(&r.original, is_dir);
            st.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(end))));
            st.store(ui.ctx(), id);
        }
        r.fresh = false;
        return;
    }
    let (enter, esc) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
    if esc {
        evs.push(Ev::RenameCancel);
    } else if enter || resp.lost_focus() {
        evs.push(Ev::RenameCommit(r.text.clone()));
    }
}

#[allow(dead_code)]
fn _unused(_: &FileEntry, _: Color32) {}
