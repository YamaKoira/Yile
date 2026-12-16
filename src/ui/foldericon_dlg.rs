//! Right-click folder(s) > Folder icon…: two slots (Normal, Has loose files) with a preview, Choose picture / Clear,
//! and where to keep them.

use crate::{
    foldericons::{self, Change, Look, Slot, Storage},
    ui::{dialogs::detached, fileicon},
};
use eframe::egui::{self, vec2, Color32, Context, RichText, Sense, TextureHandle, TextureOptions};
use std::{
    path::PathBuf,
    sync::{
        mpsc::{channel, Receiver},
        Arc,
    },
    time::Duration,
};

struct SlotUi {
    change: Change,
    /// The picture this slot will have, for the preview (current one at first).
    bytes: Option<Arc<Vec<u8>>>,
    tex: Option<TextureHandle>,
    tex_dirty: bool,
}

impl SlotUi {
    fn new(bytes: Option<Vec<u8>>) -> Self {
        SlotUi { change: Change::Keep, bytes: bytes.map(Arc::new), tex: None, tex_dirty: true }
    }
}

pub struct FolderIconDlg {
    /// Empty when editing the default icons (Settings) instead of folders.
    pub dirs: Vec<PathBuf>,
    pub storage: Storage,
    slots: [SlotUi; 2],
    picking: Option<(usize, Receiver<Result<Option<Vec<u8>>, String>>)>,
    error: Option<String>,
    /// Where drive-managed icons of the first folder go, for the label.
    drive_place: String,
    /// The default pictures, shown where a folder has none of its own (not used in defaults mode).
    defaults: [Option<TextureHandle>; 2],
    default_bytes: [Option<Vec<u8>>; 2],
    defaults_loaded: bool,
}

pub enum Outcome {
    Apply,
    Cancel,
}

impl FolderIconDlg {
    pub fn new(dirs: Vec<PathBuf>, default_storage: Storage) -> Self {
        let first = dirs.first().cloned().unwrap_or_default();
        let (bytes, storage) = match foldericons::current(&first) {
            Some((files, st)) => (files.map(|f| f.and_then(|p| std::fs::read(p).ok())), st),
            None => ([None, None], default_storage),
        };
        let [n, l] = bytes;
        let drive_place = foldericons::drive_place(&first);
        let default_bytes = foldericons::default_files().map(|f| f.and_then(|p| std::fs::read(p).ok()));
        FolderIconDlg { dirs, storage, slots: [SlotUi::new(n), SlotUi::new(l)], picking: None, error: None, drive_place, defaults: [None, None], default_bytes, defaults_loaded: false }
    }

    /// For Settings > Default folder icons: the pictures every folder without its own uses.
    pub fn for_defaults() -> Self {
        let [n, l] = foldericons::default_files().map(|f| f.and_then(|p| std::fs::read(p).ok()));
        FolderIconDlg {
            dirs: Vec::new(),
            storage: Storage::Folder,
            slots: [SlotUi::new(n), SlotUi::new(l)],
            picking: None,
            error: None,
            drive_place: String::new(),
            defaults: [None, None],
            default_bytes: [None, None],
            defaults_loaded: true,
        }
    }

    pub fn is_defaults(&self) -> bool {
        self.dirs.is_empty()
    }

    pub fn change(&self, slot: Slot) -> &Change {
        &self.slots[slot as usize].change
    }

    fn start_pick(&mut self, i: usize) {
        let (tx, rx) = channel();
        let start = self.dirs.first().cloned();
        let title = if i == 0 { "Choose a folder icon" } else { "Choose the \"has loose files\" icon" };
        let _ = std::thread::Builder::new().name("yile-pick".into()).spawn(move || {
            let r = crate::platform::pick_picture(title, start.as_deref()).and_then(|p| match p {
                Some(p) => foldericons::prepare_picture(&p).map(Some),
                None => Ok(None),
            });
            let _ = tx.send(r);
        });
        self.picking = Some((i, rx));
        self.error = None;
    }

    fn poll_pick(&mut self) {
        let Some((i, rx)) = &self.picking else { return };
        let i = *i;
        match rx.try_recv() {
            Ok(Ok(Some(bytes))) => {
                let b = Arc::new(bytes);
                self.slots[i].change = Change::Set(b.clone());
                self.slots[i].bytes = Some(b);
                self.slots[i].tex_dirty = true;
                self.picking = None;
            }
            Ok(Ok(None)) => self.picking = None,
            Ok(Err(e)) => {
                self.error = Some(e);
                self.picking = None;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(std::sync::mpsc::TryRecvError::Disconnected) => self.picking = None,
        }
    }

    fn ensure_textures(&mut self, ctx: &Context) {
        if !self.defaults_loaded {
            self.defaults_loaded = true;
            for i in 0..2 {
                self.defaults[i] = self.default_bytes[i].as_ref().and_then(|b| texture(ctx, b, &format!("foldericon-dlg-default-{i}")));
            }
        }
        for (i, s) in self.slots.iter_mut().enumerate() {
            if !s.tex_dirty {
                continue;
            }
            s.tex_dirty = false;
            s.tex = s.bytes.as_ref().and_then(|b| texture(ctx, b, &format!("foldericon-dlg-{i}")));
        }
    }

    /// What a slot's preview shows: (picture, paper badge, note). No picture = the built-in folder.
    fn shown(&self, i: usize) -> (Option<TextureHandle>, bool, &'static str) {
        let own = [self.slots[0].tex.clone(), self.slots[1].tex.clone()];
        let def = &self.defaults;
        let defaults_mode = self.is_defaults();
        if let Some(t) = &own[i] {
            return (Some(t.clone()), false, if defaults_mode { "Default picture" } else { "Custom picture" });
        }
        if i == 0 {
            return match &def[0] {
                Some(t) => (Some(t.clone()), false, "Default icon (Settings)"),
                None => (None, false, "Built-in folder"),
            };
        }
        if let Some(t) = &own[0] {
            return (Some(t.clone()), true, "Normal + paper badge");
        }
        match (&def[1], &def[0]) {
            (Some(t), _) => (Some(t.clone()), false, "Default icon (Settings)"),
            (None, Some(t)) => (Some(t.clone()), true, "Default + paper badge"),
            _ => (None, false, "Built-in (folder with paper)"),
        }
    }
}

fn texture(ctx: &Context, bytes: &[u8], name: &str) -> Option<TextureHandle> {
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let ci = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
    Some(ctx.load_texture(name, ci, TextureOptions::LINEAR))
}

fn preview(ui: &mut egui::Ui, tex: Option<&TextureHandle>, badge: bool, loose: bool) {
    let (r, _) = ui.allocate_exact_size(vec2(112.0, 112.0), Sense::hover());
    ui.painter().rect_filled(r, 8.0, ui.visuals().extreme_bg_color);
    let inner = r.shrink(12.0);
    match tex {
        Some(t) => fileicon::paint_custom_folder(ui.painter(), inner, &Look { tex: t.id(), size: t.size_vec2(), badge }, false),
        None => fileicon::paint_ex(ui.painter(), inner, fileicon::Kind::Folder, "", false, loose),
    }
}

/// Shows the window. `Some` when it is done.
pub fn show(ctx: &Context, d: &mut FolderIconDlg) -> Option<Outcome> {
    d.poll_pick();
    d.ensure_textures(ctx);
    if d.picking.is_some() {
        ctx.request_repaint_after(Duration::from_millis(100));
    }
    let mut out = None;
    let title = match d.dirs.as_slice() {
        [] => "Default folder icons".to_owned(),
        [one] => format!("Folder icon: {}", one.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| one.display().to_string())),
        many => format!("Folder icon: {} folders", many.len()),
    };
    let closed = detached(ctx, "yile_foldericon", &title, [470.0, 430.0], |ui| {
        let busy = d.picking.is_some();
        ui.columns(2, |cols| {
            for (i, ui) in cols.iter_mut().enumerate() {
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new(if i == 0 { "Normal" } else { "Has loose files" }).strong());
                    ui.add_space(4.0);
                    let own = d.slots[i].tex.clone();
                    let (tex, badge, note) = d.shown(i);
                    preview(ui, tex.as_ref(), badge, i == 1);
                    ui.add_space(4.0);
                    ui.label(RichText::new(note).small().weak());
                    ui.add_space(4.0);
                    let choosing = busy && d.picking.as_ref().is_some_and(|(k, _)| *k == i);
                    if ui.add_enabled(!busy, egui::Button::new(if choosing { "Choosing…" } else { "Choose picture…" })).clicked() {
                        d.start_pick(i);
                    }
                    if ui.add_enabled(!busy && own.is_some(), egui::Button::new("Clear")).clicked() {
                        d.slots[i].change = Change::Clear;
                        d.slots[i].bytes = None;
                        d.slots[i].tex_dirty = true;
                    }
                });
            }
        });
        ui.add_space(6.0);
        ui.label(RichText::new("\"Has loose files\" is used when the folder has files directly inside (if that marker is on in Settings). Leave it empty to use Normal with a small paper badge.").small().weak());
        ui.separator();
        if d.is_defaults() {
            ui.label(RichText::new("Every folder without a picture of its own uses these. A folder's own pictures always win.").small().weak());
        } else {
            ui.label(RichText::new("Keep the pictures").strong());
            ui.radio_value(&mut d.storage, Storage::Folder, "Inside the folder (hidden .ycore folder; travels with it)");
            ui.radio_value(&mut d.storage, Storage::Drive, format!("In the icon index: {}", d.drive_place));
        }
        if d.dirs.len() > 1 {
            ui.label(RichText::new("Slots you don't change keep each folder's own picture.").small().weak());
        }
        if let Some(e) = &d.error {
            ui.add_space(4.0);
            ui.colored_label(Color32::from_rgb(230, 110, 110), e);
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.add_enabled(!busy, egui::Button::new("Apply")).clicked() {
                out = Some(Outcome::Apply);
            }
            if ui.button("Cancel").clicked() {
                out = Some(Outcome::Cancel);
            }
        });
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) && !busy {
            out = Some(Outcome::Cancel);
        }
    });
    if closed {
        out = Some(Outcome::Cancel);
    }
    out
}
