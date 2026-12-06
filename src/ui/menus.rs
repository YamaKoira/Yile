use crate::{
    cmd::Cmd,
    model::{GroupBy, SortKey, ViewMode, ViewSettings},
};
use eframe::egui::{self, Ui};
use std::path::{Path, PathBuf};

pub struct ItemMenu {
    pub targets: Vec<PathBuf>,
    pub single_dir: bool,
    pub clip_has_files: bool,
    pub split: bool,
}

fn item(ui: &mut Ui, text: &str, shortcut: &str) -> bool {
    let r = ui.add(egui::Button::new(text).shortcut_text(shortcut));
    if r.clicked() {
        ui.close_menu();
        true
    } else {
        false
    }
}

fn item_enabled(ui: &mut Ui, enabled: bool, text: &str, shortcut: &str) -> bool {
    ui.add_enabled_ui(enabled, |ui| item(ui, text, shortcut)).inner
}

pub fn item_menu(ui: &mut Ui, cmds: &mut Vec<Cmd>, m: &ItemMenu) {
    ui.set_min_width(230.0);
    let count = m.targets.len();
    let first = m.targets.first().cloned().unwrap_or_default();
    if item(ui, "Open", "Enter") {
        cmds.push(Cmd::OpenSelection { new_tab: false });
    }
    if m.single_dir {
        if item(ui, "Open in new tab", "Ctrl+Enter") {
            cmds.push(Cmd::OpenInNewTab(first.clone()));
        }
        if m.split && item(ui, "Open in other pane", "") {
            cmds.push(Cmd::OpenInOtherPane(first.clone()));
        }
    } else if count == 1 && item(ui, "Open with…", "") {
        cmds.push(Cmd::OpenWith(first.clone()));
    }
    ui.separator();
    if item(ui, "Cut", "Ctrl+X") {
        cmds.push(Cmd::Cut);
    }
    if item(ui, "Copy", "Ctrl+C") {
        cmds.push(Cmd::Copy);
    }
    if m.single_dir && item_enabled(ui, m.clip_has_files, "Paste into folder", "") {
        cmds.push(Cmd::PasteInto(first.clone()));
    }
    ui.separator();
    if item_enabled(ui, count == 1, "Rename", "F2") {
        cmds.push(Cmd::Rename);
    }
    if item(ui, "Move to Recycle Bin", "Del") {
        cmds.push(Cmd::Trash);
    }
    if item(ui, "Delete permanently", "Shift+Del") {
        cmds.push(Cmd::Delete);
    }
    ui.separator();
    if item(ui, "Copy path", "Ctrl+Shift+C") {
        cmds.push(Cmd::CopyPath(m.targets.clone()));
    }
    if m.split {
        if item(ui, "Copy to other pane", "") {
            cmds.push(Cmd::CopyToOther);
        }
        if item(ui, "Move to other pane", "") {
            cmds.push(Cmd::MoveToOther);
        }
    }
    if m.single_dir {
        if item(ui, "Add to bookmarks", "") {
            cmds.push(Cmd::AddBookmark(first.clone()));
        }
        if item(ui, "Open terminal here", "") {
            cmds.push(Cmd::TerminalHere(first.clone()));
        }
    }
    ui.separator();
    if item(ui, "Properties", "Alt+Enter") {
        cmds.push(Cmd::Properties(m.targets.clone()));
    }
    if item(ui, "More options…", "Shift+F10") {
        cmds.push(Cmd::NativeMenu(m.targets.clone()));
    }
}

pub fn sort_items(ui: &mut Ui, cmds: &mut Vec<Cmd>, v: &ViewSettings) {
    for k in SortKey::ALL {
        if ui.selectable_label(v.sort == k, k.label()).clicked() {
            cmds.push(Cmd::SetSort(k));
            ui.close_menu();
        }
    }
    ui.separator();
    if ui.selectable_label(v.ascending, "Ascending").clicked() {
        if !v.ascending {
            cmds.push(Cmd::ToggleSortDir);
        }
        ui.close_menu();
    }
    if ui.selectable_label(!v.ascending, "Descending").clicked() {
        if v.ascending {
            cmds.push(Cmd::ToggleSortDir);
        }
        ui.close_menu();
    }
}

pub fn group_items(ui: &mut Ui, cmds: &mut Vec<Cmd>, v: &ViewSettings) {
    for g in GroupBy::ALL {
        if ui.selectable_label(v.group == g, g.label()).clicked() {
            cmds.push(Cmd::SetGroup(g));
            ui.close_menu();
        }
    }
}

pub fn mode_items(ui: &mut Ui, cmds: &mut Vec<Cmd>, v: &ViewSettings) {
    for m in ViewMode::ALL {
        if ui.selectable_label(v.mode == m, m.label()).clicked() {
            cmds.push(Cmd::SetView(m));
            ui.close_menu();
        }
    }
}

/// The toolbar's "View" menu: everything about how a folder is shown, in one place.
pub fn view_menu(ui: &mut Ui, cmds: &mut Vec<Cmd>, v: &ViewSettings) {
    ui.set_min_width(190.0);
    ui.label(egui::RichText::new("View").weak().small());
    mode_items(ui, cmds, v);
    ui.separator();
    ui.label(egui::RichText::new("Sort by").weak().small());
    sort_items(ui, cmds, v);
    ui.separator();
    ui.label(egui::RichText::new("Group by").weak().small());
    group_items(ui, cmds, v);
    ui.separator();
    if ui.selectable_label(v.show_hidden, "Show hidden files").clicked() {
        cmds.push(Cmd::ToggleHidden);
        ui.close_menu();
    }
    if ui.selectable_label(v.folders_first, "Folders first").clicked() {
        cmds.push(Cmd::ToggleFoldersFirst);
        ui.close_menu();
    }
}

pub fn background_menu(ui: &mut Ui, cmds: &mut Vec<Cmd>, v: &ViewSettings, clip_has_files: bool, dir: &Path) {
    ui.set_min_width(200.0);
    ui.menu_button("New", |ui| {
        if item(ui, "Folder", "Ctrl+Shift+N") {
            cmds.push(Cmd::NewFolder);
        }
        if item(ui, "Text document", "") {
            cmds.push(Cmd::NewFile);
        }
    });
    if item_enabled(ui, clip_has_files, "Paste", "Ctrl+V") {
        cmds.push(Cmd::Paste);
    }
    ui.separator();
    ui.menu_button("View", |ui| mode_items(ui, cmds, v));
    ui.menu_button("Sort by", |ui| sort_items(ui, cmds, v));
    ui.menu_button("Group by", |ui| group_items(ui, cmds, v));
    if ui.selectable_label(v.show_hidden, "Show hidden files").clicked() {
        cmds.push(Cmd::ToggleHidden);
        ui.close_menu();
    }
    ui.separator();
    if item(ui, "Refresh", "F5") {
        cmds.push(Cmd::Refresh);
    }
    if item(ui, "Open terminal here", "") {
        cmds.push(Cmd::TerminalHere(dir.to_path_buf()));
    }
    if item(ui, "Properties", "") {
        cmds.push(Cmd::Properties(vec![]));
    }
}
