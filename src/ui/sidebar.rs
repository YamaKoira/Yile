use crate::{
    cmd::{Cmd, DragState, DropTarget},
    nav::drive_key,
    platform::DriveInfo,
    sidebar_cfg::{self, SectionKind, SidebarCfg},
    ui::{
        fileicon,
        glyphs::{self, Glyph},
        theme, util,
    },
};
use eframe::egui::{pos2, vec2, Align2, Color32, FontId, Rect, Response, Sense, Stroke, Ui};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SideDrag {
    Item { sec: usize, idx: usize },
    Section(usize),
    Drive(usize),
}

pub struct SideEnv<'a> {
    pub cfg: &'a mut SidebarCfg,
    pub drives: &'a [DriveInfo],
    pub current: &'a Path,
    pub cmds: &'a mut Vec<Cmd>,
    pub drag: &'a mut Option<DragState>,
    pub side_drag: &'a mut Option<SideDrag>,
    pub changed: &'a mut bool,
    pub trash_dirs: &'a [PathBuf],
    /// Mark folders that have loose files.
    pub loose: bool,
    /// Bookmarked programs and scripts take dropped files.
    pub launch_drops: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Rk {
    Header,
    Item,
    Drive,
}

struct RowInfo {
    rect: Rect,
    sec: usize,
    idx: usize,
    kind: Rk,
    /// Entries this row stands for (a collapsed group covers everything inside it).
    span: usize,
    /// Other entries can be dropped inside it (sub-groups and folders).
    holds: bool,
}

const ROW_H: f32 = 28.0;
const HEADER_H: f32 = 30.0;
const DRIVE_H: f32 = 54.0;
const SEP_H: f32 = 12.0;

/// Highlight for the row under the pointer / the current folder / a file-drop target.
/// Allocates a sidebar row shown at `factor` of its height (1 normally, less while its
/// group slides open or shut), clipped to that part. Returns the full-height rect to draw
/// in, so the row slides out from under the one above instead of squashing.
fn alloc_row(ui: &mut Ui, base_clip: Rect, w: f32, h: f32, factor: f32, sense: Sense) -> (Rect, Response) {
    let shown_h = (h * factor).round();
    let top_left = ui.cursor().min;
    ui.set_clip_rect(base_clip.intersect(Rect::from_min_size(top_left, vec2(w, shown_h))));
    let (shown, resp) = ui.allocate_exact_size(vec2(w, shown_h), sense);
    let full = Rect::from_min_size(shown.min - vec2(0.0, h - shown_h), vec2(w, h));
    (full, resp)
}

fn row_bg(ui: &Ui, r: Rect, selected: bool, hovered: bool, drop: bool) {
    row_bg_landed(ui, r, selected, hovered, drop, None);
}

/// `landed`: the folder this row opens, which lights up for a moment after files were copied or moved into it.
fn row_bg_landed(ui: &Ui, r: Rect, selected: bool, hovered: bool, drop: bool, landed: Option<&Path>) {
    let v = ui.visuals();
    let inner = r.shrink2(vec2(6.0, 1.0));
    if selected {
        ui.painter().rect_filled(inner, 6.0, theme::select_fill(v));
    } else if hovered || drop {
        ui.painter().rect_filled(inner, 6.0, theme::hover_fill(v));
    }
    if drop {
        ui.painter().rect_stroke(inner, 6.0, Stroke::new(1.5_f32, theme::accent(v.dark_mode)), eframe::egui::StrokeKind::Middle);
    } else if let Some(path) = landed {
        let t = crate::ui::landed::strength(ui.ctx(), path);
        crate::ui::landed::paint(ui.painter(), inner, 6.0, t, v.dark_mode);
    }
}

fn file_drop(ui: &Ui, r: Rect, drag: &mut Option<DragState>, target: DropTarget) -> bool {
    let ptr = drag.as_ref().and_then(|d| d.ext_pos).or_else(|| ui.input(|i| i.pointer.latest_pos()));
    if let (Some(d), Some(p)) = (drag.as_mut(), ptr) {
        if r.contains(p) && crate::ui::claim_drop(ui.ctx()) {
            d.hover = Some(target);
            return true;
        }
    }
    false
}

pub fn show(ui: &mut Ui, env: &mut SideEnv) {
    let v = ui.visuals().clone();
    let accent = theme::accent(v.dark_mode);
    let dim = v.weak_text_color();
    // Drives that aren't mounted (Linux) are listed on their own, below the others.
    let mounted: Vec<DriveInfo> = env.drives.iter().filter(|d| d.mounted).cloned().collect();
    let unmounted: Vec<DriveInfo> = env.drives.iter().filter(|d| !d.mounted).cloned().collect();
    let ordered = env.cfg.ordered_drives(&mounted);
    let mut rows: Vec<RowInfo> = Vec::new();
    let mut toggle: Option<usize> = None;
    let mut toggle_item: Option<(usize, usize)> = None;
    let dragging_side = env.side_drag.is_some();
    let mut start_drag: Option<SideDrag> = None;

    // During a drag (files onto a folder or group, or a sidebar row being moved) egui ignores the wheel, so the
    // sidebar scrolls itself, by wheel and near its top / bottom edge, as the folder view does.
    let offset_key = eframe::egui::Id::new("yile_sidebar_scroll_y");
    let offset: f32 = ui.data(|d| d.get_temp(offset_key)).unwrap_or(0.0);
    let max_key = eframe::egui::Id::new("yile_sidebar_scroll_max");
    let max: f32 = ui.data(|d| d.get_temp(max_key)).unwrap_or(0.0);
    let dragging = env.drag.is_some() || dragging_side;
    let ext = env.drag.as_ref().and_then(|d| d.ext_pos);
    let mut area = eframe::egui::ScrollArea::vertical().auto_shrink([false, false]);
    if let Some(to) = crate::ui::pane_view::drag_scroll(ui, offset_key.with("edge"), ext, dragging, ui.max_rect(), false, offset, max) {
        area = area.vertical_scroll_offset(to);
    }
    let scrolled = area.show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.add_space(4.0);
        let w = ui.available_width();
        // Rows of a collapsing / expanding group are clipped to the part still showing.
        let base_clip = ui.clip_rect();
        for si in 0..env.cfg.sections.len() {
            let sec = &env.cfg.sections[si];
            // ---- header ----
            let (hr, hresp) = alloc_row(ui, base_clip, w, HEADER_H, 1.0, Sense::click_and_drag());
            if hresp.hovered() && !dragging_side {
                ui.painter().rect_filled(hr.shrink2(vec2(6.0, 2.0)), 6.0, theme::hover_fill(&v));
            }
            let chev = if sec.collapsed { Glyph::ChevronRight } else { Glyph::ChevronDown };
            glyphs::paint(ui.painter(), Rect::from_center_size(pos2(hr.left() + 18.0, hr.center().y), vec2(14.0, 14.0)), chev, dim);
            ui.painter().text(pos2(hr.left() + 30.0, hr.center().y), Align2::LEFT_CENTER, sec.title.to_uppercase(), FontId::proportional(11.5), {
                // A coloured group title stays as subdued as the others, just tinted.
                sec.color.as_deref().and_then(crate::foldericons::color_of).map_or(dim, |c| c.gamma_multiply(0.62))
            });
            let normal = sec.kind == SectionKind::Normal;
            if normal && file_drop(ui, hr, env.drag, DropTarget::Section(si)) {
                ui.painter().rect_stroke(hr.shrink2(vec2(6.0, 2.0)), 6.0, Stroke::new(1.5_f32, accent), eframe::egui::StrokeKind::Middle);
            }
            if normal {
                let plus = Rect::from_center_size(pos2(hr.right() - 20.0, hr.center().y), vec2(20.0, 20.0));
                let pr = ui.interact(plus, ui.id().with(("side_plus", sec.id)), Sense::click());
                if pr.hovered() {
                    ui.painter().rect_filled(plus, 4.0, theme::hover_fill(&v));
                }
                glyphs::paint(ui.painter(), plus.shrink(4.0), Glyph::Plus, dim);
                if pr.on_hover_text("Add the current folder to this group").clicked() {
                    env.cmds.push(Cmd::SideAddFolder(si, env.current.to_path_buf()));
                }
            }
            if hresp.clicked() {
                toggle = Some(si);
            }
            if hresp.drag_started_by(eframe::egui::PointerButton::Primary) {
                start_drag = Some(SideDrag::Section(si));
            }
            crate::ui::widgets::context_menu(&hresp, |ui| {
                if normal {
                    if ui.button("Rename group…").clicked() {
                        env.cmds.push(Cmd::SideRenameSection(si));
                        ui.close();
                    }
                }
                if let Some(picked) = crate::ui::menus::color_menu(ui, "Group color") {
                    env.cmds.push(Cmd::SideColor(si, None, picked));
                }
                if normal {
                    if ui.button("New sub-group…").clicked() {
                        env.cmds.push(Cmd::SideNewSubGroup(si, sec.items.len(), 0));
                        ui.close();
                    }
                    if ui.button("Add Trash can here").clicked() {
                        env.cmds.push(Cmd::SideAddTrash(si));
                        ui.close();
                    }
                    if ui.button("Add separator").clicked() {
                        env.cmds.push(Cmd::SideAddSeparator(si, sec.items.len(), 0));
                        ui.close();
                    }
                }
                if ui.button("New group…").clicked() {
                    env.cmds.push(Cmd::SideNewGroup);
                    ui.close();
                }
                if normal {
                    ui.separator();
                    if ui.button("Remove group").clicked() {
                        env.cmds.push(Cmd::SideRemoveSection(si));
                        ui.close();
                    }
                }
            });
            rows.push(RowInfo { rect: hr, sec: si, idx: 0, kind: Rk::Header, span: 1, holds: false });
            // Opening and closing slide (150 ms): every row below shows at this share of its height.
            let sec_open = ui.ctx().animate_bool_with_time(eframe::egui::Id::new(("yile_side_section", sec.id)), !sec.collapsed, 0.15);
            if sec_open <= 0.0 {
                continue;
            }

            match sec.kind {
                SectionKind::Normal => {
                    // The groups this item is inside: (indent, how open each one is).
                    let mut parents: Vec<(u8, f32)> = Vec::new();
                    for (ii, item) in sec.items.iter().enumerate() {
                        while parents.last().is_some_and(|(lvl, _)| *lvl >= item.indent) {
                            parents.pop();
                        }
                        let factor = sec_open * parents.iter().map(|(_, open)| *open).product::<f32>();
                        let kids = sidebar_cfg::has_children(&sec.items, ii);
                        let holds = sidebar_cfg::holds(item);
                        if item.group || kids {
                            let open = ui.ctx().animate_bool_with_time(eframe::egui::Id::new(("yile_side_group", sec.id, ii, &item.name)), !item.collapsed, 0.15);
                            parents.push((item.indent, open));
                        }
                        if factor <= 0.0 {
                            continue;
                        }
                        let off = item.indent as f32 * 14.0;
                        let span = if (item.group || kids) && item.collapsed { env.cfg.block_len(si, ii) } else { 1 };
                        if item.separator {
                            let (r, resp) = alloc_row(ui, base_clip, w, SEP_H, factor, Sense::click_and_drag());
                            ui.painter().line_segment([pos2(r.left() + 14.0 + off, r.center().y), pos2(r.right() - 14.0, r.center().y)], Stroke::new(1.0_f32, theme::border(&v)));
                            if resp.drag_started_by(eframe::egui::PointerButton::Primary) {
                                start_drag = Some(SideDrag::Item { sec: si, idx: ii });
                            }
                            crate::ui::widgets::context_menu(&resp, |ui| {
                                if ui.button("Remove separator").clicked() {
                                    env.cmds.push(Cmd::SideRemoveItem(si, ii));
                                    ui.close();
                                }
                            });
                            rows.push(RowInfo { rect: r, sec: si, idx: ii, kind: Rk::Item, span, holds });
                            continue;
                        }
                        if item.trash {
                            let (r, resp) = alloc_row(ui, base_clip, w, ROW_H, factor, Sense::click_and_drag());
                            let drop = file_drop(ui, r, env.drag, DropTarget::Trash);
                            let here = crate::trash::is_trash_dir(env.current);
                            row_bg(ui, r, here, resp.hovered() && env.drag.is_none() && !dragging_side, drop);
                            glyphs::paint(ui.painter(), Rect::from_center_size(pos2(r.left() + 24.0 + off, r.center().y), vec2(20.0, 20.0)), Glyph::Trash, if here { v.strong_text_color() } else { v.text_color() });
                            util::text_elided(ui.painter(), pos2(r.left() + 42.0 + off, r.center().y), r.width() - 54.0 - off, &item.name, FontId::proportional(14.0), if here { v.strong_text_color() } else { v.text_color() });
                            if resp.clicked() {
                                env.cmds.push(Cmd::OpenTrash);
                            }
                            if resp.drag_started_by(eframe::egui::PointerButton::Primary) {
                                start_drag = Some(SideDrag::Item { sec: si, idx: ii });
                            }
                            crate::ui::widgets::context_menu(&resp, |ui| {
                                if ui.button("Open trash").clicked() {
                                    env.cmds.push(Cmd::OpenTrash);
                                    ui.close();
                                }
                                for d in env.trash_dirs {
                                    if ui.button(format!("Open {}", d.display())).clicked() {
                                        env.cmds.push(Cmd::OpenInNewTab(d.clone()));
                                        ui.close();
                                    }
                                }
                                ui.separator();
                                if ui.button("Indent (under the entry above)").clicked() {
                                    env.cmds.push(Cmd::SideIndent(si, ii, 1));
                                    ui.close();
                                }
                                if ui.button("Outdent").clicked() {
                                    env.cmds.push(Cmd::SideIndent(si, ii, -1));
                                    ui.close();
                                }
                                if ui.button("Remove from sidebar").clicked() {
                                    env.cmds.push(Cmd::SideRemoveItem(si, ii));
                                    ui.close();
                                }
                            });
                            rows.push(RowInfo { rect: r, sec: si, idx: ii, kind: Rk::Item, span, holds });
                            continue;
                        }
                        let path = PathBuf::from(&item.path);
                        let (r, resp) = alloc_row(ui, base_clip, w, ROW_H, factor, Sense::click_and_drag());
                        let is_folder = !item.file && !item.group;
                        let launcher = item.file && env.launch_drops && {
                            let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
                            env.drag.as_ref().is_some_and(|d| !d.paths.contains(&path)) && crate::launch::accepts_drop(&path, &ext)
                        };
                        let drop = (is_folder && file_drop(ui, r, env.drag, DropTarget::Folder(path.clone())))
                            || (launcher && file_drop(ui, r, env.drag, DropTarget::Launch(path.clone())));
                        row_bg_landed(ui, r, is_folder && env.current == path, resp.hovered() && env.drag.is_none() && !dragging_side, drop, is_folder.then_some(path.as_path()));
                        let c = pos2(r.left() + 24.0 + off, r.center().y);
                        if item.group {
                            let chev = if item.collapsed { Glyph::ChevronRight } else { Glyph::ChevronDown };
                            // In the entries' columns (the arrow where an icon goes), so a sub-group sits one step inside
                            // its group title instead of level with it.
                            glyphs::paint(ui.painter(), Rect::from_center_size(c, vec2(14.0, 14.0)), chev, dim);
                            util::text_elided(ui.painter(), pos2(r.left() + 42.0 + off, r.center().y), r.width() - 54.0 - off, &item.name, FontId::proportional(14.0), item.color.as_deref().and_then(crate::foldericons::color_of).unwrap_or(v.strong_text_color()));
                        } else {
                            if item.home {
                                glyphs::paint(ui.painter(), Rect::from_center_size(c, vec2(18.0, 18.0)), Glyph::Home, accent);
                            } else if item.file {
                                let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
                                fileicon::paint(ui.painter(), Rect::from_center_size(c, vec2(18.0, 18.0)), fileicon::kind_of(&ext, false), &ext, false);
                            } else {
                                let loose = env.loose && crate::loose::query_periodic(&path);
                                let ir = Rect::from_center_size(c, vec2(18.0, 18.0));
                                match crate::foldericons::look_periodic(&path, loose) {
                                    Some(look) => fileicon::paint_custom_folder(ui.painter(), ir, &look, false),
                                    None => {
                                        let tint = fileicon::folder_tint(crate::foldericons::color_periodic(&path), &path, &item.name);
                                        fileicon::paint_folder(ui.painter(), ir, false, loose, tint, crate::specialfolders::of(&path));
                                    }
                                }
                            }
                            let plain = if is_folder && env.current == path { v.strong_text_color() } else { v.text_color() };
                            let look = if is_folder && !item.home {
                                let base = crate::foldericons::color_periodic(&path).unwrap_or(plain);
                                util::NameLook::new(base, plain, crate::colorrules::style_for(&path, &item.name, true))
                            } else {
                                // Files only take the rules' <<parts>>.
                                let style = (!is_folder && !item.home).then(|| crate::colorrules::style_for(&path, &item.name, false)).flatten();
                                util::NameLook::new(plain, plain, style)
                            };
                            util::look_elided(ui.painter(), pos2(r.left() + 42.0 + off, r.center().y), r.width() - 54.0 - off - if kids { 22.0 } else { 0.0 }, &item.name, FontId::proportional(14.0), &look, false);
                        }
                        // A folder with entries under it: a small arrow at the right end of its row folds them (where a
                        // group title has its +, so nothing pokes out to the left); the rest of the row opens the folder.
                        let mut arrow_clicked = false;
                        if kids && !item.group {
                            let ar = Rect::from_center_size(pos2(r.right() - 20.0, r.center().y), vec2(12.0, 12.0));
                            let aresp = ui.interact(ar.expand(3.0), ui.id().with(("side_fold", sec.id, ii)), Sense::click());
                            let chev = if item.collapsed { Glyph::ChevronRight } else { Glyph::ChevronDown };
                            glyphs::paint(ui.painter(), ar, chev, if aresp.hovered() { v.text_color() } else { dim });
                            if aresp.clicked() {
                                toggle_item = Some((si, ii));
                                arrow_clicked = true;
                            }
                        }
                        if item.group {
                            if resp.clicked() {
                                toggle_item = Some((si, ii));
                            }
                        } else if arrow_clicked {
                        } else if kids && resp.clicked() && {
                            // As in the file list, only the icon and name are "the folder": a click on the empty rest
                            // of the row folds / unfolds what's nested under it instead of opening it.
                            let name_w = ui.painter().layout_no_wrap(item.name.clone(), FontId::proportional(14.0), Color32::WHITE).size().x;
                            let name_end = r.left() + 42.0 + off + name_w.min(r.width() - 76.0 - off) + 6.0;
                            let icon_start = r.left() + 13.0 + off;
                            resp.interact_pointer_pos().is_some_and(|p| p.x < icon_start || p.x > name_end)
                        } {
                            toggle_item = Some((si, ii));
                        } else if item.file {
                            if resp.clicked() {
                                env.cmds.push(Cmd::Open(path.clone()));
                            }
                        } else {
                            nav_clicks(&resp, &path, env.cmds);
                        }
                        if resp.drag_started_by(eframe::egui::PointerButton::Primary) {
                            start_drag = Some(SideDrag::Item { sec: si, idx: ii });
                        }
                        crate::ui::widgets::context_menu(&resp, |ui| {
                            if is_folder && ui.button("Open in new tab").clicked() {
                                env.cmds.push(Cmd::OpenInNewTab(path.clone()));
                                ui.close();
                            }
                            if is_folder && ui.button("Open in new window").clicked() {
                                env.cmds.push(Cmd::OpenInNewWindow(path.clone()));
                                ui.close();
                            }
                            if ui.button("Rename…").clicked() {
                                env.cmds.push(Cmd::SideRenameItem(si, ii));
                                ui.close();
                            }
                            ui.separator();
                            if item.group {
                                if let Some(picked) = crate::ui::menus::color_menu(ui, "Sub-group color") {
                                    env.cmds.push(Cmd::SideColor(si, Some(ii), picked));
                                }
                            }
                            if item.group && ui.button("New sub-group inside…").clicked() {
                                env.cmds.push(Cmd::SideNewSubGroup(si, ii + env.cfg.block_len(si, ii), item.indent + 1));
                                ui.close();
                            }
                            if ui.button("New sub-group below…").clicked() {
                                env.cmds.push(Cmd::SideNewSubGroup(si, ii + env.cfg.block_len(si, ii), item.indent));
                                ui.close();
                            }
                            if ui.button("Add separator below").clicked() {
                                env.cmds.push(Cmd::SideAddSeparator(si, ii + env.cfg.block_len(si, ii), item.indent));
                                ui.close();
                            }
                            if ui.button("Indent (under the entry above)").clicked() {
                                env.cmds.push(Cmd::SideIndent(si, ii, 1));
                                ui.close();
                            }
                            if ui.button("Outdent").clicked() {
                                env.cmds.push(Cmd::SideIndent(si, ii, -1));
                                ui.close();
                            }
                            ui.separator();
                            if ui.button(if item.group { "Remove group (keep its entries)" } else { "Remove from sidebar" }).clicked() {
                                env.cmds.push(Cmd::SideRemoveItem(si, ii));
                                ui.close();
                            }
                        });
                        rows.push(RowInfo { rect: r, sec: si, idx: ii, kind: Rk::Item, span, holds });
                    }
                    if sec.items.is_empty() {
                        let (r, _) = alloc_row(ui, base_clip, w, 24.0, sec_open, Sense::hover());
                        ui.painter().text(pos2(r.left() + 16.0, r.center().y), Align2::LEFT_CENTER, "Drag folders or files here", FontId::proportional(12.5), dim);
                    }
                }
                SectionKind::Drives => {
                    for (di, dr) in ordered.iter().enumerate() {
                        let (r, resp) = alloc_row(ui, base_clip, w, DRIVE_H, sec_open, Sense::click_and_drag());
                        let drop = file_drop(ui, r, env.drag, DropTarget::Folder(dr.path.clone()));
                        let here = drive_key(env.current) == drive_key(&dr.path);
                        row_bg_landed(ui, r, here, resp.hovered() && env.drag.is_none() && !dragging_side, drop, Some(dr.path.as_path()));
                        glyphs::paint(ui.painter(), Rect::from_center_size(pos2(r.left() + 24.0, r.top() + 17.0), vec2(20.0, 20.0)), Glyph::Drive, accent);
                        let letter = dr.path.to_string_lossy().trim_end_matches(['\\', '/']).to_owned();
                        let label = if dr.label.is_empty() { if dr.removable { "Removable Disk".to_owned() } else { "Local Disk".to_owned() } } else { dr.label.clone() };
                        // Windows: "Data (H:)". Linux: the name only; where it's mounted shows on hover.
                        let text = if cfg!(windows) { format!("{label} ({letter})") } else { label };
                        util::text_elided(ui.painter(), pos2(r.left() + 42.0, r.top() + 17.0), r.width() - 54.0, &text, FontId::proportional(14.0), if here { v.strong_text_color() } else { v.text_color() });
                        if dr.total > 0 {
                            let used = (dr.total - dr.free.min(dr.total)) as f32 / dr.total as f32;
                            let bar = Rect::from_min_size(pos2(r.left() + 42.0, r.top() + 29.0), vec2(r.width() - 58.0, 4.0));
                            ui.painter().rect_filled(bar, 2.0, if here { Color32::from_white_alpha(50) } else { theme::border(&v) });
                            let col = if used > 0.9 { Color32::from_rgb(226, 84, 84) } else { accent };
                            ui.painter().rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * used, 4.0)), 2.0, col);
                            ui.painter().text(pos2(r.left() + 42.0, r.top() + 42.0), Align2::LEFT_CENTER, format!("{} free of {}", util::format_size(dr.free), util::format_size(dr.total)), FontId::proportional(11.5), if here { v.strong_text_color() } else { dim });
                        }
                        nav_clicks(&resp, &dr.path, env.cmds);
                        if resp.drag_started_by(eframe::egui::PointerButton::Primary) {
                            start_drag = Some(SideDrag::Drive(di));
                        }
                        let resp = if cfg!(windows) { resp } else { resp.on_hover_text(dr.path.to_string_lossy()) };
                        crate::ui::widgets::context_menu(&resp, |ui| {
                            if ui.button("Open in new tab").clicked() {
                                env.cmds.push(Cmd::OpenInNewTab(dr.path.clone()));
                                ui.close();
                            }
                            if ui.button("Properties").clicked() {
                                env.cmds.push(Cmd::Properties(vec![dr.path.clone()]));
                                ui.close();
                            }
                            if ui.button("Folder color rules for this drive…").on_hover_text("Color folders on this drive by name (\"red Downloads\")").clicked() {
                                env.cmds.push(Cmd::ColorRules(Some(dr.path.clone())));
                                ui.close();
                            }
                            if cfg!(windows) && dr.removable {
                                ui.separator();
                                if ui.button("Safely remove").clicked() {
                                    env.cmds.push(Cmd::SafelyRemove(dr.path.clone()));
                                    ui.close();
                                }
                            }
                            // Linux: drives mounted by the desktop (USB sticks, other partitions) can be unmounted.
                            if !cfg!(windows) && !dr.device.is_empty() && dr.path != std::path::Path::new("/") {
                                ui.separator();
                                if ui.button("Unmount").clicked() {
                                    env.cmds.push(Cmd::Unmount(dr.device.clone()));
                                    ui.close();
                                }
                            }
                        });
                        rows.push(RowInfo { rect: r, sec: si, idx: di, kind: Rk::Drive, span: 1, holds: false });
                    }
                    // Linux: drives that aren't mounted yet. Clicking one mounts it and opens it.
                    if !unmounted.is_empty() && sec_open > 0.0 {
                        let (r, _) = alloc_row(ui, base_clip, w, 22.0, sec_open, Sense::hover());
                        ui.painter().text(pos2(r.left() + 16.0, r.center().y), Align2::LEFT_CENTER, "Not mounted", FontId::proportional(11.5), dim);
                        for dr in &unmounted {
                            let (r, resp) = alloc_row(ui, base_clip, w, 30.0, sec_open, Sense::click());
                            row_bg(ui, r, false, resp.hovered(), false);
                            glyphs::paint(ui.painter(), Rect::from_center_size(pos2(r.left() + 24.0, r.center().y), vec2(18.0, 18.0)), Glyph::Drive, dim);
                            let text = format!("{} \u{2022} {}", dr.label, util::format_size(dr.total));
                            util::text_elided(ui.painter(), pos2(r.left() + 42.0, r.center().y), r.width() - 54.0, &text, FontId::proportional(13.0), dim);
                            let resp = resp.on_hover_text(format!("{}: click to mount and open", dr.device));
                            if resp.clicked() {
                                env.cmds.push(Cmd::Mount(dr.device.clone()));
                            }
                        }
                    }
                }
            }
        }
        ui.set_clip_rect(base_clip);
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_space(14.0);
            if ui.add(eframe::egui::Button::new("+ New group").frame(false)).clicked() {
                env.cmds.push(Cmd::SideNewGroup);
            }
        });
    });
    ui.data_mut(|d| {
        d.insert_temp(offset_key, scrolled.state.offset.y);
        d.insert_temp(max_key, scrolled.content_size.y - scrolled.inner_rect.height());
    });

    if let Some((si, ii)) = toggle_item {
        if let Some(it) = env.cfg.sections.get_mut(si).and_then(|s| s.items.get_mut(ii)) {
            it.collapsed = !it.collapsed;
            *env.changed = true;
        }
    }
    if let Some(si) = toggle {
        env.cfg.sections[si].collapsed = !env.cfg.sections[si].collapsed;
        *env.changed = true;
    }
    if start_drag.is_some() && env.drag.is_none() {
        *env.side_drag = start_drag;
    }
    reorder(ui, env, &rows, &ordered, accent);
}

/// While a sidebar entry is being dragged: show where it will land, and apply the move on release.
fn reorder(ui: &mut Ui, env: &mut SideEnv, rows: &[RowInfo], ordered: &[DriveInfo], accent: Color32) {
    let Some(sd) = *env.side_drag else { return };
    let (pointer, down) = ui.input(|i| (i.pointer.latest_pos(), i.pointer.primary_down()));
    let Some(p) = pointer else {
        *env.side_drag = None;
        return;
    };
    // (section, insertion index, y of the indicator line)
    let mut target: Option<(usize, usize, f32)> = None;
    // Or inside a sub-group / folder: (section, index, its row).
    let mut into: Option<(usize, usize, Rect)> = None;
    let mut sections_seen: Vec<(usize, f32)> = Vec::new();
    for r in rows {
        if r.kind == Rk::Header {
            sections_seen.push((r.sec, r.rect.center().y));
        }
    }
    match sd {
        SideDrag::Section(_) => {
            let mut best = (rows.iter().filter(|r| r.kind == Rk::Header).count(), rows.last().map(|r| r.rect.bottom()).unwrap_or(0.0));
            for (n, r) in rows.iter().filter(|r| r.kind == Rk::Header).enumerate() {
                if p.y < r.rect.center().y {
                    best = (n, r.rect.top());
                    break;
                }
            }
            target = Some((0, best.0, best.1));
        }
        SideDrag::Item { .. } => {
            for r in rows {
                let normal = env.cfg.sections[r.sec].kind == SectionKind::Normal;
                if !normal || p.y < r.rect.top() || p.y > r.rect.bottom() {
                    continue;
                }
                // The middle of a sub-group or folder row drops inside it (as its last entry).
                let third = r.rect.height() / 3.0;
                if r.kind == Rk::Item && r.holds && p.y > r.rect.top() + third && p.y < r.rect.bottom() - third {
                    into = Some((r.sec, r.idx, r.rect));
                    target = None;
                    continue;
                }
                into = None;
                match r.kind {
                    Rk::Header => target = Some((r.sec, 0, r.rect.bottom())),
                    Rk::Item if p.y < r.rect.center().y => target = Some((r.sec, r.idx, r.rect.top())),
                    Rk::Item => target = Some((r.sec, r.idx + r.span.max(1), r.rect.bottom())),
                    Rk::Drive => {}
                }
            }
        }
        SideDrag::Drive(_) => {
            for r in rows.iter().filter(|r| r.kind == Rk::Drive) {
                if p.y >= r.rect.top() && p.y <= r.rect.bottom() {
                    target = Some(if p.y < r.rect.center().y { (r.sec, r.idx, r.rect.top()) } else { (r.sec, r.idx + 1, r.rect.bottom()) });
                }
            }
        }
    }
    // `press_origin` is gone once the button is released, so remember on the way whether the drag really moved.
    let moved_id = eframe::egui::Id::new("yile_side_moved");
    let origin = ui.input(|i| i.pointer.press_origin());
    if down && origin.is_some_and(|o| (p - o).length() > 4.0) {
        ui.data_mut(|d| d.insert_temp(moved_id, true));
    }
    let moved = ui.data(|d| d.get_temp::<bool>(moved_id)).unwrap_or(false);
    if down {
        if let (Some((_, _, rect)), true) = (into, moved) {
            ui.painter().rect_stroke(rect.shrink2(vec2(6.0, 1.0)), 6.0, Stroke::new(1.5_f32, accent), eframe::egui::StrokeKind::Middle);
        }
        if let (Some((_, _, y)), true) = (target, moved) {
            let x0 = ui.min_rect().left() + 10.0;
            ui.painter().line_segment([pos2(x0, y), pos2(x0 + ui.available_width().max(160.0) - 20.0, y)], Stroke::new(2.0_f32, accent));
        }
        ui.ctx().request_repaint();
        return;
    }
    ui.data_mut(|d| d.remove::<bool>(moved_id));
    *env.side_drag = None;
    if let (Some((sec, idx, _)), true, SideDrag::Item { sec: fs, idx: fi }) = (into, moved, sd) {
        env.cfg.move_into((fs, fi), (sec, idx));
        *env.changed = true;
        return;
    }
    if let (Some((sec, idx, _)), true) = (target, moved) {
        match sd {
            SideDrag::Section(from) => env.cfg.move_section(from, idx),
            SideDrag::Item { sec: fs, idx: fi } => env.cfg.move_item((fs, fi), (sec, idx)),
            SideDrag::Drive(from) => env.cfg.move_drive(ordered, from, idx),
        }
        *env.changed = true;
    }
}

fn nav_clicks(resp: &Response, path: &Path, cmds: &mut Vec<Cmd>) {
    if resp.clicked() {
        cmds.push(Cmd::Navigate(path.to_path_buf()));
    }
    if resp.middle_clicked() {
        cmds.push(Cmd::OpenInNewTab(path.to_path_buf()));
    }
}
