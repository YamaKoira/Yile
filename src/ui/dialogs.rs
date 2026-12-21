use crate::{
    cmd::{Cmd, DragState, DropTarget},
    files::ops::OpRequest,
    settings::{Ellipsis, LabelLen, Settings, Spacing, Startup, Theme},
    ui::theme,
};
use eframe::egui::{self, Align2, Color32, Context, Frame, Order, RichText};
use std::{path::PathBuf, time::Duration};

pub struct Toast {
    pub text: String,
    pub error: bool,
    pub until: f64,
}

pub struct Confirm {
    pub title: String,
    pub text: String,
    pub names: Vec<String>,
    pub yes: String,
    pub danger: bool,
    pub req: OpRequest,
}

pub struct CrumbMenu {
    pub path: PathBuf,
    pub pos: egui::Pos2,
    pub items: Vec<String>,
    pub opened: u64,
}

pub fn toasts(ctx: &Context, list: &mut Vec<Toast>) {
    let now = ctx.input(|i| i.time);
    list.retain(|t| t.until > now);
    if list.is_empty() {
        return;
    }
    egui::Area::new(egui::Id::new("yile_toasts")).anchor(Align2::RIGHT_BOTTOM, [-16.0, -42.0]).order(Order::Foreground).show(ctx, |ui| {
        for t in list.iter() {
            let fill = if t.error { Color32::from_rgb(120, 40, 44) } else { ui.visuals().window_fill };
            Frame::popup(ui.style()).fill(fill).show(ui, |ui| {
                ui.set_max_width(420.0);
                ui.label(RichText::new(&t.text).color(if t.error { Color32::WHITE } else { ui.visuals().text_color() }));
            });
        }
    });
    ctx.request_repaint_after(Duration::from_millis(400));
}

/// A dialog in its own OS window (so it can sit anywhere, even outside the main window). It opens centred on Yile
/// and is an owned window of Yile's (on Windows): it stays above Yile, minimises with it, and can't get lost behind
/// it, without covering other programs.
pub fn detached(ctx: &Context, id: &str, title: &str, size: [f32; 2], add: impl FnMut(&mut egui::Ui)) -> bool {
    detached_min(ctx, id, title, size, [300.0, 140.0], add)
}

/// `detached` with its own smallest size (for dialogs whose contents need the room).
pub fn detached_min(ctx: &Context, id: &str, title: &str, size: [f32; 2], min: [f32; 2], add: impl FnMut(&mut egui::Ui)) -> bool {
    detached_with(ctx, id, title, size, min, true, add)
}

/// `detached` that keeps its size (no resizing, no maximise).
pub fn detached_fixed(ctx: &Context, id: &str, title: &str, size: [f32; 2], add: impl FnMut(&mut egui::Ui)) -> bool {
    detached_with(ctx, id, title, size, size, false, add)
}

fn detached_with(ctx: &Context, id: &str, title: &str, size: [f32; 2], min: [f32; 2], resizable: bool, mut add: impl FnMut(&mut egui::Ui)) -> bool {
    let mut builder = egui::ViewportBuilder::default().with_title(title).with_inner_size(size).with_min_inner_size(min);
    if !resizable {
        builder = builder.with_resizable(false).with_maximize_button(false).with_max_inner_size(size);
    }
    if let Some(parent) = ctx.input_for(egui::ViewportId::ROOT, |i| i.viewport().outer_rect) {
        let c = parent.center();
        builder = builder.with_position([c.x - size[0] / 2.0, c.y - size[1] / 2.0]);
    }
    let mut close = false;
    ctx.show_viewport_immediate(egui::ViewportId::from_hash_of(id), builder, |ui, class| {
        if class == egui::ViewportClass::EmbeddedWindow {
            let ctx = ui.ctx().clone();
            egui::Window::new(title).show(&ctx, |ui| add(ui));
        } else {
            egui::CentralPanel::default().show(ui, |ui| add(ui));
            if ui.input(|i| i.viewport().close_requested()) {
                close = true;
            }
        }
    });
    keep_on_top_of_yile(ctx, id, title);
    close
}

/// Make the dialog's window owned by Yile's, once per opening (its window is new each time it opens).
fn keep_on_top_of_yile(ctx: &Context, id: &str, title: &str) {
    let key = egui::Id::new(("yile_dialog_owned", id));
    let frame = ctx.cumulative_pass_nr();
    let (owned, last_seen) = ctx.data(|d| d.get_temp::<(bool, u64)>(key)).unwrap_or((false, 0));
    // Not shown in the previous frame: it was closed, and this is a new window.
    let mut owned = owned && last_seen + 1 >= frame;
    if !owned {
        owned = crate::platform::adopt_dialog(title);
    }
    ctx.data_mut(|d| d.insert_temp(key, (owned, frame)));
}

/// Returns `Some(true)` for confirm, `Some(false)` for cancel.
pub fn confirm(ctx: &Context, c: &Confirm) -> Option<bool> {
    let mut result = None;
    let height = 150.0 + 18.0 * c.names.len().min(6) as f32 + (c.text.len() as f32 / 55.0) * 18.0;
    let closed = detached(ctx, "yile_confirm", &c.title, [480.0, height], |ui| {
        ui.label(&c.text);
        ui.add_space(4.0);
        for n in c.names.iter().take(6) {
            ui.label(RichText::new(format!("• {n}")).weak());
        }
        if c.names.len() > 6 {
            ui.label(RichText::new(format!("…and {} more", c.names.len() - 6)).weak());
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let yes = egui::Button::new(RichText::new(&c.yes).color(if c.danger { Color32::WHITE } else { ui.visuals().text_color() }));
            let yes = if c.danger { yes.fill(Color32::from_rgb(190, 60, 60)) } else { yes };
            if ui.add(yes).clicked() {
                result = Some(true);
            }
            if ui.button("Cancel").clicked() {
                result = Some(false);
            }
        });
        let (enter, esc) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
        if esc {
            result = Some(false);
        } else if enter && !c.danger {
            result = Some(true);
        }
    });
    if closed {
        result = Some(false);
    }
    result
}
pub fn crumb_menu(ctx: &Context, menu: &mut Option<CrumbMenu>, cmds: &mut Vec<Cmd>) {
    let Some(m) = menu.as_ref() else { return };
    let mut nav = None;
    let mut close_after = false;
    // egui remembers an area's (and a scroll area's) size by its id. With one id for every chevron, each menu
    // inherited the size of an earlier one: too wide with the scrollbar in the middle, or too small. So the id
    // is unique per opening and the width is measured from the names themselves.
    let key = (m.path.clone(), m.opened);
    let font = egui::FontId::proportional(14.0);
    let longest = ctx.fonts_mut(|f| m.items.iter().map(|n| f.layout_no_wrap(n.clone(), font.clone(), Color32::WHITE).size().x).fold(0.0_f32, f32::max));
    let screen = ctx.content_rect();
    // Room for the selectable's padding and the scrollbar; never wider than the window allows.
    let width = (longest + 40.0).clamp(190.0, (screen.right() - m.pos.x - 16.0).clamp(190.0, 520.0));
    let room_below = (screen.bottom() - m.pos.y - 24.0).max(120.0);
    let height = 380.0_f32.min(room_below);
    let area = egui::Area::new(egui::Id::new(("yile_crumb_menu", &key))).fixed_pos(m.pos).order(Order::Foreground).show(ctx, |ui| {
        Frame::popup(ui.style()).show(ui, |ui| {
            ui.set_width(width);
            egui::ScrollArea::vertical().id_salt(("yile_crumb_scroll", &key)).auto_shrink([false, true]).max_height(height).show(ui, |ui| {
              ui.with_layout(egui::Layout::top_down_justified(egui::Align::LEFT), |ui| {
                if m.items.is_empty() {
                    ui.label(RichText::new("No subfolders").weak());
                }
                for name in &m.items {
                    let r = ui.add(egui::Button::selectable(false, egui::RichText::new(name).font(font.clone())).truncate());
                    let target = m.path.join(name);
                    if r.clicked() {
                        nav = Some(target.clone());
                    } else if r.middle_clicked() {
                        cmds.push(Cmd::OpenInNewTab(target.clone()));
                        close_after = true;
                    }
                    r.context_menu(|ui| {
                        if ui.button("Open").clicked() {
                            nav = Some(target.clone());
                            ui.close();
                        }
                        if ui.button("Open in new tab").clicked() {
                            cmds.push(Cmd::OpenInNewTab(target.clone()));
                            close_after = true;
                            ui.close();
                        }
                        if ui.button("Open in new window").clicked() {
                            cmds.push(Cmd::OpenInNewWindow(target.clone()));
                            close_after = true;
                            ui.close();
                        }
                    });
                }
              });
            });
        });
    });
    let clicked_outside = ctx.cumulative_pass_nr() > m.opened
        && ctx.input(|i| i.pointer.any_click() && i.pointer.latest_pos().is_some_and(|p| !area.response.rect.contains(p)));
    let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    if let Some(p) = nav {
        cmds.push(Cmd::Navigate(p));
        *menu = None;
    } else if clicked_outside || esc || close_after {
        *menu = None;
    }
}

#[derive(Default)]
pub struct SettingsOut {
    pub changed: bool,
    pub restore_sidebar: bool,
    pub forget_views: bool,
    pub clean_icons: bool,
    pub default_icons: bool,
    /// Open a folder color rules file: Some(None) for all drives, Some(Some(drive)) for one.
    pub color_rules: Option<Option<std::path::PathBuf>>,
}

/// `drives`: (label, root) of the mounted drives, for the per-drive folder color rules.
pub fn settings_window(ctx: &Context, open: &mut bool, s: &mut Settings, current_dir: &std::path::Path, sections: &[String], templates: &[(String, std::path::PathBuf)], drives: &[(String, std::path::PathBuf)]) -> SettingsOut {
    let before = s.clone();
    let mut out = SettingsOut::default();
    let closed = detached(ctx, "yile_settings", "Yile Settings", [560.0, 720.0], |ui| {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.heading("Startup");
            ui.radio_value(&mut s.startup, Startup::Restore, "Reopen the tabs and window from last time");
            ui.radio_value(&mut s.startup, Startup::Home, "Start in my Home folder");
            ui.radio_value(&mut s.startup, Startup::Folder, "Start in this folder:");
            ui.horizontal(|ui| {
                ui.add_enabled(s.startup == Startup::Folder, egui::TextEdit::singleline(&mut s.start_path).desired_width(300.0).hint_text("C:\\Users\\you\\Downloads"));
                if ui.button("Use current").clicked() {
                    s.start_path = current_dir.to_string_lossy().into_owned();
                    s.startup = Startup::Folder;
                }
            });
            ui.add_space(4.0);
            ui.label("The window:");
            ui.radio_value(&mut s.window_start, crate::settings::WindowStart::Remember, "Remember its size and position on screen");
            ui.radio_value(&mut s.window_start, crate::settings::WindowStart::Centered, "Start centered (keeps the last size)");
            ui.checkbox(&mut s.tile_spawn, "Tile new windows")
                .on_hover_text("When this window is snapped to one half of the screen, \"Open in new window\" puts the new one on the other half. From a maximised window it opens maximised. Otherwise the setting above applies.");
            ui.add_space(8.0);
            ui.heading("Home folder");
            ui.horizontal(|ui| {
                let profile = crate::places::profile_dir().to_string_lossy().into_owned();
                ui.add(egui::TextEdit::singleline(&mut s.home_path).desired_width(300.0).hint_text(profile));
                if ui.button("Use current").clicked() {
                    s.home_path = current_dir.to_string_lossy().into_owned();
                }
            });
            let home_ok = s.home_path.trim().is_empty() || PathBuf::from(s.home_path.trim()).is_dir();
            if home_ok {
                ui.label(RichText::new("Where the Home button and the sidebar's Home go. Blank = your Windows user folder.").weak().small());
            } else {
                ui.colored_label(Color32::LIGHT_RED, "That folder doesn't exist; Home stays your Windows user folder.");
            }
            ui.add_space(8.0);
            ui.heading("Appearance");
            ui.horizontal(|ui| {
                ui.label("Theme");
                ui.selectable_value(&mut s.theme, Theme::Dark, "Dark");
                ui.selectable_value(&mut s.theme, Theme::Light, "Light");
            });
            ui.horizontal(|ui| {
                ui.label("Spacing between files");
                ui.selectable_value(&mut s.spacing, Spacing::Minimal, "Minimal").on_hover_text("Icons view: names sit on a dark strip over the thumbnail");
                ui.selectable_value(&mut s.spacing, Spacing::Small, "Small");
                ui.selectable_value(&mut s.spacing, Spacing::Medium, "Medium");
                ui.selectable_value(&mut s.spacing, Spacing::Large, "Large");
            });
            ui.horizontal(|ui| {
                ui.label("Icon size (Icons view)");
                ui.add(egui::Slider::new(&mut s.icon_size, 32.0..=256.0).suffix(" px"));
            });
            ui.horizontal(|ui| {
                ui.label("Row size (Details and List)");
                ui.add(egui::Slider::new(&mut s.row_size, 14.0..=32.0).suffix(" px"));
            });
            ui.label(RichText::new("Ctrl + scroll changes these too. Sizes are the same in every folder.").weak().small());
            ui.horizontal(|ui| {
                ui.label("Label length (List view)");
                ui.selectable_value(&mut s.label_len, LabelLen::Small, "Small");
                ui.selectable_value(&mut s.label_len, LabelLen::Medium, "Medium");
                ui.selectable_value(&mut s.label_len, LabelLen::Long, "Long");
            });
            ui.horizontal(|ui| {
                ui.label("Long names are cut");
                ui.selectable_value(&mut s.ellipsis, Ellipsis::Middle, "in the middle");
                ui.selectable_value(&mut s.ellipsis, Ellipsis::End, "at the end");
            });
            ui.checkbox(&mut s.hide_single_tab_bar, "Hide the tab bar when there is only one tab");
            ui.add_space(8.0);
            ui.heading("Folder views");
            ui.checkbox(&mut s.remember_views, "Remember the view of each folder (mode, sorting, grouping)");
            ui.checkbox(&mut s.auto_media_icons, "Use Icons view in folders that are mostly pictures or videos");
            ui.label("Folders without a remembered view use:");
            ui.horizontal(|ui| {
                for m in crate::model::ViewMode::ALL {
                    ui.selectable_value(&mut s.default_view.mode, m, m.label());
                }
            });
            crate::ui::util::level_row(ui, |ui| {
                egui::ComboBox::from_id_salt("def_sort").selected_text(format!("Sort: {}", s.default_view.sort.label())).show_ui(ui, |ui| {
                    for k in crate::model::SortKey::ALL {
                        ui.selectable_value(&mut s.default_view.sort, k, k.label());
                    }
                });
                ui.checkbox(&mut s.default_view.ascending, "Ascending");
                egui::ComboBox::from_id_salt("def_group").selected_text(format!("Group: {}", s.default_view.group.label())).show_ui(ui, |ui| {
                    for g in crate::model::GroupBy::ALL {
                        ui.selectable_value(&mut s.default_view.group, g, g.label());
                    }
                });
            });
            ui.checkbox(&mut s.default_view.folders_first, "Folders first");
            ui.checkbox(&mut s.default_view.show_hidden, "Show hidden files in new tabs");
            if ui.button("Forget all remembered folder views").clicked() {
                out.forget_views = true;
            }
            ui.add_space(8.0);
            ui.heading("Folders");
            ui.checkbox(&mut s.loose_files, "Mark folders that have loose files (files directly inside, not only subfolders)");
            ui.checkbox(&mut s.special_folder_icons, "Symbols on the usual folders (Home, Desktop, Documents, Downloads, Pictures, Music, Videos)");
            ui.checkbox(&mut s.tint_folder_icons, "Folder icons take the folder's color").on_hover_text("Only the built-in icon; a name with several colors uses the first");
            ui.horizontal(|ui| {
                ui.label("Folder icons and colors are kept:").on_hover_text("For new ones; ones already set stay where they are");
                ui.radio_value(&mut s.folder_icon_storage, crate::foldericons::Storage::Folder, "inside the folder");
                ui.radio_value(&mut s.folder_icon_storage, crate::foldericons::Storage::Drive, "in the drive's index");
            });
            if ui.button("Default folder icons…").on_hover_text("Pictures for every folder that has none of its own (Normal and Has loose files)").clicked() {
                out.default_icons = true;
            }
            ui.menu_button("Folder color rules…", |ui| {
                ui.label(RichText::new("Color folders by name (\"red Downloads\"). Opens the list in your text editor.").weak().small());
                if ui.button("All drives").clicked() {
                    out.color_rules = Some(None);
                    ui.close();
                }
                ui.separator();
                for (label, root) in drives {
                    if ui.button(label).on_hover_text("Only this drive's folders; wins over the list for all drives").clicked() {
                        out.color_rules = Some(Some(root.clone()));
                        ui.close();
                    }
                }
            });
            if ui.button("Clean up the icon index").on_hover_text("Forget folder icons of folders that no longer exist (moved or deleted outside Yile)").clicked() {
                out.clean_icons = true;
            }
            ui.checkbox(&mut s.search_subfolders, "Include subfolders when the filter box opens");
            ui.label("Search results (the filter with \"Include subfolders\") show in:");
            ui.indent("yile_search_view", |ui| {
                ui.checkbox(&mut s.search_view_default, "Default: the folder's own view, as when just filtering");
                ui.add_enabled_ui(!s.search_view_default, |ui| {
                    ui.horizontal(|ui| {
                        use crate::model::view::ViewMode;
                        ui.radio_value(&mut s.search_view, ViewMode::Details, "Details");
                        ui.radio_value(&mut s.search_view, ViewMode::List, "List");
                        ui.radio_value(&mut s.search_view, ViewMode::Icons, "Icons");
                    });
                });
            });
            ui.add_space(8.0);
            ui.heading("Thumbnails");
            ui.checkbox(&mut s.thumbnails, "Show thumbnails in Icons view (jpg, png, webp, gif, bmp, exe icons, videos)");
            ui.checkbox(&mut s.thumb_cache_on_drive, "Keep the cache in a .ycore folder on each drive (not the system drive)");
            ui.checkbox(&mut s.list_thumbnails, "Also show small thumbnails in Details and List view");
            ui.label(RichText::new("Video thumbnails need ffmpeg next to yile.exe or on your PATH.").weak().small());
            ui.add_space(8.0);
            ui.heading("Files");
            ui.checkbox(&mut s.use_yile_trash, "Delete into Yile's own trash (in .ycore on each drive) instead of the Recycle Bin");
            ui.checkbox(&mut s.confirm_trash, "Ask before moving to the Recycle Bin");
            ui.checkbox(&mut s.native_drag_out, "Drag files out of the window into other apps");
            ui.checkbox(&mut s.drop_on_programs, "Dropping files onto a program or script (.exe, .bat, .cmd, .ps1, .sh, .lua, .py) starts it with those files");
            ui.checkbox(&mut s.ask_on_drop, "After dropping, ask Move / Copy in a menu (otherwise Shift = move, Ctrl = copy)");
            ui.horizontal(|ui| {
                ui.label("A plain drop:");
                ui.radio_value(&mut s.drop_default, crate::settings::DropDefault::Windows, "Windows' way")
                    .on_hover_text("Move on the same drive, copy to another drive");
                ui.radio_value(&mut s.drop_default, crate::settings::DropDefault::Move, "Always move")
                    .on_hover_text("Also to another drive, and for files dropped in from other apps (Yuva too). Ctrl still copies");
            });
            ui.label("Right-click while dragging toggles copy / move:");
            ui.horizontal(|ui| {
                ui.radio_value(&mut s.drag_toggle, crate::settings::DragToggle::Off, "Off");
                ui.radio_value(&mut s.drag_toggle, crate::settings::DragToggle::ThreadState, "Thread state");
                ui.radio_value(&mut s.drag_toggle, crate::settings::DragToggle::KeyInjection, "Key injection");
            });
            ui.label(RichText::new("Works inside Yile and when dragging out to other apps. If it does nothing in another app, try Key injection.").weak().small());
            ui.horizontal(|ui| {
                ui.label("Ctrl+N makes:");
                let shown = if s.new_file_template.is_empty() { "Text Document.txt".to_owned() } else { s.new_file_template.clone() };
                egui::ComboBox::from_id_salt("new_file_template").selected_text(shown).show_ui(ui, |ui| {
                    ui.selectable_value(&mut s.new_file_template, String::new(), "Text Document.txt");
                    for (name, _) in templates {
                        ui.selectable_value(&mut s.new_file_template, name.clone(), name);
                    }
                });
            });
            if !s.new_file_template.is_empty() && !templates.iter().any(|(n, _)| *n == s.new_file_template) {
                ui.label(RichText::new("That template isn't in the Templates folder any more, so Ctrl+N makes a Text Document.txt.").weak().small());
            } else {
                ui.label(RichText::new("Choices come from the Templates folders (New > Open Templates folder).").weak().small());
            }
            ui.add_space(8.0);
            ui.heading("7-Zip");
            ui.horizontal(|ui| {
                ui.label("Folder (blank = auto)");
                ui.add(egui::TextEdit::singleline(&mut s.sevenzip_path).desired_width(250.0).hint_text("C:\\Program Files\\7-Zip"));
            });
            match crate::archive::available() {
                Some(z) => ui.label(RichText::new(format!("Found: {}", z.gui.display())).weak().small()),
                None => ui.label(RichText::new("7-Zip not found; its menu entries are hidden.").weak().small()),
            };
            ui.add_space(8.0);
            ui.heading("Yuva");
            ui.horizontal(|ui| {
                ui.label("yuva.exe (blank = auto)");
                ui.add(egui::TextEdit::singleline(&mut s.yuva_path).desired_width(250.0).hint_text("C:\\Program Files\\Yuva\\yuva.exe"));
            });
            match crate::yuva::find(&s.yuva_path) {
                Some(exe) => ui.label(RichText::new(format!("Found: {}. Sound files get \"Play in Yuva\" and \"Add to queue\" in their right-click menu.", exe.display())).weak().small()),
                None => ui.label(RichText::new("Yuva not found; \"Play in Yuva\" will say so.").weak().small()),
            };
            ui.add_space(8.0);
            ui.heading("Text editor");
            ui.horizontal(|ui| {
                ui.label("Program (blank = Notepad)");
                ui.add(egui::TextEdit::singleline(&mut s.text_editor).desired_width(250.0).hint_text("notepad.exe"));
            });
            ui.label(RichText::new(format!("Used by \"Edit\" and middle-click on text and script files (.bat, .txt, .ini…). Now: {}", crate::edit::editor(&s.text_editor).display())).weak().small());
            ui.checkbox(&mut s.text_in_editor, "Double-click opens text files in this editor")
                .on_hover_text("For .txt, .md, .ini, .json, .log and the like. Scripts (.bat, .ps1, .py…) still run when double-clicked.");
            ui.add_space(8.0);
            ui.heading("Sidebar");
            if ui.button("Restore the default sidebar").clicked() {
                out.restore_sidebar = true;
            }
            if cfg!(windows) {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.checkbox(&mut s.jump_list, "Right-clicking Yile on the taskbar lists the bookmarks in");
                    ui.add_enabled_ui(s.jump_list, |ui| {
                        egui::ComboBox::from_id_salt("jump_list_section").selected_text(s.jump_list_section.clone()).show_ui(ui, |ui| {
                            for t in sections {
                                ui.selectable_value(&mut s.jump_list_section, t.clone(), t);
                            }
                        });
                    });
                });
                ui.label(RichText::new("They open in a new Yile window.").weak().small());
            }
            ui.add_space(6.0);
            ui.checkbox(&mut s.allow_url_drops, "Dropping a web link from a browser downloads the file (Ctrl = keep a .url shortcut). Uses Windows' curl.exe");
            ui.add_space(4.0);
            ui.label(RichText::new("Yile never touches network drives. The only network use is downloading a link you drag in, and you can turn that off above.").weak().small());
            ui.add_space(8.0);
            ui.heading("Experimental");
            ui.label(RichText::new("Things being tried out before they become a permanent part of Yile.").weak().small());
            ui.checkbox(&mut s.copy_engine, "Use Yile's own copy engine for copying and moving");
            ui.label(
                RichText::new(if cfg!(windows) {
                    "Instead of Windows' copy window: same-drive moves are instant renames, files are copied as name.ycopy-part and only get their real name when complete, and errors don't stop the rest. Off = Windows does it, as before."
                } else {
                    "Same-drive moves are instant renames, files are copied as name.ycopy-part and only get their real name when complete, and errors don't stop the rest."
                })
                .weak()
                .small(),
            );
            ui.add_enabled_ui(s.copy_engine, |ui| {
                ui.checkbox(&mut s.jobs_auto_show, "Automatically show the jobs window when names already exist");
                ui.checkbox(&mut s.replace_to_trash, "Replace sends the old file to Yile's trash (otherwise it's deleted)");
                ui.checkbox(&mut s.jobs_always_show, "Always show the jobs button (otherwise only while something runs, or just ran)");
                ui.checkbox(&mut s.jobs_in_status_bar, "Minimal: file operations in the bottom bar instead of a toolbar button");
                ui.label(RichText::new("Progress shows as text with a thin line under it, left of the free space; click it for the jobs window. Finished copies and moves are noted there too, instead of as notifications (errors still pop up).").weak().small());
            });
            ui.add_space(8.0);
            ui.heading("About");
            ui.label(format!("Yile {}", env!("CARGO_PKG_VERSION")));
            ui.label(RichText::new("A fast, local-only file manager. `yile --version` prints the version too.").weak().small());
        });
    });
    if closed {
        *open = false;
    }
    out.changed = *s != before;
    out
}

pub enum PromptKind {
    NewGroup,
    NewSubGroup(usize, usize, u8),
    RenameSection(usize),
    RenameItem(usize, usize),
}

pub struct Prompt {
    pub title: String,
    pub text: String,
    pub kind: PromptKind,
    pub fresh: bool,
}

/// A one-line text prompt. `Some(true)` = OK, `Some(false)` = cancelled.
pub fn prompt(ctx: &Context, p: &mut Prompt) -> Option<bool> {
    let mut result = None;
    let title = p.title.clone();
    let closed = detached(ctx, "yile_prompt", &title, [380.0, 130.0], |ui| {
        let r = ui.add(egui::TextEdit::singleline(&mut p.text).desired_width(340.0));
        if p.fresh {
            r.request_focus();
            p.fresh = false;
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button("OK").clicked() {
                result = Some(true);
            }
            if ui.button("Cancel").clicked() {
                result = Some(false);
            }
        });
        let (enter, esc) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
        if esc {
            result = Some(false);
        } else if enter {
            result = Some(true);
        }
    });
    if closed {
        result = Some(false);
    }
    result
}
pub struct DropMenu {
    pub paths: Vec<PathBuf>,
    pub dest: PathBuf,
    pub pos: egui::Pos2,
    pub opened: u64,
}

/// Dolphin-style "Move here / Copy here" menu under the cursor after a drop. `Some(None)` = dismissed.
pub fn drop_menu(ctx: &Context, m: &DropMenu) -> Option<Option<bool>> {
    let mut choice: Option<Option<bool>> = None;
    let area = egui::Area::new(egui::Id::new("yile_drop_menu")).fixed_pos(m.pos).order(Order::Foreground).show(ctx, |ui| {
        Frame::popup(ui.style()).show(ui, |ui| {
            ui.set_min_width(170.0);
            let name = m.dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| m.dest.display().to_string());
            ui.label(RichText::new(format!("{} item(s) → {name}", m.paths.len())).weak().small());
            if ui.button("Move here").clicked() {
                choice = Some(Some(false));
            }
            if ui.button("Copy here").clicked() {
                choice = Some(Some(true));
            }
            ui.separator();
            if ui.button("Cancel").clicked() {
                choice = Some(None);
            }
        });
    });
    let outside = ctx.cumulative_pass_nr() > m.opened && ctx.input(|i| i.pointer.any_click() && i.pointer.latest_pos().is_some_and(|p| !area.response.rect.contains(p)));
    if outside || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        choice = Some(None);
    }
    choice
}

/// The little label that follows the pointer while dragging files.
/// What is being dragged, as the drag label says it ("photo.png", "3 items").
pub fn drag_items_label(d: &DragState) -> String {
    if d.url {
        "Web link".to_owned()
    } else if d.paths.is_empty() {
        "Files".to_owned()
    } else if d.paths.len() == 1 {
        d.paths[0].file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    } else {
        format!("{} items", d.paths.len())
    }
}

pub fn drag_ghost(ctx: &Context, d: &DragState, copy: bool) {
    let Some(p) = d.ext_pos.or_else(|| ctx.input(|i| i.pointer.latest_pos())) else { return };
    let items = drag_items_label(d);
    let action = match &d.hover {
        Some(DropTarget::Folder(f)) => {
            let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| f.display().to_string());
            if d.url {
                format!("{} {}", if copy { "Save link in" } else { "Download to" }, name)
            } else {
                format!("{} to {}", if copy { "Copy" } else { "Move" }, name)
            }
        }
        Some(DropTarget::Section(_)) => "Add to sidebar".to_owned(),
        Some(DropTarget::Trash) => "Move to trash".to_owned(),
        Some(DropTarget::Launch(t)) => format!("Open with {}", t.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
        None => String::new(),
    };
    egui::Area::new(egui::Id::new("yile_drag_ghost")).fixed_pos(p + egui::vec2(16.0, 16.0)).order(Order::Tooltip).interactable(false).show(ctx, |ui| {
        Frame::popup(ui.style()).fill(theme::accent(ui.visuals().dark_mode).gamma_multiply(0.9)).show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(items).color(Color32::WHITE).strong()).wrap_mode(egui::TextWrapMode::Extend));
            if !action.is_empty() {
                ui.add(egui::Label::new(RichText::new(action).color(Color32::WHITE).small()).wrap_mode(egui::TextWrapMode::Extend));
            }
        });
    });
}

/// Yile's own Properties window (a separate OS window). Returns what the user asked for.
#[derive(Default)]
pub struct PropsOut {
    pub close: bool,
    pub apply: bool,
    pub native: bool,
    /// "Change…" next to Opens with.
    pub change_app: bool,
}

pub fn properties_window(ctx: &Context, w: &mut crate::props::PropsWin, drives: &[crate::platform::DriveInfo]) -> PropsOut {
    use crate::ui::util::{format_size, format_time};
    let mut out = PropsOut::default();
    let title = format!("{} Properties", w.name);
    let counts = w.counts.lock().unwrap().clone();
    let drive = w.drive.as_ref().and_then(|d| drives.iter().find(|x| &x.path == d)).cloned();
    // A fixed size: the contents scroll if they ever need more room.
    let closed = detached_fixed(ctx, "yile_props", &title, [440.0, 600.0], |ui| {
      egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(egui::vec2(40.0, 40.0), egui::Sense::hover());
            let first = w.paths.first().cloned().unwrap_or_default();
            // One item that isn't a folder: its own picture, as Explorer shows it (program and shortcut icons,
            // thumbnails). Otherwise, or where there's none, Yile's drawn icon.
            if w.picture.is_none() {
                let img = (w.paths.len() == 1 && first.is_file()).then(|| crate::thumbs::shell_picture(&first, 96)).flatten();
                w.picture = Some(img.map(|img| {
                    let size = [img.width() as usize, img.height() as usize];
                    ui.ctx().load_texture("yile_props_picture", egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()), egui::TextureOptions::LINEAR)
                }));
            }
            if let Some(Some(tex)) = &w.picture {
                let fit = tex.size_vec2() * (r.width() / tex.size_vec2().max_elem()).min(1.0);
                ui.painter().image(tex.id(), egui::Rect::from_center_size(r.center(), fit), egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
            } else {
                let kind = crate::ui::fileicon::kind_of(&first.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default(), first.is_dir());
                crate::ui::fileicon::paint(ui.painter(), r, kind, "", false);
            }
            ui.add(egui::Label::new(RichText::new(&w.name).heading()).truncate());
        });
        ui.separator();
        egui::Grid::new("props_grid").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
            let row = |ui: &mut egui::Ui, k: &str, v: String| {
                ui.label(RichText::new(k).weak());
                ui.add(egui::Label::new(v).wrap());
                ui.end_row();
            };
            row(ui, "Type", w.kind.clone());
            if let Some(app) = w.opens_with.clone() {
                ui.label(RichText::new("Opens with").weak());
                ui.horizontal(|ui| {
                    ui.add(egui::Label::new(app).truncate());
                    if ui.small_button("Change…").on_hover_text("Pick the app that opens this type of file").clicked() {
                        out.change_app = true;
                    }
                });
                ui.end_row();
            }
            row(ui, "Location", w.location.clone());
            if let Some((width, height)) = w.dimensions {
                row(ui, "Dimensions", format!("{width} × {height}"));
            }
            let size = if counts.done { format!("{}  ({} bytes)", format_size(counts.bytes), counts.bytes) } else { format!("{}  (counting…)", format_size(counts.bytes)) };
            row(ui, "Size", size);
            if w.paths.iter().any(|p| p.is_dir()) || w.paths.len() > 1 {
                row(ui, "Contains", format!("{} files, {} folders{}", counts.files, counts.dirs, if counts.done { "" } else { "…" }));
            }
            if w.paths.len() == 1 {
                row(ui, "Created", format_time(w.created));
                row(ui, "Modified", format_time(w.modified));
                row(ui, "Accessed", format_time(w.accessed));
            }
        });
        if let Some(d) = &drive {
            ui.separator();
            let used = d.total.saturating_sub(d.free);
            ui.label(format!("Used: {}", format_size(used)));
            ui.label(format!("Free: {}", format_size(d.free)));
            ui.label(format!("Capacity: {}", format_size(d.total)));
            if d.total > 0 {
                ui.add(egui::ProgressBar::new(used as f32 / d.total as f32).desired_width(300.0));
            }
        }
        ui.separator();
        ui.label(RichText::new("Attributes").weak());
        ui.horizontal(|ui| {
            ui.checkbox(&mut w.readonly, "Read-only");
            ui.checkbox(&mut w.hidden, "Hidden");
        });
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui.button("OK").clicked() {
                out.apply = true;
                out.close = true;
            }
            if ui.button("Cancel").clicked() {
                out.close = true;
            }
            if ui.add_enabled(w.changed(), egui::Button::new("Apply")).clicked() {
                out.apply = true;
            }
            if ui.button("Windows properties…").on_hover_text("The native dialog: Security, Details, Previous versions").clicked() {
                out.native = true;
            }
        });
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            out.close = true;
        }
      });
    });
    if closed {
        out.close = true;
    }
    out
}
