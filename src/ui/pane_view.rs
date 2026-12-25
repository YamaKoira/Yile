use crate::{
    cmd::{Cmd, DragState, DropTarget},
    files::naming::stem_len,
    model::{Listing, SortKey, ViewMode, ViewSettings},
    platform,
    thumbs::Thumbs,
    ui::{
        fileicon,
        glyphs::{self, Glyph},
        menus, theme, util,
    },
    workspace::pane::{Band, Pane, Rename},
};
use eframe::egui::{
    self, pos2, text::CCursor, text::CCursorRange, vec2, Align2, Color32, FontId, Margin, PointerButton, Rect, CornerRadius, Sense, Stroke, Ui,
};
use std::{collections::HashSet, path::PathBuf};

pub const GROUP_H: f32 = 32.0;
pub const COL_HEADER_H: f32 = 28.0;
/// Empty space kept below the last row so there is always somewhere to right-click for the folder menu.
const BOTTOM_PAD: f32 = 90.0;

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

/// One column of the horizontally scrolling List view.
#[derive(Clone, Copy)]
pub struct HCol {
    pub x: f32,
    pub w: f32,
    pub start: usize,
    pub end: usize,
    /// Set on a group's first column: the group header drawn above it, and how wide it may be.
    pub header: Option<(usize, f32)>,
}

#[derive(Default, PartialEq, Clone, Copy)]
pub struct LayoutKey {
    gen: u64,
    w: u32,
    h: u32,
    mode: u8,
    row: u32,
    icon: u32,
    step: u32,
    label: u32,
    minimal: bool,
    tile: u32,
}

#[derive(Default)]
pub struct LayoutCache {
    pub key: LayoutKey,
    pub rows: Vec<VRow>,
    pub hcols: Vec<HCol>,
    pub total_h: f32,
    pub total_w: f32,
    /// Icons: cells per row. List: rows per column.
    pub cols: usize,
    pub cell_w: f32,
    pub item_h: f32,
    pub band: f32,
}

/// Sizes that depend on the zoom (row size / icon size) and the spacing preset.
#[derive(Clone, Copy)]
pub struct Metrics {
    pub row_size: f32,
    pub icon_size: f32,
    pub step: f32,
    pub minimal: bool,
    pub label_chars: usize,
}

impl Metrics {
    pub fn details_h(&self) -> f32 {
        (self.row_size + 2.0 + 4.0 * self.step).round()
    }
    pub fn list_h(&self) -> f32 {
        (self.row_size + 3.0 + 3.0 * self.step).round()
    }
    pub fn font(&self) -> f32 {
        (self.row_size * 0.78).clamp(11.0, 26.0)
    }
    /// Icons view: the name's size grows a little with big tiles (13 points looked tiny under a 256-point picture).
    pub fn tile_font(&self) -> f32 {
        (13.0 + (self.icon_size - 96.0) * 0.02).clamp(12.5, 15.5)
    }
    /// Icons view: a tile is never narrower than this, whatever the folder's shape, so tall (portrait) tiles still
    /// have room for a readable name.
    pub fn tile_min_name_w(&self) -> f32 {
        (self.icon_size * 0.8).max(56.0)
    }
    pub fn row_icon(&self, eff_h: f32) -> f32 {
        (self.row_size * 0.9).round().min(eff_h - 2.0).max(12.0)
    }
}

const COL_GAP: f32 = 6.0;

/// Icons view, Minimal spacing: the height of one line of a name.
const TILE_NAME_ROW: f32 = 15.0;

/// Icons view, Minimal spacing: lines for the name under a type icon, by the height of the tile's picture box. 0: too
/// small for that, the name goes over the icon.
fn tile_name_rows(box_h: f32) -> usize {
    match box_h {
        h if h >= 70.0 => 2,
        h if h >= 44.0 => 1,
        _ => 0,
    }
}

/// The picture box of an Icons tile: the icon size on the long side, the folder's tile shape (width / height; 0 = not
/// decided, square).
pub fn tile_box(icon_size: f32, tile: f32) -> egui::Vec2 {
    let a = if tile > 0.0 { tile } else { 1.0 };
    if a >= 1.0 { vec2(icon_size, (icon_size / a).round()) } else { vec2((icon_size * a).round(), icon_size) }
}

fn build_layout(listing: &Listing, view: &ViewSettings, width: f32, height: f32, m: Metrics, tile: f32) -> LayoutCache {
    let mut c = LayoutCache::default();
    match view.mode {
        ViewMode::Details => {
            c.item_h = m.details_h();
            c.cols = 1;
            c.cell_w = width;
        }
        ViewMode::Icons => {
            let b = tile_box(m.icon_size, tile);
            // The name goes under the picture outside Minimal: tall tiles keep enough width for it.
            let (min_w, h) = if m.minimal { (b.x + 10.0, b.y + 10.0) } else { (b.x.max(m.tile_min_name_w()) + 16.0 + 12.0 * m.step, b.y + 21.0 + m.tile_font() + 8.0 * m.step) };
            c.cols = (((width - 8.0) / min_w).floor() as usize).max(1);
            // Spread the leftover width over the cells instead of leaving a gap on the right.
            c.cell_w = (width - 8.0) / c.cols as f32;
            c.item_h = h;
        }
        ViewMode::List => {
            c.item_h = m.list_h();
            c.band = if listing.grouped { GROUP_H } else { 0.0 };
            c.cols = (((height - c.band - 8.0) / c.item_h).floor() as usize).max(1);
            let icon = m.row_icon(c.item_h);
            let mut x = 8.0;
            let mut pos = 0;
            for (gi, g) in listing.groups.iter().enumerate() {
                let n = if g.collapsed { 0 } else { g.items.len() };
                let group_x = x;
                if n == 0 {
                    if listing.grouped {
                        c.hcols.push(HCol { x, w: 150.0, start: pos, end: pos, header: Some((gi, 150.0)) });
                        x += 150.0 + COL_GAP;
                    }
                    continue;
                }
                let first_col = c.hcols.len();
                let mut i = 0;
                while i < n {
                    let end = (i + c.cols).min(n);
                    // Each column is as wide as its own longest name, up to the Label length limit.
                    let longest = (pos + i..pos + end).map(|k| listing.raw[listing.shown[k]].name.chars().count()).max().unwrap_or(4).min(m.label_chars);
                    let w = (longest as f32 * m.font() * 0.56 + 12.0 + icon + 8.0 + 14.0).max(if listing.grouped && i == 0 { 130.0 } else { 90.0 });
                    c.hcols.push(HCol { x, w, start: pos + i, end: pos + end, header: None });
                    x += w + COL_GAP;
                    i = end;
                }
                if listing.grouped {
                    c.hcols[first_col].header = Some((gi, (x - COL_GAP - group_x).max(130.0)));
                }
                pos += n;
            }
            c.total_w = x + 60.0;
            c.total_h = height;
            return c;
        }
    }
    let mut y = 0.0;
    let mut pos = 0;
    for (gi, g) in listing.groups.iter().enumerate() {
        if listing.grouped {
            c.rows.push(VRow { y, h: GROUP_H, kind: VKind::Header(gi) });
            y += GROUP_H;
        }
        if g.collapsed {
            continue;
        }
        let n = g.items.len();
        let mut i = 0;
        while i < n {
            let end = (i + c.cols).min(n);
            c.rows.push(VRow { y, h: c.item_h, kind: VKind::Items { start: pos + i, end: pos + end } });
            y += c.item_h;
            i = end;
        }
        pos += n;
    }
    c.total_h = y + BOTTOM_PAD;
    c
}

impl LayoutCache {
    fn grid_rect(&self, mode: ViewMode, w: f32, row: &VRow, k: usize, start: usize) -> Rect {
        if mode == ViewMode::Icons {
            Rect::from_min_size(pos2(4.0 + (k - start) as f32 * self.cell_w, row.y), vec2(self.cell_w, self.item_h))
        } else {
            Rect::from_min_size(pos2(0.0, row.y), vec2(w, row.h))
        }
    }

    /// Items and group headers overlapping `vp` (content coordinates).
    fn visible(&self, mode: ViewMode, w: f32, vp: Rect) -> (Vec<(usize, Rect)>, Vec<(usize, Rect)>) {
        let (mut cells, mut headers) = (Vec::new(), Vec::new());
        if mode == ViewMode::List {
            let first = self.hcols.partition_point(|c| c.x + c.w < vp.min.x);
            let last = self.hcols.partition_point(|c| c.x <= vp.max.x);
            for c in &self.hcols[first..last.min(self.hcols.len())] {
                if let Some((gi, hw)) = c.header {
                    headers.push((gi, Rect::from_min_size(pos2(c.x, 0.0), vec2(hw, GROUP_H))));
                }
                for k in c.start..c.end {
                    cells.push((k, Rect::from_min_size(pos2(c.x, self.band + 2.0 + (k - c.start) as f32 * self.item_h), vec2(c.w, self.item_h))));
                }
            }
            return (cells, headers);
        }
        let first = self.rows.partition_point(|r| r.y + r.h < vp.min.y);
        let last = self.rows.partition_point(|r| r.y <= vp.max.y);
        for row in &self.rows[first..last.min(self.rows.len())] {
            match row.kind {
                VKind::Header(gi) => headers.push((gi, Rect::from_min_size(pos2(0.0, row.y), vec2(w, row.h)))),
                VKind::Items { start, end } => {
                    for k in start..end {
                        cells.push((k, self.grid_rect(mode, w, row, k, start)));
                    }
                }
            }
        }
        (cells, headers)
    }

    fn rect_of(&self, mode: ViewMode, w: f32, k: usize) -> Option<Rect> {
        if mode == ViewMode::List {
            let c = self.hcols.iter().find(|c| k >= c.start && k < c.end)?;
            return Some(Rect::from_min_size(pos2(c.x, self.band + 2.0 + (k - c.start) as f32 * self.item_h), vec2(c.w, self.item_h)));
        }
        let row = self.rows.iter().find(|r| matches!(r.kind, VKind::Items { start, end } if k >= start && k < end))?;
        let VKind::Items { start, .. } = row.kind else { return None };
        Some(self.grid_rect(mode, w, row, k, start))
    }

    fn hits(&self, mode: ViewMode, w: f32, band: Rect) -> Vec<usize> {
        let shrink = if mode == ViewMode::Icons { 6.0 } else { 1.0 };
        let (cells, _) = self.visible(mode, w, band);
        cells.into_iter().filter(|(_, r)| r.shrink(shrink).intersects(band)).map(|(k, _)| k).collect()
    }
}

struct Cols {
    size: (f32, f32),
    ty: Option<(f32, f32)>,
    modified: Option<(f32, f32)>,
    /// Search results: the subfolder each one is in.
    folder: Option<(f32, f32)>,
    name_right: f32,
}

fn columns(left: f32, right: f32, v: &ViewSettings, search: bool) -> Cols {
    let width = right - left;
    let details = v.mode == ViewMode::Details;
    let mut r = right - 12.0;
    let size = (r - v.col_size, r);
    r -= v.col_size + 10.0;
    // Which of the optional columns fit. Normally Date before Type; in search results the folder a file was found in
    // comes first of all (it's what tells results apart), then Date, then Type.
    let (show_folder, folder_w, show_modified, show_type) = if details && search {
        const NAME_MIN: f32 = 180.0;
        let mut room = r - left - NAME_MIN;
        let folder_w = v.col_folder.min(room - 10.0).max(0.0);
        let show_folder = folder_w >= 90.0;
        if show_folder {
            room -= folder_w + 10.0;
        }
        let show_modified = room >= v.col_modified + 10.0;
        if show_modified {
            room -= v.col_modified + 10.0;
        }
        (show_folder, folder_w, show_modified, room >= v.col_type + 10.0)
    } else {
        (false, 0.0, details && width >= 460.0, details && width >= 640.0)
    };
    let ty = show_type.then(|| {
        let c = (r - v.col_type, r);
        r -= v.col_type + 10.0;
        c
    });
    let modified = show_modified.then(|| {
        let c = (r - v.col_modified, r);
        r -= v.col_modified + 10.0;
        c
    });
    // Next to the name.
    let folder = show_folder.then(|| {
        let c = (r - folder_w, r);
        r -= folder_w + 10.0;
        c
    });
    Cols { size, ty, modified, folder, name_right: r }
}

pub struct PaneEnv<'a> {
    /// Mounted drives: a folder that is one gets a drive badge.
    pub mounts: &'a [PathBuf],
    pub cmds: &'a mut Vec<Cmd>,
    pub drag: &'a mut Option<DragState>,
    pub cut: &'a HashSet<PathBuf>,
    pub clip_has_files: bool,
    pub metrics: Metrics,
    pub list_thumbs: bool,
    pub active: bool,
    pub split: bool,
    pub thumbs: Option<&'a mut Thumbs>,
    pub templates: &'a [(String, PathBuf)],
    pub sections: &'a [String],
    pub in_trash: bool,
    /// Inside an archive (read-only).
    pub in_archive: bool,
    /// Mark folders that have loose files (see loose.rs).
    pub loose: bool,
    /// Files dropped onto a program or script start it with them.
    pub launch_drops: bool,
    /// Search results in this view instead of the folder's own (Settings > Search results); None = the folder's.
    pub search_view: Option<ViewMode>,
}

pub struct PaneOut {
    pub activate: bool,
}

enum Ev {
    Click(String, bool, bool),
    SelectOnly(String),
    DragStart(String),
    ClearSel,
    ToggleGroup(String),
    SelectGroup(usize),
    Band(Vec<String>),
    RenameCommit(String),
    RenameCancel,
}

fn selected_paths(listing: &Listing, selected: &HashSet<String>) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = listing.raw.iter().filter(|e| selected.contains(&e.id)).map(|e| e.path.clone()).collect();
    v.sort();
    v
}

pub fn show(ui: &mut Ui, pane: &mut Pane, env: &mut PaneEnv) -> PaneOut {
    let full = ui.max_rect();
    let out = PaneOut { activate: ui.input(|i| i.pointer.any_pressed()) && ui.rect_contains_pointer(full) };
    let visuals = ui.visuals().clone();
    let accent = theme::accent(visuals.dark_mode);
    let dim = visuals.weak_text_color();
    let m = env.metrics;

    if env.split {
        // The path is in the toolbar now (one bar per pane); a thin line here says which pane is active.
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 2.0), Sense::hover());
        ui.painter().rect_filled(r, 0.0, if env.active { accent } else { theme::border(&visuals) });
    }

    // What's drawn: the folder's own view, or while searching the one chosen for search results. Only for drawing:
    // the folder keeps (and remembers) its own view.
    let view = {
        let mut v = pane.view.clone();
        if let (true, Some(m)) = (pane.search.is_some(), env.search_view) {
            v.mode = m;
        }
        v
    };

    // Ctrl+scroll zooms: the icon size in Icons view, the row size (text and icons) in Details/List. Synced everywhere.
    if ui.rect_contains_pointer(full) {
        let z = ui.input(|i| i.zoom_delta());
        if (z - 1.0).abs() > 0.001 {
            env.cmds.push(if view.mode == ViewMode::Icons { Cmd::ZoomIcons(z) } else { Cmd::ZoomRows(z) });
        }
    }

    let width = ui.available_width();
    let mode = view.mode;
    let eff_h = if mode == ViewMode::List { m.list_h() } else { m.details_h() };
    let text_font = FontId::proportional(m.font());
    let name_off = 12.0 + m.row_icon(eff_h) + 8.0;
    let searching = pane.search.is_some();
    let cols = columns(full.left(), full.left() + width, &view, searching);

    if mode == ViewMode::Details {
        let (hr, _) = ui.allocate_exact_size(vec2(width, COL_HEADER_H), Sense::hover());
        ui.painter().line_segment([hr.left_bottom(), hr.right_bottom()], Stroke::new(1.0_f32, theme::border(&visuals)));
        let mut cells: Vec<(SortKey, f32, f32, bool)> = vec![(SortKey::Name, hr.left() + name_off, cols.name_right, false)];
        if let Some((a, b)) = cols.folder {
            cells.push((SortKey::Folder, a, b, true));
        }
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
            // In a trash the date is when it was deleted, and Type shows where it came from.
            let label = match key {
                SortKey::Modified if env.in_trash => "Deleted",
                SortKey::Type if env.in_trash => "From",
                _ => key.label(),
            };
            let txt = ui.painter().text(label_pos, anchor, label, FontId::proportional(13.0), if active { visuals.text_color() } else { dim });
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
                    ui.painter().line_segment([handle.center_top(), handle.center_bottom()], Stroke::new(1.0_f32, dim));
                }
                if hr_resp.dragged() {
                    let dx = hr_resp.drag_delta().x;
                    let slot = match key {
                        SortKey::Modified => &mut pane.view.col_modified,
                        SortKey::Type => &mut pane.view.col_type,
                        SortKey::Folder => &mut pane.view.col_folder,
                        _ => &mut pane.view.col_size,
                    };
                    *slot = (*slot - dx).clamp(60.0, if key == SortKey::Folder { 700.0 } else { 420.0 });
                }
            }
        }
    }

    if let Some(err) = &pane.error {
        let r = ui.available_rect_before_wrap();
        ui.painter().text(r.center(), Align2::CENTER_CENTER, err, FontId::proportional(16.0), dim);
        return out;
    }

    let horizontal = mode == ViewMode::List;
    let avail_h = (ui.available_height() - if horizontal { 14.0 } else { 0.0 }).max(60.0);
    // Tiles glide to their new shape when the folder's shape is decided (a new id per folder, so arriving in a
    // folder doesn't animate from the last one's shape).
    let tile_shown = if pane.tile_aspect > 0.0 { pane.tile_aspect } else { 1.0 };
    let tile_shown = ui.ctx().animate_value_with_time(egui::Id::new(("yile_tile", pane.id, &pane.dir)), tile_shown, 0.2);
    let key = LayoutKey { gen: pane.listing.gen, w: width as u32, h: if horizontal { avail_h as u32 } else { 0 }, mode: mode as u8, row: m.row_size.to_bits(), icon: m.icon_size.to_bits(), step: m.step.to_bits(), label: m.label_chars as u32, minimal: m.minimal, tile: tile_shown.to_bits() };
    if pane.layout.key != key {
        pane.layout = build_layout(&pane.listing, &view, width, avail_h, m, tile_shown);
        pane.layout.key = key;
    }

    let mut evs: Vec<Ev> = Vec::new();
    // Thumbnail shapes seen this frame (for the folder's tile shape), taken in after drawing.
    let mut tile_notes: Vec<(PathBuf, egui::Vec2)> = Vec::new();
    let mods = ui.input(|i| i.modifiers);
    let base = ui.id().with(("pane", pane.id));
    let mut sa = if horizontal { egui::ScrollArea::horizontal() } else { egui::ScrollArea::vertical() };
    sa = sa.id_salt(("yile_scroll", pane.id)).auto_shrink([false, false]);
    // A remembered place (Back/Forward, experimental) wins over the reset to the top that arriving in a folder asks for.
    let mut restoring = false;
    if let Some((x, y)) = pane.restore_scroll.take() {
        sa = if horizontal { sa.horizontal_scroll_offset(x) } else { sa.vertical_scroll_offset(y) };
        pane.reset_scroll = false;
        restoring = true;
    } else if pane.reset_scroll {
        sa = if horizontal { sa.horizontal_scroll_offset(0.0) } else { sa.vertical_scroll_offset(0.0) };
        pane.reset_scroll = false;
    } else if horizontal && ui.rect_contains_pointer(full) {
        // The mouse wheel scrolls the columns sideways, like Explorer's List view.
        let dy = ui.input(|i| i.smooth_scroll_delta.y);
        if dy != 0.0 && !mods.command {
            sa = sa.horizontal_scroll_offset((pane.scroll_x - dy).max(0.0));
        }
    }
    // While something is being dragged (files, from Yile or another program, or the selection box), egui ignores the
    // mouse wheel in scroll areas, so Yile scrolls itself: the wheel, and near an edge on its own (faster closer to
    // the edge), like Explorer.
    // How far it can scroll, as the scroll area measured it last frame (the Details header takes some height).
    let max_key = base.with("scroll_max");
    let measured: Option<f32> = ui.data(|d| d.get_temp(max_key));
    let offset_max = measured.unwrap_or(if horizontal { pane.layout.total_w - full.width() } else { pane.layout.total_h - full.height() });
    let offset_now = if horizontal { pane.scroll_x } else { pane.scroll_y };
    if let Some(to) = drag_scroll(ui, base.with("edge_scroll"), env.drag.as_ref().and_then(|d| d.ext_pos), env.drag.is_some() || pane.band.is_some(), full, horizontal, offset_now, offset_max) {
        sa = if horizontal { sa.horizontal_scroll_offset(to) } else { sa.vertical_scroll_offset(to) };
    }
    let active = env.active;
    let thumb_rows = env.list_thumbs && mode != ViewMode::Icons;
    let out_area = sa.show_viewport(ui, |ui, viewport| {
        let w = ui.available_width();
        let content_size = if horizontal { vec2(pane.layout.total_w.max(viewport.width()), pane.layout.total_h) } else { vec2(w, pane.layout.total_h.max(viewport.height())) };
        let (content, bg) = ui.allocate_exact_size(content_size, Sense::click_and_drag());
        let origin = content.min;
        // Files dragged in from another application have no egui pointer; they bring their own position.
        let ptr = env.drag.as_ref().and_then(|d| d.ext_pos).or_else(|| ui.input(|i| i.pointer.latest_pos()));
        let clip = ui.clip_rect();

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
        let mut band_from_item: Option<Band> = None;
        // The folder menu is open (from empty space): the selection is drawn greyer, as it isn't what the menu is about.
        let mut bg_menu_shown = false;
        if crate::ui::widgets::context_menu(&bg, |ui| {
            menus::background_menu(ui, env.cmds, &pane.view, env.clip_has_files, &pane.dir, env.templates, env.in_trash);
        }).is_some() {
            bg_menu_shown = true;
        }

        if pane.listing.shown.is_empty() && pane.is_searching() {
            ui.painter().text(pos2(clip.center().x.min(content.center().x), content.top() + 70.0), Align2::CENTER_CENTER, "Searching…", FontId::proportional(15.0), dim);
        } else if pane.listing.shown.is_empty() && !pane.loading {
            let msg = if searching { "Nothing found in this folder or its subfolders" } else if !pane.filter.is_empty() { "No items match the filter" } else { "This folder is empty" };
            ui.painter().text(pos2(clip.center().x.min(content.center().x), content.top() + 70.0), Align2::CENTER_CENTER, msg, FontId::proportional(15.0), dim);
        } else if pane.loading && pane.listing.shown.is_empty() {
            ui.painter().text(pos2(clip.center().x.min(content.center().x), content.top() + 70.0), Align2::CENTER_CENTER, "Loading…", FontId::proportional(15.0), dim);
        }

        let vp_content = Rect::from_min_max(pos2(viewport.min.x, viewport.min.y), pos2(viewport.max.x, viewport.max.y));
        let (cells, headers) = pane.layout.visible(mode, w, vp_content);
        let shift = origin.to_vec2();
        let isz = m.icon_size;

        for (gi, hr) in headers {
            let g = &pane.listing.groups[gi];
            let r = hr.translate(shift);
            let resp = ui.interact(r, base.with(("hdr", gi)), Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(r, 0.0, theme::hover_fill(&visuals));
            }
            let chev = if g.collapsed { Glyph::ChevronRight } else { Glyph::ChevronDown };
            glyphs::paint(ui.painter(), Rect::from_center_size(pos2(r.left() + 18.0, r.center().y + 2.0), vec2(16.0, 16.0)), chev, dim);
            let hp = ui.painter().with_clip_rect(r);
            let t = hp.text(pos2(r.left() + 32.0, r.center().y + 2.0), Align2::LEFT_CENTER, &g.label, FontId::proportional(14.5), accent);
            let count = if g.total_size > 0 { format!("{}  ·  {}", g.items.len(), util::format_size(g.total_size)) } else { g.items.len().to_string() };
            hp.text(pos2(t.right() + 10.0, r.center().y + 2.0), Align2::LEFT_CENTER, count, FontId::proportional(12.5), dim);
            ui.painter().line_segment([pos2(r.left() + 6.0, r.bottom() - 2.0), pos2(r.right() - 6.0, r.bottom() - 2.0)], Stroke::new(1.0_f32, theme::border(&visuals)));
            if resp.clicked() {
                evs.push(Ev::ToggleGroup(g.label.clone()));
            }
            if resp.double_clicked() {
                evs.push(Ev::SelectGroup(gi));
            }
            crate::ui::widgets::context_menu(&resp, |ui| {
                if ui.button("Select all in group").clicked() {
                    evs.push(Ev::SelectGroup(gi));
                    ui.close();
                }
                if ui.button("Collapse all groups").clicked() {
                    env.cmds.push(Cmd::CollapseGroups(true));
                    ui.close();
                }
                if ui.button("Expand all groups").clicked() {
                    env.cmds.push(Cmd::CollapseGroups(false));
                    ui.close();
                }
            });
        }

        let eff_h = pane.layout.item_h;
        let row_icon = m.row_icon(eff_h);
        let name_off = 12.0 + row_icon + 8.0;
        for (k, crect) in cells {
            let e = &pane.listing.raw[pane.listing.shown[k]];
            let rect = crect.translate(shift);
            let name = &e.name;
            let id = &e.id;
            let selected = pane.selected.contains(id);
            let is_cursor = active && pane.cursor.as_deref() == Some(id.as_str());
            let resp = ui.interact(rect, base.with(id), Sense::click_and_drag());
            let mut drop_target = false;
            if let (Some(d), Some(p)) = (env.drag.as_mut(), ptr) {
                let target_ok = e.is_dir || (env.launch_drops && !env.in_trash && crate::launch::accepts_drop(&e.path, &e.ext));
                if clip.contains(p) && rect.contains(p) && !d.paths.contains(&e.path) && target_ok && crate::ui::claim_drop(ui.ctx()) {
                    if e.is_dir {
                        d.hover = Some(DropTarget::Folder(e.path.clone()));
                        drop_target = true;
                    } else if env.launch_drops && !env.in_trash && crate::launch::accepts_drop(&e.path, &e.ext) {
                        d.hover = Some(DropTarget::Launch(e.path.clone()));
                        drop_target = true;
                    }
                }
            }
            let hovered = resp.hovered() && env.drag.is_none();
            let rounding = if mode == ViewMode::Icons { 8.0 } else { 3.0 };
            let inner = if mode == ViewMode::Icons { rect.shrink(2.0) } else { rect.shrink2(vec2(2.0, 0.5)) };
            // Being renamed: only the edit box shows, no highlight or outline around it (they made a doubled frame).
            let renaming = pane.rename.as_ref().is_some_and(|r| r.id == *id);
            // Hover and selection fade in and out (briefly: clicks still feel immediate).
            // While something is being dragged there's no fade: a drag over Windows' drag loop only redraws when the
            // mouse moves, so the fading-out highlight of a folder just passed could stay half lit and several
            // folders looked like the drop target. Exactly one lights up, the one it would land in.
            let fade = if env.drag.is_some() { 0.0 } else { 0.10 };
            let hover_t = ui.ctx().animate_bool_with_time(base.with(("hover", id)), (hovered || drop_target) && !selected && !renaming, fade);
            let select_t = ui.ctx().animate_bool_with_time(base.with(("select", id)), selected && !renaming, 0.08);
            if hover_t > 0.0 {
                ui.painter().rect_filled(inner, rounding, theme::hover_fill(&visuals).gamma_multiply(hover_t));
            }
            if select_t > 0.0 {
                let fill = if pane.bg_menu_open { theme::select_fill_inactive(&visuals) } else { theme::select_fill(&visuals) };
                ui.painter().rect_filled(inner, rounding, fill.gamma_multiply(select_t));
            }
            let landed_t = if e.is_dir { crate::ui::landed::strength(ui.ctx(), &e.path) } else { 0.0 };
            if drop_target {
                ui.painter().rect_stroke(inner, rounding, Stroke::new(1.5_f32, accent), eframe::egui::StrokeKind::Middle);
            } else if landed_t > 0.0 && !renaming {
                crate::ui::landed::paint(ui.painter(), inner, rounding, landed_t, visuals.dark_mode);
            } else if is_cursor && !renaming {
                ui.painter().rect_stroke(inner, rounding, Stroke::new(1.0_f32, accent.gamma_multiply(0.7)), eframe::egui::StrokeKind::Middle);
            }
            let dimmed = e.hidden || (!env.cut.is_empty() && env.cut.contains(&e.path));
            let plain_text = if selected { visuals.strong_text_color() } else { visuals.text_color() };
            // A folder's name colour (Folder color), everywhere its name shows.
            let folder_color = (e.is_dir && !env.in_trash && !env.in_archive).then(|| crate::foldericons::color(&e.path, e.modified)).flatten();
            let base_text = folder_color.unwrap_or(plain_text);
            let text_color = if dimmed { base_text.gamma_multiply(0.55) } else { base_text };
            // Colour rules' parts, turns and strikes (folder-colors.txt).
            let name_style = (!env.in_trash).then(|| crate::colorrules::style_for(&e.path, name, e.is_dir)).flatten();
            let look = util::NameLook::new(base_text, plain_text, name_style.clone()).faded(if dimmed { 0.55 } else { 1.0 });
            // Secondary text stays readable on the selection highlight.
            let sec_color = if selected { visuals.strong_text_color() } else { dim };
            let kind = fileicon::kind_of(&e.ext, e.is_dir);
            // Search results: hovering tells where the item is.
            let tip = match &e.folder {
                Some(f) if !f.is_empty() => format!("{name}\nin {f}"),
                Some(_) => format!("{name}\nin this folder"),
                None => name.clone(),
            };

            // What counts as "the file" for a right-click: its picture and its name. The rest of the tile or row is
            // empty space (worked out only when right-clicked).
            let mut hit = rect;
            let right_clicked = resp.secondary_clicked();
            let drag_starting = resp.drag_started_by(PointerButton::Primary);
            if mode == ViewMode::Icons {
                let top = if m.minimal { 5.0 } else { 8.0 };
                // Tiles take the folder's shape (wide for screenshots, tall for portraits).
                let bsz = tile_box(isz, tile_shown);
                let mut icon_rect = Rect::from_center_size(pos2(rect.center().x, rect.top() + top + bsz.y / 2.0), bsz);
                // Minimal: a type icon says little, so it makes room under it for a name you can read. A picture (also
                // one that's still on its way) keeps the whole tile, with the name on a strip over it.
                let picture = env.thumbs.is_some() && !e.is_dir && crate::thumbs::Thumbs::wants_thumb(&e.ext);
                let name_rows = if !m.minimal || picture { 0 } else { tile_name_rows(bsz.y) };
                if name_rows > 0 {
                    icon_rect.max.y = rect.bottom() - 3.0 - name_rows as f32 * TILE_NAME_ROW;
                }
                let (drawn, thumb_size) = paint_icon_or_thumb(ui, env, e, icon_rect, kind, dimmed, true);
                if let Some(t) = thumb_size {
                    if pane.wants_tile_samples() {
                        tile_notes.push((e.path.clone(), t));
                    }
                }
                let mut name_area = None;
                if name_rows > 0 && !renaming {
                    let galley = util::look_lines(ui.painter(), name, FontId::proportional(12.0), &look, rect.width() - 6.0, name_rows);
                    let at = pos2(rect.center().x, icon_rect.bottom() + 1.0);
                    name_area = Some(galley.rect.translate(at.to_vec2()));
                    ui.painter().galley(at, galley, look.base);
                } else if m.minimal && !renaming {
                    // Name on a dark strip over the lower edge of the picture.
                    // Square corners like the picture under it: rounded ones let tiny slivers of the picture show at
                    // the bottom corners.
                    // Pointed at, selected or under the keyboard cursor, it unfolds to the whole name. As wide as the
                    // picture, or up to the whole tile when the name needs it (tall pictures are narrow).
                    let strip_look = util::NameLook::new(folder_color.unwrap_or(Color32::WHITE), Color32::WHITE, name_style.clone());
                    let most = drawn.width().max(rect.width() - 4.0);
                    let rows = if hovered || selected || is_cursor { (((rect.bottom() - drawn.top()) / TILE_NAME_ROW) as usize).clamp(1, 5) } else { 1 };
                    let galley = util::look_lines(ui.painter(), name, FontId::proportional(12.0), &strip_look, most - 6.0, rows);
                    let w = (galley.size().x + 8.0).clamp(drawn.width(), most);
                    let h = (galley.size().y + 4.0).max(19.0);
                    // It unfolds downwards first, into the empty room a wide picture leaves in its tile.
                    let down = (h - 19.0).min(rect.bottom() - 3.0 - drawn.bottom()).max(0.0);
                    let strip = Rect::from_min_size(pos2(drawn.center().x - w / 2.0, drawn.bottom() + down - h), vec2(w, h));
                    // Its lower corners follow the thumbnail's rounding, or dark slivers would stick out past them.
                    let corners = match thumb_size {
                        Some(_) => {
                            let r = thumb_radius(drawn).round() as u8;
                            CornerRadius { nw: 0, ne: 0, sw: r, se: r }
                        }
                        None => CornerRadius::ZERO,
                    };
                    ui.painter().rect_filled(strip, corners, Color32::from_black_alpha(185));
                    ui.painter().with_clip_rect(strip).galley(pos2(strip.center().x, strip.top() + 2.0), galley, strip_look.base);
                } else if renaming {
                    if let Some(r) = pane.rename.as_mut() {
                        if name_rows > 0 {
                            let area = Rect::from_min_max(pos2(rect.left() + 3.0, icon_rect.bottom()), pos2(rect.right() - 3.0, rect.bottom() - 1.0));
                            rename_editor(ui, base, area, true, FontId::proportional(12.0), r, e.is_dir, &mut evs);
                        } else if m.minimal {
                            // Where the name strip was, over the bottom of the picture (under it there's no room: the
                            // next row or group header starts right there).
                            // The tile's width, not the picture's: a folder icon in a wide tile is narrow.
                            let area = Rect::from_min_max(pos2(rect.left() + 3.0, drawn.bottom() - 22.0), pos2(rect.right() - 3.0, drawn.bottom() - 1.0));
                            rename_editor(ui, base, area, true, FontId::proportional(12.0), r, e.is_dir, &mut evs);
                        } else {
                            let area = Rect::from_min_max(pos2(rect.left() + 3.0, icon_rect.bottom() + 2.0), pos2(rect.right() - 3.0, icon_rect.bottom() + 13.0 + m.tile_font()));
                            rename_editor(ui, base, area, true, FontId::proportional(m.tile_font()), r, e.is_dir, &mut evs);
                        }
                    }
                } else {
                    util::look_elided_centered(ui.painter(), pos2(rect.center().x, icon_rect.bottom() + 4.0), rect.width() - 10.0, name, FontId::proportional(m.tile_font()), &look);
                }
                if right_clicked || drag_starting {
                    hit = if m.minimal {
                        name_area.map_or(drawn, |name| drawn.union(name)).expand(2.0)
                    } else {
                        let tw = ui.painter().layout_no_wrap(name.clone(), FontId::proportional(m.tile_font()), text_color).size().x.min(rect.width() - 10.0);
                        let label = Rect::from_center_size(pos2(rect.center().x, icon_rect.bottom() + 4.0 + m.tile_font() * 0.7), vec2(tw + 8.0, m.tile_font() + 7.0));
                        drawn.union(label).expand(2.0)
                    };
                }
                if !renaming {
                    resp.clone().on_hover_text(&tip);
                }
            } else {
                let icon_rect = Rect::from_center_size(pos2(rect.left() + 12.0 + row_icon / 2.0, rect.center().y), vec2(row_icon, row_icon));
                if thumb_rows {
                    let _ = paint_icon_or_thumb(ui, env, e, icon_rect, kind, dimmed, true);
                } else {
                    paint_entry_icon(ui, env, e, icon_rect, kind, dimmed);
                }
                let name_x = rect.left() + name_off;
                let name_right = if mode == ViewMode::Details { cols.name_right.min(rect.right() - 12.0) } else { rect.right() - 6.0 };
                if right_clicked || drag_starting {
                    let tw = ui.painter().layout_no_wrap(name.clone(), text_font.clone(), text_color).size().x;
                    hit = Rect::from_min_max(rect.min, pos2((name_x + tw + 6.0).min(name_right + 6.0), rect.bottom()));
                }
                if renaming {
                    if let Some(r) = pane.rename.as_mut() {
                        let area = Rect::from_min_max(pos2(name_x - 4.0, rect.top()), pos2(name_right.max(name_x + 120.0), rect.bottom()));
                        rename_editor(ui, base, area, false, text_font.clone(), r, e.is_dir, &mut evs);
                    }
                } else {
                    util::look_elided(ui.painter(), pos2(name_x, rect.center().y), name_right - name_x, name, text_font.clone(), &look, true);
                    if mode == ViewMode::List {
                        let full_w = e.name.chars().count();
                        if full_w > m.label_chars || e.folder.is_some() {
                            resp.clone().on_hover_text(&tip);
                        }
                    }
                }
                if mode == ViewMode::Details {
                    if !e.is_dir {
                        ui.painter().text(pos2(cols.size.1, rect.center().y), Align2::RIGHT_CENTER, util::format_size(e.size), text_font.clone(), sec_color);
                    }
                    if let (Some((a, b)), Some(f)) = (cols.folder, &e.folder) {
                        let (text, color) = if f.is_empty() { ("This folder", sec_color.gamma_multiply(0.7)) } else { (f.as_str(), sec_color) };
                        util::text_elided(ui.painter(), pos2(a, rect.center().y), b - a, text, text_font.clone(), color);
                    }
                    if let Some((a, b)) = cols.modified {
                        util::text_elided(ui.painter(), pos2(a, rect.center().y), b - a, &util::format_time(e.modified), text_font.clone(), sec_color);
                    }
                    if let Some((a, b)) = cols.ty {
                        let text = match &e.origin {
                            // The folder it was deleted from.
                            Some(origin) => std::path::Path::new(origin).parent().map(|p| p.display().to_string()).unwrap_or_else(|| origin.clone()),
                            None => platform::type_name(&e.ext, e.is_dir),
                        };
                        util::text_elided(ui.painter(), pos2(a, rect.center().y), b - a, &text, text_font.clone(), sec_color);
                    }
                }
            }

            if resp.clicked() {
                evs.push(Ev::Click(id.clone(), mods.shift, mods.command));
            }
            if resp.middle_clicked() && e.is_dir {
                env.cmds.push(Cmd::OpenInNewTab(e.path.clone()));
            } else if resp.middle_clicked() && crate::edit::is_text(&e.path) {
                // Middle-click a text or script file: Edit it in the text editor.
                env.cmds.push(Cmd::Edit(vec![e.path.clone()]));
            }
            // Right-click: on the picture or name -> the file's menu. On empty space beside it -> the folder's menu,
            // unless the file is selected (then it's still the file's menu).
            let ctx_key = base.with(("ctx_bg", id));
            if right_clicked {
                let on_item = resp.interact_pointer_pos().is_none_or(|p| hit.contains(p));
                let as_bg = !selected && !on_item;
                ui.data_mut(|d| d.insert_temp(ctx_key, as_bg));
                if !as_bg && !selected {
                    evs.push(Ev::SelectOnly(id.clone()));
                }
            }
            let as_bg = ui.data(|d| d.get_temp::<bool>(ctx_key)).unwrap_or(false);
            if drag_starting {
                // From empty space beside a file (not on its picture or name): a selection box, as from the
                // empty area. A selected file still drags, like its right-click still gives its own menu.
                let press = ui.input(|i| i.pointer.press_origin()).or_else(|| resp.interact_pointer_pos());
                let on_item = press.is_none_or(|p| hit.contains(p));
                match press {
                    Some(p) if !selected && !on_item && env.drag.is_none() => {
                        let base_sel = if mods.command || mods.shift { pane.selected.clone() } else { HashSet::new() };
                        band_from_item = Some(Band { start: p - origin.to_vec2(), base: base_sel });
                    }
                    _ => evs.push(Ev::DragStart(id.clone())),
                }
            }
            if as_bg {
                if crate::ui::widgets::context_menu(&resp, |ui| {
                    menus::background_menu(ui, env.cmds, &pane.view, env.clip_has_files, &pane.dir, env.templates, env.in_trash);
                }).is_some() {
                    bg_menu_shown = true;
                }
            } else { crate::ui::widgets::context_menu(&resp, |ui| {
                let targets = if selected { selected_paths(&pane.listing, &pane.selected) } else { vec![e.path.clone()] };
                let single_dir = targets.len() == 1 && e.is_dir;
                let open_with = if targets.len() == 1 && !e.is_dir && !env.in_trash { platform::open_with_apps(&e.ext) } else { Vec::new() };
                // One shortcut / link: "Open file location" goes to what it points to.
                let targets_link = targets.len() == 1 && !env.in_trash && !env.in_archive && (e.ext == "lnk" || std::fs::symlink_metadata(&e.path).is_ok_and(|m| m.file_type().is_symlink()));
                let archive_ext = !env.in_archive && !targets.is_empty() && targets.iter().all(|t| crate::archive::is_archive(&crate::model::entry::ext_of(&t.to_string_lossy()))) && if selected { pane.sel_dirs == 0 } else { !e.is_dir };
                let location = (e.folder.is_some() && targets.len() == 1).then(|| targets[0].clone());
                let all_dirs = if selected { pane.listing.raw.iter().filter(|x| pane.selected.contains(&x.id)).all(|x| x.is_dir) } else { e.is_dir };
                // Sound files, or folders with songs somewhere inside (looked for in the background; the entries
                // appear once a song is found, and never on folders without any).
                let all_audio = !env.in_trash
                    && if selected {
                        pane.listing.raw.iter().filter(|x| pane.selected.contains(&x.id)).all(|x| !x.is_dir && crate::yuva::is_audio(&x.path))
                    } else {
                        !e.is_dir && crate::yuva::is_audio(&e.path)
                    };
                let all_text = !env.in_trash
                    && if selected {
                        pane.listing.raw.iter().filter(|x| pane.selected.contains(&x.id)).all(|x| !x.is_dir && crate::edit::is_text(&x.path))
                    } else {
                        !e.is_dir && crate::edit::is_text(&e.path)
                    };
                let all_audio = all_audio
                    || (!env.in_trash && !env.in_archive && all_dirs && {
                        let ctx = ui.ctx().clone();
                        let mut any = false;
                        for t in &targets {
                            if crate::yuva::folder_has_audio(t, &ctx) == Some(true) {
                                any = true;
                            }
                        }
                        any
                    });
                menus::item_menu(
                    ui,
                    env.cmds,
                    &menus::ItemMenu {
                        targets,
                        single_dir,
                        clip_has_files: env.clip_has_files,
                        split: env.split,
                        open_with,
                        archive: archive_ext,
                        sections: env.sections.to_vec(),
                        in_trash: env.in_trash,
                        in_archive: env.in_archive,
                        location,
                        link: targets_link,
                        all_dirs,
                        all_audio,
                        all_text,
                    },
                );
            }); }
        }

        // The pane itself is where a drop would land (not a folder in it): outline it, so with two panes it's
        // clear which one gets the files.
        if let (Some(d), Some(p)) = (env.drag.as_ref(), ptr) {
            if clip.contains(p) && d.hover.as_ref() == Some(&DropTarget::Folder(pane.dir.clone())) {
                ui.painter().rect_stroke(clip.shrink(2.0), 6.0, Stroke::new(2.0_f32, accent), egui::StrokeKind::Inside);
            }
        }

        if band_from_item.is_some() {
            pane.band = band_from_item;
        }
        // The box started on a file ends when the button comes up (it isn't the background's drag).
        if pane.band.is_some() && !ui.input(|i| i.pointer.primary_down()) {
            pane.band = None;
        }
        // Rubber-band selection.
        if let (Some(band), Some(p)) = (pane.band.as_ref(), ptr) {
            let cur = p - origin.to_vec2();
            let band_rect = Rect::from_two_pos(band.start, cur);
            ui.painter().rect(band_rect.translate(shift), 2.0, theme::select_fill(&visuals), Stroke::new(1.0_f32, accent), egui::StrokeKind::Middle);
            let names: Vec<String> = pane.layout.hits(mode, w, band_rect).into_iter().map(|k| pane.listing.raw[pane.listing.shown[k]].id.clone()).collect();
            evs.push(Ev::Band(names));
        }

        // The window (or the pane) was resized and the files flowed into a different number of columns: the
        // selected file would drift out of sight, so follow it.
        let cols_id = base.with("yile_last_cols");
        let cols_now = pane.layout.cols;
        let cols_before = ui.data(|d| d.get_temp::<usize>(cols_id));
        if cols_before.is_some_and(|c| c != cols_now) && pane.cursor.as_ref().is_some_and(|c| pane.selected.contains(c)) && pane.band.is_none() {
            pane.reveal = true;
        }
        ui.data_mut(|d| d.insert_temp(cols_id, cols_now));

        // Keep the keyboard cursor on screen.
        // (Not on the frame a remembered scroll position is put back: the cursor is checked against it next frame.)
        if pane.reveal && !restoring {
            pane.reveal = false;
            if let Some(r) = pane.cursor.as_deref().and_then(|c| pane.listing.shown_pos(c)).and_then(|k| pane.layout.rect_of(mode, w, k)) {
                ui.scroll_to_rect(r.translate(shift), None);
            }
        }
        pane.bg_menu_open = bg_menu_shown;
    });
    pane.scroll_x = out_area.state.offset.x;
    pane.scroll_y = out_area.state.offset.y;
    let room = out_area.content_size - out_area.inner_rect.size();
    ui.data_mut(|d| d.insert_temp(max_key, if horizontal { room.x } else { room.y }));
    for (path, size) in tile_notes {
        pane.note_thumb_shape(&path, size.x, size.y);
    }
    if mode == ViewMode::Icons {
        pane.decide_tile_shape();
        if pane.wants_tile_samples() {
            // Keep looking until it decides (thumbnails arrive between frames).
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
        }
    }

    for ev in evs {
        match ev {
            Ev::Click(n, shift, ctrl) => {
                // Our own double-click detection: egui keeps counting clicks across folders, so a quick double
                // click right after opening a folder used to count as a triple click and do nothing.
                let now = std::time::Instant::now();
                let double = !shift && !ctrl && pane.last_click.as_ref().is_some_and(|(prev, t)| *prev == n && now.duration_since(*t).as_millis() < 450);
                pane.click(&n, shift, ctrl);
                if double {
                    pane.last_click = None;
                    if let Some(e) = pane.listing.get(&n) {
                        env.cmds.push(Cmd::Open(e.path.clone()));
                    }
                } else {
                    pane.last_click = Some((n, now));
                }
            }
            Ev::SelectOnly(n) => pane.select_only(&n),
            Ev::DragStart(n) => {
                if !pane.selected.contains(&n) {
                    pane.select_only(&n);
                }
                *env.drag = Some(DragState { paths: pane.selected_paths(), from_dir: pane.dir.clone(), ext_pos: None, ext_keys: (false, false), url: false, hover: None, flipped: false });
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
    out
}

/// Draws the file-type icon, or its thumbnail (fitted, with a faint backdrop) when one is ready. Returns where it
/// went and the thumbnail's size (if it was one). Icons stay square inside a non-square box.
/// How far to scroll this frame while dragging (None: not dragging, or nothing to do). `ext` is the pointer of a drag
/// from another program (egui doesn't see that one). The wheel counts while the pointer is over the pane; the edge
/// zones (40 px inside, and a little outside for drags that started in Yile) scroll by themselves.
/// Edge scrolling during a drag, per scroll area (`id`): whether the pointer has been well inside the area yet, and
/// since when it has been waiting in an edge zone.
#[derive(Clone, Copy, Default)]
struct EdgeScroll {
    armed: bool,
    since: Option<f64>,
}

/// While something is dragged: the area's new scroll offset (or None to leave it), from the mouse wheel and from
/// holding the pointer near an edge. `offset` is where it is now, `max` the furthest it can go.
///
/// Edge scrolling only starts once the pointer has been well inside the area during this drag, and after a short
/// pause at the edge, like Explorer: a drag coming in from another window (Yuva beside Yile) crosses the edge zone on
/// its way in and must not scroll. Nothing moves when there's nothing to scroll (no jitter at the ends).
pub fn drag_scroll(ui: &Ui, id: egui::Id, ext: Option<egui::Pos2>, dragging: bool, area: Rect, horizontal: bool, offset: f32, max: f32) -> Option<f32> {
    if !dragging {
        ui.data_mut(|d| d.remove::<EdgeScroll>(id));
        return None;
    }
    let max = max.max(0.0);
    let p = ext.or_else(|| ui.input(|i| i.pointer.latest_pos()))?;
    let mut st: EdgeScroll = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    let mut step = 0.0;
    if area.contains(p) {
        let wheel = ui.input(|i| i.smooth_scroll_delta);
        step -= if horizontal { wheel.x + wheel.y } else { wheel.y };
    }
    const ZONE: f32 = 40.0;
    const OUTSIDE: f32 = 30.0;
    const DWELL: f64 = 0.25; // seconds at the edge before it starts
    const MAX_SPEED: f32 = 1400.0; // points per second, right at the edge
    let (pos, lo, hi, across, across_lo, across_hi) =
        if horizontal { (p.x, area.left(), area.right(), p.y, area.top(), area.bottom()) } else { (p.y, area.top(), area.bottom(), p.x, area.left(), area.right()) };
    let in_band = across >= across_lo && across <= across_hi;
    if in_band && pos >= lo + ZONE && pos <= hi - ZONE {
        st.armed = true;
    }
    let closeness = if !in_band || max <= 0.0 {
        0.0
    } else if pos < lo + ZONE && pos > lo - OUTSIDE && offset > 0.0 {
        -((lo + ZONE - pos) / ZONE).min(1.0)
    } else if pos > hi - ZONE && pos < hi + OUTSIDE && offset < max {
        ((pos - (hi - ZONE)) / ZONE).min(1.0)
    } else {
        0.0
    };
    if closeness != 0.0 && st.armed {
        let now = ui.input(|i| i.time);
        let since = *st.since.get_or_insert(now);
        if now - since >= DWELL {
            let dt = ui.input(|i| i.stable_dt).min(0.05);
            // Gentle at the zone's start, quick at the edge.
            step += closeness.signum() * closeness * closeness * MAX_SPEED * dt;
        }
        ui.ctx().request_repaint();
    } else {
        st.since = None;
    }
    ui.data_mut(|d| d.insert_temp(id, st));
    let new = (offset + step).clamp(0.0, max);
    ((new - offset).abs() > 0.01).then_some(new)
}

/// Corner rounding of a thumbnail: a few points at most, less on small ones.
fn thumb_radius(img: Rect) -> f32 {
    (img.width().min(img.height()) * 0.03).clamp(1.0, 4.0)
}

fn paint_icon_or_thumb(ui: &Ui, env: &mut PaneEnv, e: &crate::model::FileEntry, rect: Rect, kind: fileicon::Kind, dimmed: bool, allow_thumb: bool) -> (Rect, Option<egui::Vec2>) {
    let thumb = if allow_thumb { env.thumbs.as_mut().and_then(|t| t.get(e)) } else { None };
    if let Some((tid, tsize, alpha)) = thumb {
        let scale = (rect.width() / tsize.x).min(rect.height() / tsize.y);
        let img = Rect::from_center_size(rect.center(), tsize * scale);
        if alpha < 1.0 {
            ui.ctx().request_repaint();
        }
        ui.painter().rect_filled(img.expand(1.0), 3.0, Color32::from_black_alpha((40.0 * alpha) as u8));
        let tint = if dimmed { Color32::from_white_alpha(120) } else { Color32::WHITE };
        // Barely rounded corners: just takes the hard edge off pictures and videos.
        let shape = egui::epaint::RectShape::filled(img, thumb_radius(img), tint.gamma_multiply(alpha)).with_texture(tid, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)));
        ui.painter().add(shape);
        (img, Some(tsize))
    } else {
        let side = rect.width().min(rect.height());
        let square = Rect::from_center_size(rect.center(), vec2(side, side));
        paint_entry_icon(ui, env, e, square, kind, dimmed);
        (square, None)
    }
}

/// The type icon; a folder with a custom icon gets that picture.
fn paint_entry_icon(ui: &Ui, env: &PaneEnv, e: &crate::model::FileEntry, rect: Rect, kind: fileicon::Kind, dimmed: bool) {
    let loose = folder_is_loose(env, e);
    let custom = (e.is_dir && !env.in_trash && !env.in_archive).then(|| crate::foldericons::look(&e.path, e.modified, loose)).flatten();
    if let Some(look) = custom {
        fileicon::paint_custom_folder(ui.painter(), rect, &look, dimmed);
    } else if e.is_dir && !env.in_trash && !env.in_archive {
        let tint = fileicon::folder_tint(crate::foldericons::color(&e.path, e.modified), &e.path, &e.name);
        fileicon::paint_folder(ui.painter(), rect, dimmed, loose, tint, crate::specialfolders::of(&e.path));
    } else {
        fileicon::paint_ex(ui.painter(), rect, kind, &e.ext, dimmed, loose);
    }
    if e.is_dir && env.mounts.iter().any(|m| *m == e.path) {
        paint_mount_badge(ui, rect, dimmed);
    }
}

/// A drive is mounted on this folder: a small drive mark on a dark disc in the icon's lower-right corner.
fn paint_mount_badge(ui: &Ui, rect: Rect, dimmed: bool) {
    let d = (rect.width() * 0.46).clamp(10.0, 40.0);
    let c = pos2(rect.right() - d * 0.45, rect.bottom() - d * 0.45);
    let alpha = if dimmed { 0.5 } else { 1.0 };
    ui.painter().circle_filled(c, d / 2.0, Color32::from_black_alpha((190.0 * alpha) as u8));
    let accent = theme::accent(ui.visuals().dark_mode).gamma_multiply(alpha);
    crate::ui::glyphs::paint(ui.painter(), Rect::from_center_size(c, vec2(d * 0.7, d * 0.7)), crate::ui::glyphs::Glyph::Drive, accent);
}

/// A folder with loose files gets the paper-sheet icon (when the setting is on).
fn folder_is_loose(env: &PaneEnv, e: &crate::model::FileEntry) -> bool {
    e.is_dir && env.loose && crate::loose::query(&e.path, e.modified)
}

/// The inline rename box: as tall as the text and as wide as the name (plus room to type), like Explorer's, inside
/// `area` (rows: left-aligned and centred vertically; Icons: centred under the picture).
#[allow(clippy::too_many_arguments)]
fn rename_editor(ui: &mut Ui, base: egui::Id, area: Rect, centered: bool, font: FontId, r: &mut Rename, is_dir: bool, evs: &mut Vec<Ev>) {
    let id = base.with("rename_edit");
    let (mx, my) = (4.0, 2.0);
    if centered {
        icon_rename_editor(ui, id, area, font, r, is_dir, evs, mx, my);
        return;
    }
    let galley = ui.painter().layout_no_wrap(if r.text.is_empty() { "W".into() } else { r.text.clone() }, font.clone(), Color32::WHITE);
    let h = (galley.size().y + 2.0 * my + 2.0).min(area.height());
    // Icons: the tile's width with the name centred (a box hugging a short name looked cramped under a big icon).
    // Rows: the name plus room to type, growing as you type.
    let w = if centered { area.width() } else { (galley.size().x + 2.0 * mx + 24.0).clamp(60.0_f32.min(area.width()), area.width()) };
    let rect = if centered {
        Rect::from_center_size(pos2(area.center().x, area.top() + h / 2.0), vec2(w, h))
    } else {
        Rect::from_min_size(pos2(area.left(), area.center().y - h / 2.0), vec2(w, h))
    };
    crate::ui::brackets::pair(ui.ctx(), id, &r.text, &mut r.brackets);
    let edit = egui::TextEdit::singleline(&mut r.text)
        .id(id)
        .font(font)
        .margin(Margin::symmetric(mx as i8, my as i8))
        .horizontal_align(if centered { egui::Align::Center } else { egui::Align::Min })
        .desired_width(rect.width() - 2.0 * mx);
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

/// Icons view: the tile's width, wrapping the name over as many lines as it needs (growing downward, above the
/// tiles below it) so a long name is shown whole while it's edited, instead of running out of a one-line box.
#[allow(clippy::too_many_arguments)]
fn icon_rename_editor(ui: &mut Ui, id: egui::Id, area: Rect, font: FontId, r: &mut Rename, is_dir: bool, evs: &mut Vec<Ev>, mx: f32, my: f32) {
    let wrap_w = (area.width() - 2.0 * mx).max(20.0);
    let galley = ui.painter().layout(if r.text.is_empty() { "W".into() } else { r.text.clone() }, font.clone(), Color32::WHITE, wrap_w);
    let size = vec2(area.width(), galley.size().y + 2.0 * my + 2.0);
    // Enter finishes, as in the other views (in a multi-line box it would add a line break).
    let focused = ui.memory(|m| m.has_focus(id));
    let enter = focused && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
    crate::ui::brackets::pair(ui.ctx(), id, &r.text, &mut r.brackets);
    let resp = egui::Area::new(id.with("float"))
        .order(egui::Order::Foreground)
        .fixed_pos(area.min)
        .show(ui.ctx(), |ui| {
            ui.add_sized(
                size,
                egui::TextEdit::multiline(&mut r.text)
                    .id(id)
                    .font(font)
                    .margin(Margin::symmetric(mx as i8, my as i8))
                    .horizontal_align(egui::Align::Center)
                    .desired_width(wrap_w)
                    .desired_rows(1),
            )
        })
        .inner;
    // A name has no line breaks (a pasted one could bring some).
    r.text.retain(|c| c != '\n' && c != '\r');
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
    let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
    if esc {
        evs.push(Ev::RenameCancel);
    } else if enter || resp.lost_focus() {
        evs.push(Ev::RenameCommit(r.text.clone()));
    }
}

#[cfg(test)]
mod column_tests {
    use super::*;

    fn shown(width: f32, search: bool) -> (bool, bool, bool) {
        let v = ViewSettings { mode: ViewMode::Details, ..ViewSettings::default() };
        let c = columns(0.0, width, &v, search);
        (c.folder.is_some(), c.modified.is_some(), c.ty.is_some())
    }

    #[test]
    fn search_results_keep_the_folder_column_longest() {
        // Wide: everything.
        assert_eq!(shown(1200.0, true), (true, true, true));
        // Narrower: Type goes first, then Date; the folder stays.
        assert_eq!(shown(800.0, true), (true, true, false));
        assert_eq!(shown(560.0, true), (true, false, false));
        // Plain folders are unchanged: no folder column, Date before Type.
        assert_eq!(shown(1200.0, false), (false, true, true));
        assert_eq!(shown(500.0, false), (false, true, false));
    }
}
