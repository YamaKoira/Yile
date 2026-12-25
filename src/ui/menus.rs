use crate::{
    archive::ArchiveAction,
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
    pub open_with: Vec<crate::platform::OpenWithApp>,
    pub archive: bool,
    /// Titles of the sidebar groups a bookmark can go into.
    pub sections: Vec<String>,
    pub in_trash: bool,
    /// Inside an archive: only what doesn't change it.
    pub in_archive: bool,
    /// A search result: offer "Open file location" (go to its folder and select it).
    pub location: Option<PathBuf>,
    /// One shortcut (.lnk) or symbolic link is selected.
    pub link: bool,
    /// Every target is a folder: offer "Folder icon…".
    pub all_dirs: bool,
    /// Every target is a sound file: offer "Play in Yuva" / "Add to queue".
    pub all_audio: bool,
    /// Every target is a text or script file: offer "Edit".
    pub all_text: bool,
}

fn item(ui: &mut Ui, text: &str, shortcut: &str) -> bool {
    let r = ui.add(egui::Button::new(text).shortcut_text(shortcut));
    if r.clicked() {
        ui.close();
        true
    } else {
        false
    }
}

/// The icon library's pictures (with small previews) and its subfolders as submenus.
fn icon_library(ui: &mut Ui, cmds: &mut Vec<Cmd>, node: &crate::iconlib::Node, targets: &[PathBuf]) {
    for d in &node.dirs {
        crate::ui::widgets::menu_button(ui, d.name.as_str(), |ui| icon_library(ui, cmds, d, targets));
    }
    for (name, path) in &node.pics {
        let clicked = match crate::iconlib::preview(ui.ctx(), path) {
            Some(t) => {
                let img = egui::Image::from_texture(egui::load::SizedTexture::new(t.id(), t.size_vec2())).fit_to_exact_size(egui::vec2(18.0, 18.0));
                ui.add(egui::Button::image_and_text(img, name.as_str())).clicked()
            }
            None => ui.button(name.as_str()).clicked(),
        };
        if clicked {
            cmds.push(Cmd::FolderIconSet(targets.to_vec(), Some(path.clone())));
            ui.close();
        }
    }
}

/// A "<label> >" submenu of the name colours (each shown in its colour) and None. Some(pick) once one is clicked.
pub fn color_menu(ui: &mut Ui, label: &str) -> Option<Option<String>> {
    let mut picked = None;
    crate::ui::widgets::menu_button(ui, label, |ui| {
        for (key, name, [r, g, b]) in crate::foldericons::COLORS {
            let text = egui::RichText::new(format!("●  {name}")).color(egui::Color32::from_rgb(*r, *g, *b));
            if ui.button(text).clicked() {
                picked = Some(Some((*key).to_owned()));
                ui.close();
            }
        }
        ui.separator();
        if item(ui, "None", "") {
            picked = Some(None);
        }
    });
    picked
}

/// Set as wallpaper… > Set as wallpaper (every monitor) / On monitor… / Fit…
pub fn wallpaper_menu(ui: &mut Ui, cmds: &mut Vec<Cmd>, picture: &std::path::Path) {
    crate::ui::widgets::menu_button(ui, "Set as wallpaper…", |ui| {
        let info = crate::wallpaper::cached_info();
        if item(ui, "Set as wallpaper", "") {
            cmds.push(Cmd::SetWallpaper(picture.to_path_buf(), None));
        }
        crate::ui::widgets::menu_button(ui, "On monitor…", |ui| {
            if info.monitors.is_empty() {
                ui.label("No monitors found");
            }
            for monitor in &info.monitors {
                if item(ui, &monitor.label, "") {
                    cmds.push(Cmd::SetWallpaper(picture.to_path_buf(), Some(monitor.id.clone())));
                }
            }
        });
        crate::ui::widgets::menu_button(ui, "Fit…", |ui| {
            for fit in crate::wallpaper::Fit::offered() {
                if ui.radio(info.fit == Some(fit), fit.label()).clicked() {
                    cmds.push(Cmd::SetWallpaperFit(fit));
                    ui.close();
                }
            }
            ui.label(egui::RichText::new(if cfg!(windows) { "Windows uses one fit for every monitor." } else { "For every monitor at once." }).weak().small());
        });
    });
}

fn item_enabled(ui: &mut Ui, enabled: bool, text: &str, shortcut: &str) -> bool {
    ui.add_enabled_ui(enabled, |ui| item(ui, text, shortcut)).inner
}

/// Something inside an archive: look at it, or get it out.
fn archived_menu(ui: &mut Ui, cmds: &mut Vec<Cmd>, m: &ItemMenu, first: &Path) {
    if item(ui, "Open", "Enter") {
        cmds.push(Cmd::OpenSelection { new_tab: false });
    }
    if m.single_dir {
        if item(ui, "Open in new tab", "Ctrl+Enter") {
            cmds.push(Cmd::OpenInNewTab(first.to_path_buf()));
        }
        if m.split && item(ui, "Open in other pane", "") {
            cmds.push(Cmd::OpenInOtherPane(first.to_path_buf()));
        }
    } else if m.targets.len() == 1 && !m.open_with.is_empty() {
        crate::ui::widgets::menu_button(ui, "Open with", |ui| {
            for app in &m.open_with {
                if ui.button(&app.name).clicked() {
                    cmds.push(Cmd::OpenWithApp(first.to_path_buf(), app.clone()));
                    ui.close();
                }
            }
        });
    }
    if let Some(p) = &m.location {
        if item(ui, "Open file location", "") {
            cmds.push(Cmd::OpenLocation(p.clone()));
        }
    }
    ui.separator();
    if item(ui, "Copy", "Ctrl+C") {
        cmds.push(Cmd::Copy);
    }
    if m.split && item(ui, "Copy to other pane", "") {
        cmds.push(Cmd::CopyToOther);
    }
    if let Some(dir) = crate::archfs::split(first).and_then(|(a, _)| a.parent().map(Path::to_path_buf)) {
        if item(ui, "Extract next to the archive", "") {
            cmds.push(Cmd::DropOn { paths: m.targets.clone(), dest: dir, copy: true });
        }
    }
    ui.separator();
    if item(ui, "Copy name", "") {
        cmds.push(Cmd::CopyName(m.targets.clone()));
    }
}

/// Unpacking and packing: Yile's own actions, then what 7-Zip's (or Ark's) own windows are for.
fn archive_items(ui: &mut Ui, cmds: &mut Vec<Cmd>, m: &ItemMenu, first: &Path) {
    let own = crate::archive::cli().is_some();
    let other = crate::archive::available();
    if !own && other.is_none() {
        return;
    }
    if own && m.archive && item(ui, "Extract here", "") {
        cmds.push(Cmd::Extract { archives: m.targets.clone(), folder: false });
    }
    // Long names (a URL saved as a file name, say) are shortened in the middle so the menu stays narrow.
    let stem = short_name(&crate::archive::default_stem(&m.targets));
    let title = match &other {
        Some(z) if !own => crate::archive::menu_title(z),
        _ => "Archive",
    };
    crate::ui::widgets::menu_button(ui, title, |ui| {
        if m.archive {
            let into = if m.targets.len() == 1 { format!("Extract to \"{}{}\"", short_name(&crate::archive::extract_folder_name(first)), std::path::MAIN_SEPARATOR) } else { "Extract each to its own folder".into() };
            if own {
                if m.targets.len() == 1 && item(ui, "Open in Yile", "") {
                    cmds.push(Cmd::OpenArchive(first.to_path_buf()));
                }
                if item(ui, &into, "") {
                    cmds.push(Cmd::Extract { archives: m.targets.clone(), folder: true });
                }
            } else {
                if item(ui, "Extract here", "") {
                    cmds.push(Cmd::SevenZip(ArchiveAction::ExtractHere, m.targets.clone()));
                }
                if item(ui, &into, "") {
                    cmds.push(Cmd::SevenZip(ArchiveAction::ExtractToFolder, m.targets.clone()));
                }
            }
            ui.separator();
        }
        for (ext, zip) in [("zip", true), ("7z", false)] {
            if item(ui, &format!("Compress to \"{stem}.{ext}\""), "") {
                cmds.push(if own { Cmd::Compress { paths: m.targets.clone(), zip } } else { Cmd::SevenZip(if zip { ArchiveAction::AddZip } else { ArchiveAction::AddSevenZ }, m.targets.clone()) });
            }
        }
        if let Some(z) = &other {
            let app = if z.ark { "Ark" } else { "7-Zip" };
            ui.separator();
            if m.archive && m.targets.len() == 1 && item(ui, &format!("Open in {app}"), "") {
                cmds.push(Cmd::SevenZip(ArchiveAction::Open, m.targets.clone()));
            }
            if m.archive && item(ui, &format!("Extract with {app}…"), "") {
                cmds.push(Cmd::SevenZip(ArchiveAction::ExtractDialog, m.targets.clone()));
            }
            if item(ui, &format!("Compress with {app}…"), "") {
                cmds.push(Cmd::SevenZip(ArchiveAction::AddDialog, m.targets.clone()));
            }
        }
    });
    ui.separator();
}

pub fn item_menu(ui: &mut Ui, cmds: &mut Vec<Cmd>, m: &ItemMenu) {
    ui.set_min_width(230.0);
    let count = m.targets.len();
    if m.in_trash {
        if item(ui, "Restore", "") {
            cmds.push(Cmd::TrashRestore);
        }
        ui.separator();
        if item(ui, "Delete permanently", "Del") {
            cmds.push(Cmd::Delete);
        }
        if item(ui, "Shred…", "Ctrl+Shift+Del") {
            cmds.push(Cmd::Shred);
        }
        ui.separator();
        if item(ui, "Copy path", "Ctrl+Shift+C") {
            cmds.push(Cmd::CopyPath(m.targets.clone()));
        }
        return;
    }
    let first = m.targets.first().cloned().unwrap_or_default();
    if m.in_archive {
        archived_menu(ui, cmds, m, &first);
        return;
    }
    if item(ui, "Open", "Enter") {
        cmds.push(Cmd::OpenSelection { new_tab: false });
    }
    if m.single_dir {
        if item(ui, "Open in new tab", "Ctrl+Enter") {
            cmds.push(Cmd::OpenInNewTab(first.clone()));
        }
        if item(ui, "Open in new window", "") {
            cmds.push(Cmd::OpenInNewWindow(first.clone()));
        }
        if m.split && item(ui, "Open in other pane", "") {
            cmds.push(Cmd::OpenInOtherPane(first.clone()));
        }
    } else if count == 1 {
        crate::ui::widgets::menu_button(ui, "Open with", |ui| {
            for app in &m.open_with {
                if ui.button(&app.name).clicked() {
                    cmds.push(Cmd::OpenWithApp(first.clone(), app.clone()));
                    ui.close();
                }
            }
            if !m.open_with.is_empty() {
                ui.separator();
            }
            if cfg!(windows) {
                if ui.button("Choose another app…").clicked() {
                    cmds.push(Cmd::OpenWith(first.clone()));
                    ui.close();
                }
            } else {
                // Linux has no system app chooser to call: every app that opens files, by name.
                let mut every_app = |ui: &mut Ui, then: &dyn Fn(crate::platform::OpenWithApp) -> Cmd| {
                    egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                        for app in crate::platform::all_apps() {
                            if ui.button(&app.name).clicked() {
                                cmds.push(then(app));
                                ui.close();
                            }
                        }
                    });
                };
                crate::ui::widgets::menu_button(ui, "All apps", |ui| every_app(ui, &|app| Cmd::OpenWithApp(first.clone(), app)));
                if let Some(ext) = first.extension().map(|e| e.to_string_lossy().to_lowercase()) {
                    crate::ui::widgets::menu_button(ui, format!("Always open .{ext} with"), |ui| every_app(ui, &|app| Cmd::SetDefaultApp(first.clone(), app)));
                }
            }
        });
        if crate::wallpaper::available() && !m.in_trash && crate::wallpaper::is_picture(&first) {
            wallpaper_menu(ui, cmds, &first);
        }
    }
    if m.all_text && item(ui, "Edit", "") {
        cmds.push(Cmd::Edit(m.targets.clone()));
    }
    if m.all_audio {
        if item(ui, "Play in Yuva", "") {
            cmds.push(Cmd::Yuva(m.targets.clone(), false));
        }
        if item(ui, "Add to queue", "") {
            cmds.push(Cmd::Yuva(m.targets.clone(), true));
        }
    }
    if let Some(p) = &m.location {
        if item(ui, "Open file location", "") {
            cmds.push(Cmd::OpenLocation(p.clone()));
        }
    } else if count == 1 && m.link {
        // A shortcut: where the thing it points to is.
        if item(ui, "Open file location", "") {
            cmds.push(Cmd::OpenLinkLocation(first.clone()));
        }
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
    if m.all_dirs {
        crate::ui::widgets::menu_button(ui, "Folder icon", |ui| {
            if item(ui, "Choose…", "") {
                cmds.push(Cmd::FolderIcon(m.targets.clone()));
            }
            let lib = crate::iconlib::tree();
            if !lib.is_empty() {
                ui.separator();
                icon_library(ui, cmds, &lib, &m.targets);
            }
            ui.separator();
            if item(ui, "Remove icon", "") {
                cmds.push(Cmd::FolderIconSet(m.targets.clone(), None));
            }
            if item(ui, "Open Icons folder", "") {
                cmds.push(Cmd::OpenIconsFolder);
            }
        });
    }
    if m.all_dirs && !m.in_trash {
        if let Some(picked) = color_menu(ui, "Folder color") {
            cmds.push(Cmd::FolderColor(m.targets.clone(), picked));
        }
    }
    ui.separator();
    if item(ui, "Rename", "F2") {
        cmds.push(Cmd::Rename);
    }
    if item(ui, "Batch rename…", "Shift+F2") {
        cmds.push(Cmd::BatchRename);
    }
    if item(ui, if OWN_TRASH.load(std::sync::atomic::Ordering::Relaxed) { "Move to trash" } else { "Move to Recycle Bin" }, "Del") {
        cmds.push(Cmd::Trash);
    }
    if item(ui, "Delete permanently", "Shift+Del") {
        cmds.push(Cmd::Delete);
    }
    if item(ui, "Shred…", "Ctrl+Shift+Del") {
        cmds.push(Cmd::Shred);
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
    crate::ui::widgets::menu_button(ui, "Add to sidebar", |ui| {
        for (si, title) in m.sections.iter().enumerate() {
            if !title.is_empty() && ui.button(title).clicked() {
                for p in &m.targets {
                    cmds.push(Cmd::SideAddFolder(si, p.clone()));
                }
                ui.close();
            }
        }
    });
    if m.single_dir {
        if item(ui, "Open terminal here", "") {
            cmds.push(Cmd::TerminalHere(first.clone()));
        }
    }
    ui.separator();
    archive_items(ui, cmds, m, &first);
    if item(ui, "Properties", "Alt+Enter") {
        cmds.push(Cmd::Properties(m.targets.clone()));
    }
    // Windows' own shell menu (there is none to show elsewhere).
    if cfg!(windows) && item(ui, "More options…", "Shift+F10") {
        cmds.push(Cmd::NativeMenu(m.targets.clone()));
    }
}

pub fn sort_items(ui: &mut Ui, cmds: &mut Vec<Cmd>, v: &ViewSettings) {
    for k in SortKey::ALL {
        if ui.selectable_label(v.sort == k, k.label()).clicked() {
            cmds.push(Cmd::SetSort(k));
            ui.close();
        }
    }
    ui.separator();
    if ui.selectable_label(v.ascending, "Ascending").clicked() {
        if !v.ascending {
            cmds.push(Cmd::ToggleSortDir);
        }
        ui.close();
    }
    if ui.selectable_label(!v.ascending, "Descending").clicked() {
        if v.ascending {
            cmds.push(Cmd::ToggleSortDir);
        }
        ui.close();
    }
}

pub fn group_items(ui: &mut Ui, cmds: &mut Vec<Cmd>, v: &ViewSettings) {
    for g in GroupBy::ALL {
        if ui.selectable_label(v.group == g, g.label()).clicked() {
            cmds.push(Cmd::SetGroup(g));
            ui.close();
        }
    }
}

pub fn mode_items(ui: &mut Ui, cmds: &mut Vec<Cmd>, v: &ViewSettings) {
    for (i, m) in ViewMode::ALL.into_iter().enumerate() {
        let button = egui::Button::selectable(v.mode == m, m.label()).shortcut_text(format!("Ctrl+{}", i + 1));
        if ui.add(button).clicked() {
            cmds.push(Cmd::SetView(m));
            ui.close();
        }
    }
}

/// The toolbar's view menu: the views, then Sort by / Group by as submenus. `split`: also offer the split view
/// toggle (when the window is too narrow for its own button).
pub fn view_menu(ui: &mut Ui, cmds: &mut Vec<Cmd>, v: &ViewSettings, split: Option<bool>) {
    ui.set_min_width(200.0);
    mode_items(ui, cmds, v);
    ui.separator();
    crate::ui::widgets::menu_button(ui, format!("Sort by: {}", v.sort.label()), |ui| sort_items(ui, cmds, v));
    crate::ui::widgets::menu_button(ui, format!("Group by: {}", v.group.label()), |ui| group_items(ui, cmds, v));
    ui.separator();
    if ui.selectable_label(v.show_hidden, "Show hidden files").clicked() {
        cmds.push(Cmd::ToggleHidden);
        ui.close();
    }
    if ui.selectable_label(v.folders_first, "Folders first").clicked() {
        cmds.push(Cmd::ToggleFoldersFirst);
        ui.close();
    }
    ui.separator();
    if ui.button("Use this view for new folders").clicked() {
        cmds.push(Cmd::SetDefaultView);
        ui.close();
    }
    if let Some(on) = split {
        ui.separator();
        if ui.add(egui::Button::selectable(on, "Split view").shortcut_text("F3")).clicked() {
            cmds.push(Cmd::ToggleSplit);
            ui.close();
        }
    }
}

/// New > Folder, Text document, the templates. Used by the folder's right-click menu and the toolbar's + button.
static NEW_DEFAULT: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// Which New item Ctrl+N makes (a template's name, blank = Text document), so the menu can show the shortcut there.
/// Delete goes to Yile's own trash, so the menu says that and not "Recycle Bin".
static OWN_TRASH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn set_own_trash(own: bool) {
    OWN_TRASH.store(own || cfg!(not(windows)), std::sync::atomic::Ordering::Relaxed);
}

pub fn set_new_default(name: &str) {
    if let Ok(mut d) = NEW_DEFAULT.lock() {
        if *d != name {
            *d = name.to_owned();
        }
    }
}

pub fn new_items(ui: &mut Ui, cmds: &mut Vec<Cmd>, templates: &[(String, PathBuf)]) {
    let want = NEW_DEFAULT.lock().map(|d| d.clone()).unwrap_or_default();
    let want = if templates.iter().any(|(n, _)| *n == want) { want } else { String::new() };
    if item(ui, "Folder", "Ctrl+Shift+N") {
        cmds.push(Cmd::NewFolder);
    }
    if item(ui, "Text document", if want.is_empty() { "Ctrl+N" } else { "" }) {
        cmds.push(Cmd::NewFile);
    }
    ui.separator();
    for (name, path) in templates {
        if item(ui, name, if *name == want { "Ctrl+N" } else { "" }) {
            cmds.push(Cmd::NewFromTemplate(path.clone()));
        }
    }
    if item(ui, "Open Templates folder", "") {
        cmds.push(Cmd::OpenTemplatesFolder);
    }
}

pub fn background_menu(ui: &mut Ui, cmds: &mut Vec<Cmd>, v: &ViewSettings, clip_has_files: bool, dir: &Path, templates: &[(String, PathBuf)], in_trash: bool) {
    ui.set_min_width(200.0);
    if let Some((archive, _)) = crate::archfs::split(dir) {
        if item(ui, "Extract all next to the archive", "") {
            cmds.push(Cmd::Extract { archives: vec![archive], folder: false });
        }
        ui.separator();
        crate::ui::widgets::menu_button(ui, "View", |ui| mode_items(ui, cmds, v));
        crate::ui::widgets::menu_button(ui, "Sort by", |ui| sort_items(ui, cmds, v));
        crate::ui::widgets::menu_button(ui, "Group by", |ui| group_items(ui, cmds, v));
        if ui.selectable_label(v.show_hidden, "Show hidden files").clicked() {
            cmds.push(Cmd::ToggleHidden);
            ui.close();
        }
        if item(ui, "Refresh", "F5") {
            cmds.push(Cmd::Refresh);
        }
        return;
    }
    if in_trash {
        if item(ui, "Empty trash", "") {
            cmds.push(Cmd::EmptyTrash);
        }
        ui.separator();
        crate::ui::widgets::menu_button(ui, "View", |ui| mode_items(ui, cmds, v));
        crate::ui::widgets::menu_button(ui, "Sort by", |ui| sort_items(ui, cmds, v));
        if item(ui, "Refresh", "F5") {
            cmds.push(Cmd::Refresh);
        }
        return;
    }
    crate::ui::widgets::menu_button(ui, "New", |ui| new_items(ui, cmds, templates));
    if item_enabled(ui, clip_has_files, "Paste", "Ctrl+V") {
        cmds.push(Cmd::Paste);
    }
    ui.separator();
    crate::ui::widgets::menu_button(ui, "View", |ui| mode_items(ui, cmds, v));
    crate::ui::widgets::menu_button(ui, "Sort by", |ui| sort_items(ui, cmds, v));
    crate::ui::widgets::menu_button(ui, "Group by", |ui| group_items(ui, cmds, v));
    if ui.selectable_label(v.show_hidden, "Show hidden files").clicked() {
        cmds.push(Cmd::ToggleHidden);
        ui.close();
    }
    ui.separator();
    if item(ui, "Refresh", "F5") {
        cmds.push(Cmd::Refresh);
    }
    if item(ui, "Open this folder in a new window", "") {
        cmds.push(Cmd::OpenInNewWindow(dir.to_path_buf()));
    }
    if item(ui, "Open terminal here", "") {
        cmds.push(Cmd::TerminalHere(dir.to_path_buf()));
    }
    if item(ui, "Properties", "") {
        cmds.push(Cmd::Properties(vec![]));
    }
}

/// At most 40 characters: the start and the end, with "…" between.
fn short_name(name: &str) -> String {
    const MAX: usize = 40;
    let chars: Vec<char> = name.chars().collect();
    if chars.len() <= MAX {
        return name.to_owned();
    }
    let head: String = chars[..MAX * 2 / 3].iter().collect();
    let tail: String = chars[chars.len() - (MAX / 3 - 1)..].iter().collect();
    format!("{head}…{tail}")
}
