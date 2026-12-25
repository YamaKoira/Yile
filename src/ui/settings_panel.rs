//! Settings: a panel that slides in from the right, over the file list (like Yuva's). Topics on the left, one compact
//! line per thing on the right; explanations are in the tooltips. Every change applies at once, so what it does can
//! be seen beside the panel. A click beside it, its X, the gear or Esc slides it out again.

use crate::{
    settings::{CountFolders, DragToggle, DropDefault, Ellipsis, LabelLen, Settings, Spacing, Startup, Theme, WindowStart},
    ui::{
        glyphs::{self, Glyph},
        theme,
        widgets::icon_button_id,
    },
};
use eframe::egui::{self, pos2, vec2, Align, Align2, Color32, ComboBox, Context, FontId, Key, Layout, Rect, RichText, Sense, Stroke, TextEdit, Ui};
use std::path::{Path, PathBuf};

const WIDTH: f32 = 610.0;
/// How much of the window always stays free beside the panel (to click it away).
const BESIDE: f32 = 40.0;
const SLIDE_TIME: f32 = 0.2;
const HEADER: f32 = 42.0;
/// The topics on the left.
const TOPICS_W: f32 = 118.0;
/// The names in front of the controls.
const LABEL_W: f32 = 118.0;
const ROW_H: f32 = 24.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Topic {
    #[default]
    General,
    Looks,
    Folders,
    FolderIcons,
    Files,
    Operations,
    Programs,
}

impl Topic {
    pub const ALL: [Topic; 7] = [Topic::General, Topic::Looks, Topic::Folders, Topic::FolderIcons, Topic::Files, Topic::Operations, Topic::Programs];

    fn label(self) -> &'static str {
        match self {
            Topic::General => "General",
            Topic::Looks => "Looks",
            Topic::Folders => "Folders",
            Topic::FolderIcons => "Folder icons",
            Topic::Files => "Files",
            Topic::Operations => "File operations",
            Topic::Programs => "Programs",
        }
    }
}

#[derive(Default)]
pub struct SettingsPanel {
    topic: Topic,
    /// The search box: with something in it, matching lines of every topic show.
    find: String,
    focus_find: bool,
    /// A text field had the keyboard last frame (egui takes it away at Esc before anyone can ask).
    typing: bool,
    /// Still (partly) on screen.
    pub visible: bool,
    /// It has been opened before (in this window).
    slid_before: bool,
}

impl SettingsPanel {
    pub fn focus_search(&mut self) {
        self.focus_find = true;
    }
}

/// What the settings need to know besides themselves.
pub struct Around<'a> {
    pub current_dir: &'a Path,
    /// The sidebar's groups (for the taskbar list).
    pub sections: &'a [String],
    pub templates: &'a [(String, PathBuf)],
    /// (label, root) of the mounted drives, for the per-drive folder color rules.
    pub drives: &'a [(String, PathBuf)],
}

#[derive(Default)]
pub struct SettingsOut {
    pub changed: bool,
    pub restore_sidebar: bool,
    pub forget_views: bool,
    pub clean_icons: bool,
    pub default_icons: bool,
    /// Open a folder color rules file: Some(None) for all drives, Some(Some(drive)) for one.
    pub color_rules: Option<Option<PathBuf>>,
}

/// Draws the panel over the right part of `area` (the window between the toolbar and the bottom bar) while it's open
/// or on its way in or out.
pub fn show(ctx: &Context, open: &mut bool, area: Rect, state: &mut SettingsPanel, s: &mut Settings, around: &Around) -> SettingsOut {
    let mut out = SettingsOut::default();
    let slide_id = egui::Id::new("yile_settings_slide");
    if !state.slid_before {
        // egui takes an animation it hasn't seen yet as finished: the first time, the panel would just be there.
        state.slid_before = true;
        ctx.animate_bool_with_time(slide_id, false, SLIDE_TIME);
    }
    let slide = ctx.animate_bool_with_time_and_easing(slide_id, *open, SLIDE_TIME, egui::emath::easing::cubic_out);
    state.visible = slide > 0.0;
    if !state.visible {
        state.find.clear();
        return out;
    }
    let width = WIDTH.min(area.width() - BESIDE).max(240.0);
    let left = (area.right() - width * slide).round();
    if *open && pressed_beside(ctx, area, left) {
        *open = false;
        ctx.request_repaint();
    }
    let live = *open;
    let panel = Rect::from_min_size(pos2(left, area.top()), vec2(width, area.height()));
    let before = s.clone();
    egui::Area::new(egui::Id::new("yile_settings_panel")).order(egui::Order::Foreground).fade_in(false).fixed_pos(panel.min).constrain(false).show(ctx, |ui| {
        ui.set_clip_rect(area);
        paint_panel(ui, panel, slide);
        // The whole panel belongs to it, empty parts included.
        ui.allocate_rect(panel, Sense::click());
        if !live {
            ui.disable();
            ui.set_opacity(1.0);
        }
        let (head, body) = panel.split_top_bottom_at_y(panel.top() + HEADER);
        header(ui, head, open, state);
        let (topics, page) = body.split_left_right_at_x(body.left() + 10.0 + TOPICS_W + 8.0);
        topic_list(ui, topics.with_min_x(topics.left() + 10.0).with_max_x(topics.right() - 8.0), state);
        let line = Stroke::new(1.0_f32, theme::border(ui.visuals()));
        ui.painter().vline(page.left(), page.shrink2(vec2(0.0, 4.0)).y_range(), line);
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(page.shrink2(vec2(0.0, 2.0)).with_min_x(page.left() + 14.0)).id_salt("yile_settings_page"));
        ui.set_clip_rect(area.intersect(page));
        // Each topic keeps its own scroll position.
        let salt = (state.find.trim().is_empty(), state.topic as u8);
        egui::ScrollArea::vertical().id_salt(salt).auto_shrink([false, false]).show(&mut ui, |ui| {
            ui.set_max_width(ui.available_width() - 14.0);
            page_rows(ui, state, s, around, &mut out);
            ui.add_space(8.0);
        });
    });
    state.typing = ctx.egui_wants_keyboard_input();
    out.changed = *s != before;
    out
}

/// A press beside the open panel. What's under it (files, the sidebar) is covered meanwhile, so that click does nothing
/// else; one on the toolbar or a tab does its thing and closes the panel too. The gear toggles it by itself.
fn pressed_beside(ctx: &Context, area: Rect, left: f32) -> bool {
    let beside = Rect::from_min_max(area.min, pos2(left, area.max.y));
    // An open list or menu goes first.
    let popup = egui::Popup::is_any_open(ctx);
    let mut pressed = false;
    if beside.is_positive() {
        pressed = egui::Area::new(egui::Id::new("yile_settings_beside"))
            .order(egui::Order::Middle)
            .fixed_pos(beside.min)
            .constrain(false)
            .show(ctx, |ui| {
                let r = ui.allocate_rect(beside, Sense::click_and_drag());
                // (A quick click can be down and up within one frame.)
                r.clicked() || r.contains_pointer() && ctx.input(|i| i.pointer.any_pressed())
            })
            .inner;
    }
    let bars = ctx.input(|i| i.pointer.any_pressed().then(|| i.pointer.interact_pos()).flatten()).is_some_and(|p| {
        let gear = ctx.read_response(egui::Id::new("yile_tb_gear")).is_some_and(|r| r.rect.contains(p));
        !area.contains(p) && !gear && ctx.layer_id_at(p).is_none_or(|l| l.order == egui::Order::Background)
    });
    (pressed || bars) && !popup
}

/// The fill, a hairline on its left edge and a soft shadow beside it.
fn paint_panel(ui: &Ui, panel: Rect, slide: f32) {
    const SHADOW: f32 = 16.0;
    let (p, v) = (ui.painter(), ui.visuals());
    let dark = Color32::from_black_alpha((if v.dark_mode { 100.0 } else { 45.0 } * slide) as u8);
    let mut fade = egui::Mesh::default();
    let (from, to) = (panel.left() - SHADOW, panel.left());
    fade.colored_vertex(pos2(from, panel.top()), Color32::TRANSPARENT);
    fade.colored_vertex(pos2(to, panel.top()), dark);
    fade.colored_vertex(pos2(to, panel.bottom()), dark);
    fade.colored_vertex(pos2(from, panel.bottom()), Color32::TRANSPARENT);
    fade.add_triangle(0, 1, 2);
    fade.add_triangle(0, 2, 3);
    p.add(fade);
    p.rect_filled(panel, 0.0, v.panel_fill);
    p.vline(panel.left() + 0.5, panel.y_range(), Stroke::new(1.0_f32, theme::border(v)));
}

fn header(ui: &mut Ui, rect: Rect, open: &mut bool, state: &mut SettingsPanel) {
    let v = ui.visuals().clone();
    ui.painter().text(pos2(rect.left() + 20.0, rect.center().y), Align2::LEFT_CENTER, "Settings", FontId::proportional(16.0), v.strong_text_color());
    let x = Rect::from_center_size(pos2(rect.right() - 24.0, rect.center().y), vec2(30.0, 28.0));
    let field = Rect::from_min_max(pos2(rect.left() + 10.0 + TOPICS_W + 22.0, rect.center().y - 13.0), pos2(x.left() - 8.0, rect.center().y + 13.0));
    let id = egui::Id::new("yile_settings_find");
    if field.width() > 60.0 {
        ui.painter().rect_filled(field, 5.0, v.extreme_bg_color);
        let focused = ui.memory(|m| m.has_focus(id));
        ui.painter().rect_stroke(field, 5.0, Stroke::new(1.0_f32, if focused { theme::accent(v.dark_mode) } else { theme::border(&v) }), egui::StrokeKind::Inside);
        glyphs::paint(ui.painter(), Rect::from_center_size(pos2(field.left() + 14.0, field.center().y), vec2(16.0, 16.0)), Glyph::Search, v.weak_text_color());
        let inner = field.with_min_x(field.left() + 26.0).with_max_x(field.right() - 4.0);
        let r = ui.put(inner, TextEdit::singleline(&mut state.find).id(id).frame(egui::Frame::NONE).vertical_align(Align::Center).hint_text("Find a setting").desired_width(inner.width()));
        if std::mem::take(&mut state.focus_find) {
            r.request_focus();
        }
    }
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(x));
    if icon_button_id(&mut ui, egui::Id::new("yile_settings_close"), Glyph::Close, "Close (Esc)", true, false).clicked() {
        *open = false;
    }
}

fn topic_list(ui: &mut Ui, rect: Rect, state: &mut SettingsPanel) {
    let v = ui.visuals().clone();
    let searching = !state.find.trim().is_empty();
    let mut y = rect.top() + 2.0;
    for t in Topic::ALL {
        let r = Rect::from_min_size(pos2(rect.left(), y), vec2(rect.width(), 27.0));
        y += 28.0;
        let resp = ui.interact(r, egui::Id::new(("yile_settings_topic", t as u8)), Sense::click());
        let on = t == state.topic && !searching;
        if on {
            ui.painter().rect_filled(r, 5.0, theme::select_fill(&v));
        } else if resp.hovered() {
            ui.painter().rect_filled(r, 5.0, theme::hover_fill(&v));
        }
        let col = if on { v.strong_text_color() } else { v.text_color() };
        ui.painter().text(pos2(r.left() + 10.0, r.center().y), Align2::LEFT_CENTER, t.label(), FontId::proportional(14.0), col);
        if resp.clicked() {
            state.topic = t;
            state.find.clear();
        }
    }
    let r = Rect::from_min_size(pos2(rect.left(), rect.bottom() - 28.0), vec2(rect.width(), 22.0));
    if r.top() > y {
        let resp = ui.interact(r, egui::Id::new("yile_settings_version"), Sense::hover());
        ui.painter().text(pos2(r.left() + 10.0, r.center().y), Align2::LEFT_CENTER, format!("Yile {}", env!("CARGO_PKG_VERSION")), FontId::proportional(12.0), v.weak_text_color());
        resp.on_hover_text("A fast, local-only file manager. It never touches network drives; the only thing it uses the network for is downloading a web link you drop on it (Files > Web links).");
    }
}

/// The lines of the chosen topic, or, while searching, of every topic, as far as they match.
struct Rows<'a> {
    ui: &'a mut Ui,
    /// Lowercase words that all have to be in a line.
    find: Vec<String>,
    topic: Topic,
    /// A topic's name still to be written above its first matching line.
    heading: bool,
    shown: usize,
}

impl Rows<'_> {
    /// One line: `label` in front (its tooltip explains), then what `add` puts there. `words`: what else finds it.
    fn row(&mut self, label: &str, tip: &str, words: &str, add: impl FnOnce(&mut Ui)) {
        if !self.find.is_empty() {
            let hay = format!("{} {label} {tip} {words}", self.topic.label()).to_lowercase();
            if !self.find.iter().all(|w| hay.contains(w.as_str())) {
                return;
            }
            if std::mem::take(&mut self.heading) {
                self.ui.add_space(if self.shown > 0 { 8.0 } else { 0.0 });
                self.ui.label(RichText::new(self.topic.label()).strong());
            }
        }
        self.shown += 1;
        let id = self.ui.id().with((self.topic as u8, label));
        self.ui.push_id(id, |ui| {
            ui.horizontal(|ui| {
                ui.set_min_height(ROW_H);
                let w = LABEL_W.min(ui.available_width() * 0.4);
                let (rect, resp) = ui.allocate_exact_size(vec2(w, ROW_H), Sense::hover());
                let v = ui.visuals();
                let col = v.weak_text_color().lerp_to_gamma(v.text_color(), 0.55);
                crate::ui::util::text_elided(ui.painter(), rect.left_center(), rect.width(), label, FontId::proportional(13.5), col);
                if !tip.is_empty() {
                    resp.on_hover_text(tip);
                }
                ui.allocate_ui_with_layout(vec2(ui.available_width(), ROW_H), Layout::left_to_right(Align::Center).with_main_wrap(true), |ui| {
                    ui.set_min_height(ROW_H);
                    add(ui);
                });
            });
        });
    }
}

/// Returns how many lines there were.
fn page_rows(ui: &mut Ui, state: &SettingsPanel, s: &mut Settings, around: &Around, out: &mut SettingsOut) -> usize {
    // Compact: low buttons, and everything on a line as tall as they are.
    let sp = ui.spacing_mut();
    sp.button_padding = vec2(8.0, 3.0);
    sp.interact_size.y = ROW_H;
    sp.item_spacing = vec2(12.0, 4.0);
    sp.slider_width = 110.0;
    let find: Vec<String> = state.find.to_lowercase().split_whitespace().map(str::to_owned).collect();
    let mut rows = Rows { ui, find, topic: state.topic, heading: false, shown: 0 };
    if rows.find.is_empty() {
        topic_rows(&mut rows, s, around, out);
        return rows.shown;
    }
    for t in Topic::ALL {
        rows.topic = t;
        rows.heading = true;
        topic_rows(&mut rows, s, around, out);
    }
    if rows.shown == 0 {
        rows.ui.label(RichText::new(format!("No setting has \"{}\" in it.", state.find.trim())).weak());
    }
    rows.shown
}

fn topic_rows(r: &mut Rows, s: &mut Settings, around: &Around, out: &mut SettingsOut) {
    match r.topic {
        Topic::General => general(r, s, around, out),
        Topic::Looks => looks(r, s),
        Topic::Folders => folders(r, s, out),
        Topic::FolderIcons => folder_icons(r, s, around, out),
        Topic::Files => files(r, s, around),
        Topic::Operations => operations(r, s),
        Topic::Programs => programs(r, s),
    }
}

/// A path field; `button` puts the folder on screen in it.
fn path_field(ui: &mut Ui, text: &mut String, hint: &str, here: Option<&Path>) -> bool {
    let w = ui.available_width() - if here.is_some() { 118.0 } else { 0.0 };
    ui.add(TextEdit::singleline(text).desired_width(w.clamp(80.0, 300.0)).margin(vec2(6.0, 4.0)).hint_text(hint));
    if let Some(dir) = here {
        let dir = dir.to_string_lossy();
        if ui.button("Use current").on_hover_text(dir.as_ref()).clicked() {
            *text = dir.into_owned();
            return true;
        }
    }
    false
}

/// "found" / "not found" beside a program's path.
fn found(ui: &mut Ui, exe: Option<&Path>, missing: &str) {
    match exe {
        Some(p) => ui.label(RichText::new("found").weak().small()).on_hover_text(p.display().to_string()),
        None => ui.label(RichText::new("not found").small().color(crate::ui::jobs_view::attention_color())).on_hover_text(missing),
    };
}

fn general(r: &mut Rows, s: &mut Settings, around: &Around, out: &mut SettingsOut) {
    r.row("Start with", "What Yile opens with", "last tabs home folder one folder startup reopen restore", |ui| {
        ui.selectable_value(&mut s.startup, Startup::Restore, "Last tabs").on_hover_text("The tabs and window from last time");
        ui.selectable_value(&mut s.startup, Startup::Home, "Home folder");
        ui.selectable_value(&mut s.startup, Startup::Folder, "One folder");
    });
    if s.startup == Startup::Folder {
        r.row("Start folder", "", "startup path", |ui| {
            path_field(ui, &mut s.start_path, "C:\\Users\\you\\Downloads", Some(around.current_dir));
        });
    }
    r.row("Home folder", "Where the Home button and the sidebar's Home go. Empty = your user folder.", "path", |ui| {
        let profile = crate::places::profile_dir().to_string_lossy().into_owned();
        path_field(ui, &mut s.home_path, &profile, Some(around.current_dir));
        if !s.home_path.trim().is_empty() && !Path::new(s.home_path.trim()).is_dir() {
            ui.colored_label(Color32::LIGHT_RED, RichText::new("doesn't exist").small()).on_hover_text("Home stays your user folder");
        }
    });
    r.row("Window", "Where Yile's window opens", "where it was centered tile new ones position size remember snap", |ui| {
        ui.selectable_value(&mut s.window_start, WindowStart::Remember, "Where it was");
        ui.selectable_value(&mut s.window_start, WindowStart::Centered, "Centered").on_hover_text("Keeps the last size");
        ui.checkbox(&mut s.tile_spawn, "Tile new ones")
            .on_hover_text("When this window is snapped to one half of the screen, \"Open in new window\" puts the new one on the other half. From a maximised window it opens maximised.");
    });
    r.row("Tab bar", "", "hide it with only one tab single", |ui| {
        ui.checkbox(&mut s.hide_single_tab_bar, "Hide it with only one tab");
    });
    if cfg!(windows) {
        r.row("Taskbar list", "Right-clicking Yile on the taskbar lists these bookmarks. They open in a new window.", "bookmarks from jump list", |ui| {
            ui.checkbox(&mut s.jump_list, "Bookmarks from");
            ui.add_enabled_ui(s.jump_list, |ui| {
                ComboBox::from_id_salt("jump_list_section").selected_text(s.jump_list_section.clone()).show_ui(ui, |ui| {
                    for t in around.sections {
                        ui.selectable_value(&mut s.jump_list_section, t.clone(), t);
                    }
                });
            });
        });
    }
    r.row("Sidebar", "", "restore the default reset bookmarks groups", |ui| {
        ui.menu_button("Restore the default…", |ui| {
            ui.label("Your own groups and bookmarks go away.");
            if ui.button("Restore").clicked() {
                out.restore_sidebar = true;
                ui.close();
            }
        });
    });
}

fn looks(r: &mut Rows, s: &mut Settings) {
    r.row("Theme", "", "dark light", |ui| {
        ui.selectable_value(&mut s.theme, Theme::Dark, "Dark");
        ui.selectable_value(&mut s.theme, Theme::Light, "Light");
    });
    r.row("Accent colour", "Selection, links and highlights. One that hardly shows on the background is made a little lighter (or darker). Folder name colours are separate.", "color blue purple pink red orange yellow green teal gray hex", |ui| {
        let usual = ("Blue", theme::usual_accent(ui.visuals().dark_mode));
        crate::ui::tint::choose(ui, "accent", &mut s.accent, usual, crate::ui::tint::ACCENTS);
    });
    r.row("Archives", "The frame around what's in an archive, its tab, and the mark in the path bar", "color colour border amber yellow orange purple zip 7z read-only hex", |ui| {
        let [r, g, b] = crate::ui::tint::AMBER;
        crate::ui::tint::choose(ui, "archive", &mut s.archive_color, ("Amber", Color32::from_rgb(r, g, b)), crate::ui::tint::ARCHIVES);
    });
    r.row("Spacing", "The room between files", "minimal small medium large", |ui| {
        ui.selectable_value(&mut s.spacing, Spacing::Minimal, "Minimal").on_hover_text("Icons view: tiles as tight as they get. Names sit on a strip over pictures (it unfolds when you point at one), and right under other files' icons");
        ui.selectable_value(&mut s.spacing, Spacing::Small, "Small");
        ui.selectable_value(&mut s.spacing, Spacing::Medium, "Medium");
        ui.selectable_value(&mut s.spacing, Spacing::Large, "Large");
    });
    r.row("Icon size", "In Icons view, the same in every folder. Ctrl + scroll changes it too.", "zoom", |ui| {
        ui.add(egui::Slider::new(&mut s.icon_size, 32.0..=256.0).fixed_decimals(0).suffix(" px"));
    });
    r.row("Row size", "In Details and List, the same in every folder. Ctrl + scroll changes it too.", "zoom", |ui| {
        ui.add(egui::Slider::new(&mut s.row_size, 14.0..=32.0).fixed_decimals(0).suffix(" px"));
    });
    r.row("Name length", "How long names may get in List view before they're cut", "short medium long label small", |ui| {
        ui.selectable_value(&mut s.label_len, LabelLen::Small, "Short");
        ui.selectable_value(&mut s.label_len, LabelLen::Medium, "Medium");
        ui.selectable_value(&mut s.label_len, LabelLen::Long, "Long");
    });
    r.row("Cut names", "Where a name too long for its place is cut", "at the end in the middle ellipsis long", |ui| {
        ui.selectable_value(&mut s.ellipsis, Ellipsis::End, "At the end");
        ui.selectable_value(&mut s.ellipsis, Ellipsis::Middle, "In the middle");
    });
    r.row("Thumbnails", "Pictures, exe icons and videos (those need ffmpeg next to yile.exe or on your PATH)", "in icons in details and list small ffmpeg", |ui| {
        ui.checkbox(&mut s.thumbnails, "In Icons");
        ui.add_enabled_ui(s.thumbnails, |ui| ui.checkbox(&mut s.list_thumbnails, "In Details and List").on_hover_text("Small ones"));
    });
    r.row("Kept thumbnails", "Off: in Yile's own folder on the system drive", "on each drive cache ycore", |ui| {
        ui.checkbox(&mut s.thumb_cache_on_drive, "On each drive").on_hover_text("In a .ycore folder (never on the system drive)");
    });
}

fn folders(r: &mut Rows, s: &mut Settings, out: &mut SettingsOut) {
    r.row("Remember", "", "each folder's view forget all mode sorting grouping", |ui| {
        ui.checkbox(&mut s.remember_views, "Each folder's view").on_hover_text("Its mode, sorting and grouping");
        if ui.button("Forget all").on_hover_text("Forgets every remembered folder view").clicked() {
            out.forget_views = true;
        }
    });
    r.row("Media folders", "Folders that are mostly pictures or videos", "open in icons view", |ui| {
        ui.checkbox(&mut s.auto_media_icons, "Open in Icons view");
    });
    r.row("Other folders", "What folders without a remembered view use", "default view details list icons sort group ascending", |ui| {
        for m in crate::model::ViewMode::ALL {
            ui.selectable_value(&mut s.default_view.mode, m, m.label());
        }
    });
    r.row("Sorted by", "In folders without a remembered view", "default sort ascending folders first name modified date type size", |ui| {
        ComboBox::from_id_salt("def_sort").width(84.0).selected_text(s.default_view.sort.label()).show_ui(ui, |ui| {
            for k in crate::model::SortKey::ALL {
                ui.selectable_value(&mut s.default_view.sort, k, k.label());
            }
        });
        ui.checkbox(&mut s.default_view.ascending, "Ascending");
        ui.checkbox(&mut s.default_view.folders_first, "Folders first");
    });
    r.row("Grouped by", "In folders without a remembered view", "default group media type name size modified date", |ui| {
        ComboBox::from_id_salt("def_group").width(84.0).selected_text(s.default_view.group.label()).show_ui(ui, |ui| {
            for g in crate::model::GroupBy::ALL {
                ui.selectable_value(&mut s.default_view.group, g, g.label());
            }
        });
    });
    r.row("Hidden files", "", "show them in new tabs", |ui| {
        ui.checkbox(&mut s.default_view.show_hidden, "Show them in new tabs");
    });
    r.row("Selected folders", "Counts what is inside them, for the size in the bottom bar", "folder size count bottom bar status ssd hard drive", |ui| {
        ui.selectable_value(&mut s.count_folders, CountFolders::Off, "Not counted");
        ui.selectable_value(&mut s.count_folders, CountFolders::Ssd, "On SSDs").on_hover_text("Only on drives known to be SSDs. Some (USB sticks, RAID, btrfs) don't say what they are, and aren't counted.");
        ui.selectable_value(&mut s.count_folders, CountFolders::Always, "Always").on_hover_text("Hard drives too: a big folder keeps one busy for a while");
    });
    r.row("Filter box", "", "starts with subfolders included search", |ui| {
        ui.checkbox(&mut s.search_subfolders, "Starts with subfolders included");
    });
    r.row("Search results", "The filter with subfolders included shows what it finds like this", "folder's view details list icons", |ui| {
        use crate::model::ViewMode;
        if ui.selectable_label(s.search_view_default, "Folder's view").clicked() {
            s.search_view_default = true;
        }
        for m in [ViewMode::Details, ViewMode::List, ViewMode::Icons] {
            if ui.selectable_label(!s.search_view_default && s.search_view == m, m.label()).clicked() {
                s.search_view_default = false;
                s.search_view = m;
            }
        }
    });
}

fn folder_icons(r: &mut Rows, s: &mut Settings, around: &Around, out: &mut SettingsOut) {
    use crate::foldericons::Storage;
    r.row("Marks", "", "loose files symbols special usual home desktop documents downloads pictures music videos", |ui| {
        ui.checkbox(&mut s.loose_files, "Loose files").on_hover_text("Folders with files directly inside, not only subfolders, get a sheet of paper");
        ui.checkbox(&mut s.special_folder_icons, "Symbols").on_hover_text("On the usual folders: Home, Desktop, Documents, Downloads, Pictures, Music, Videos");
    });
    r.row("Colors", "", "on the icon too color rules tint", |ui| {
        ui.checkbox(&mut s.tint_folder_icons, "On the icon too").on_hover_text("The built-in folder icon takes the color of the folder's name (the first one, if it has several)");
        ui.menu_button("Color rules…", |ui| {
            ui.label(RichText::new("Color folders by name (\"red Downloads\").\nOpens the list in your text editor.").weak().small());
            if ui.button("All drives").clicked() {
                out.color_rules = Some(None);
                ui.close();
            }
            ui.separator();
            for (label, root) in around.drives {
                if ui.button(label).on_hover_text("Only this drive's folders; wins over the list for all drives").clicked() {
                    out.color_rules = Some(Some(root.clone()));
                    ui.close();
                }
            }
        });
    });
    r.row("Keep them in", "Where new icons and colors go. Ones already set stay where they are.", "the folder the drive's index storage", |ui| {
        ui.selectable_value(&mut s.folder_icon_storage, Storage::Folder, "The folder");
        ui.selectable_value(&mut s.folder_icon_storage, Storage::Drive, "The drive's index");
    });
    r.row("Default icon", "For every folder that has none of its own", "choose folder icons picture your own", |ui| {
        if ui.button("Choose…").clicked() {
            out.default_icons = true;
        }
    });
    r.row("Icon index", "", "clean up", |ui| {
        if ui.button("Clean up").on_hover_text("Forget the icons of folders that no longer exist (moved or deleted outside Yile)").clicked() {
            out.clean_icons = true;
        }
    });
}

fn files(r: &mut Rows, s: &mut Settings, around: &Around) {
    r.row("Delete puts it in", "", "yile's trash recycle bin system trash ask first confirm ycore", |ui| {
        if cfg!(windows) {
            ui.selectable_value(&mut s.use_yile_trash, true, "Yile's trash").on_hover_text("In .ycore on each drive");
            ui.selectable_value(&mut s.use_yile_trash, false, "Recycle Bin");
        } else {
            ui.label("Yile's trash").on_hover_text("In .ycore on each drive, or in ~/.local/share/yile. Not the desktop's own trash.");
        }
        ui.checkbox(&mut s.confirm_trash, "Ask first");
    });
    r.row("Dropping files", "What dropping files on a folder does. Shift always moves, Ctrl always copies.", "windows' way always moves ask me drag", |ui| {
        ui.selectable_value(&mut s.drop_default, DropDefault::Windows, "Windows' way").on_hover_text("Moves on the same drive, copies to another drive");
        ui.selectable_value(&mut s.drop_default, DropDefault::Move, "Always moves").on_hover_text("Also to another drive, and for files dropped in from other programs");
        ui.checkbox(&mut s.ask_on_drop, "Ask me").on_hover_text("A little Move / Copy menu after every drop");
    });
    if !cfg!(windows) {
        let tip = "Switches between move and copy while dragging inside Yile. Right-click before leaving the window and it goes along: it's copied where you drop it, though Dolphin still asks with its own menu. (Once outside, Wayland only lets Ctrl and Shift through.)";
        r.row("Right-click in a drag", tip, "off toggle move copy wayland", |ui| {
            let mut on = s.drag_toggle != DragToggle::Off;
            if ui.checkbox(&mut on, "Switches move and copy").changed() {
                s.drag_toggle = if on { DragToggle::ThreadState } else { DragToggle::Off };
            }
        });
    } else {
    r.row("Right-click in a drag", "Switches between move and copy while dragging. If it does nothing in another program, try Key injection.", "off thread state toggle", |ui| {
        ui.selectable_value(&mut s.drag_toggle, DragToggle::Off, "Off");
        ui.selectable_value(&mut s.drag_toggle, DragToggle::ThreadState, "Thread state");
        ui.selectable_value(&mut s.drag_toggle, DragToggle::KeyInjection, "Key injection");
    });
    }
    r.row("Dragging", "", "out to other programs onto programs scripts start launch exe bat", |ui| {
        ui.checkbox(&mut s.native_drag_out, "Out to other programs");
        ui.checkbox(&mut s.drop_on_programs, "Onto programs").on_hover_text("Dropping files onto a program or script (.exe, .bat, .cmd, .ps1, .sh, .lua, .py) starts it with those files");
    });
    r.row("Web links", "", "download when dropped url browser curl network", |ui| {
        ui.checkbox(&mut s.allow_url_drops, "Download when dropped").on_hover_text("A link dragged in from a browser. Ctrl keeps it as a shortcut instead. Uses curl; it's the only thing Yile uses the network for.");
    });
    r.row("Ctrl+N makes", "Choices come from the Templates folders (New > Open Templates folder)", "new file text document template", |ui| {
        let gone = !s.new_file_template.is_empty() && !around.templates.iter().any(|(n, _)| *n == s.new_file_template);
        let shown = if s.new_file_template.is_empty() { "Text Document.txt".to_owned() } else { s.new_file_template.clone() };
        ComboBox::from_id_salt("new_file_template").selected_text(shown).show_ui(ui, |ui| {
            ui.selectable_value(&mut s.new_file_template, String::new(), "Text Document.txt");
            for (name, _) in around.templates {
                ui.selectable_value(&mut s.new_file_template, name.clone(), name);
            }
        });
        if gone {
            ui.label(RichText::new("gone").small().color(crate::ui::jobs_view::attention_color())).on_hover_text("That template isn't in the Templates folder any more, so Ctrl+N makes a Text Document.txt");
        }
    });
}

fn operations(r: &mut Rows, s: &mut Settings) {
    let plain = if cfg!(windows) { "Windows" } else { "Plain copy" };
    r.row("Copy with", "What copies and moves files", "yile windows plain copy engine experimental", |ui| {
        ui.selectable_value(&mut s.copy_engine, false, plain);
        ui.selectable_value(&mut s.copy_engine, true, "Yile")
            .on_hover_text("Same-drive moves are instant renames, files are copied as name.ycopy-part and only get their real name when complete, and errors don't stop the rest");
        ui.label(RichText::new("experimental").weak().small()).on_hover_text("Yile's own copy engine is still being tried out");
    });
    let engine = s.copy_engine;
    let mut row = |label: &str, tip: &str, words: &str, add: &mut dyn FnMut(&mut Ui)| {
        r.row(label, tip, words, |ui| {
            ui.add_enabled_ui(engine, |ui| add(ui));
        });
    };
    row("Shown in", "", "toolbar bottom bar always there minimal status jobs button", &mut |ui| {
        ui.selectable_value(&mut s.jobs_in_status_bar, false, "Toolbar").on_hover_text("A button that comes up while something runs");
        ui.selectable_value(&mut s.jobs_in_status_bar, true, "Bottom bar").on_hover_text("Text with a thin line under it, left of the free space. Finished copies and moves are noted there instead of popping up (errors still do).");
        ui.checkbox(&mut s.jobs_always_show, "Always there").on_hover_text("Otherwise only while something runs, or just ran");
    });
    row("Keep in the list", "How many finished file operations the list keeps, until this window closes", "jobs history finished keep number", &mut |ui| {
        ui.add(egui::Slider::new(&mut s.jobs_keep, Settings::JOBS_KEEP));
    });
    row("Existing names", "When something with that name is already there", "open the list to ask conflicts jobs automatically show", &mut |ui| {
        ui.checkbox(&mut s.jobs_auto_show, "Open the list to ask");
    });
    row("Replaced files", "", "to yile's trash deleted replace", &mut |ui| {
        ui.selectable_value(&mut s.replace_to_trash, true, "To Yile's trash");
        ui.selectable_value(&mut s.replace_to_trash, false, "Deleted");
    });
}

fn programs(r: &mut Rows, s: &mut Settings) {
    r.row("7-Zip", "7-Zip's folder. Empty = found by itself.", "archive path sevenzip", |ui| {
        path_field_beside(ui, &mut s.sevenzip_path, "C:\\Program Files\\7-Zip");
        found(ui, crate::archive::available().as_ref().map(|z| z.gui.as_path()), "Its menu entries are hidden");
    });
    r.row("Archives", "Yile lists, unpacks and packs them itself, with 7-Zip's command line behind it", "zip 7z rar tar open double-click folder extract", |ui| {
        ui.checkbox(&mut s.open_archives, "Double-click opens them in Yile").on_hover_text("Like a folder you can copy out of. Off: the program they belong to. (.iso, .jar and the like always open in theirs; right-click > Archive opens them here.)");
        if crate::archive::cli().is_none() {
            ui.label(RichText::new(if cfg!(windows) { "needs 7-Zip" } else { "needs 7z or 7zz" }).small().color(crate::ui::jobs_view::attention_color()));
        }
    });
    r.row("Yuva", "yuva.exe. Empty = found by itself. Sound files get \"Play in Yuva\" and \"Add to queue\" in their right-click menu.", "path music", |ui| {
        path_field_beside(ui, &mut s.yuva_path, "C:\\Program Files\\Yuva\\yuva.exe");
        found(ui, crate::yuva::find(&s.yuva_path).as_deref(), "\"Play in Yuva\" will say so");
    });
    let tip = format!("For \"Edit\" and middle-click on text and script files (.bat, .txt, .ini…). Now: {}", crate::edit::editor(&s.text_editor).display());
    r.row("Text editor", &tip, "notepad path", |ui| {
        path_field_beside(ui, &mut s.text_editor, "notepad.exe");
    });
    r.row("Text files", "", "double-click opens them in it editor", |ui| {
        ui.checkbox(&mut s.text_in_editor, "Double-click opens them in it")
            .on_hover_text("For .txt, .md, .ini, .json, .log and the like. Scripts (.bat, .ps1, .py…) still run when double-clicked.");
    });
}

/// A path field that leaves room for "found" after it.
fn path_field_beside(ui: &mut Ui, text: &mut String, hint: &str) {
    let w = (ui.available_width() - 78.0).clamp(80.0, 300.0);
    ui.add(TextEdit::singleline(text).desired_width(w).margin(vec2(6.0, 4.0)).hint_text(hint));
}

/// Keys while the panel is open: Esc closes it, Ctrl+F goes to its search box. The ones for files (Delete, Ctrl+V...)
/// do nothing meanwhile, so they can't hit the files behind it.
pub fn keys(ctx: &Context, open: &mut bool, state: &mut SettingsPanel) {
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::F)) {
        state.focus_search();
    }
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
        // The search goes first; in any other text field Esc only leaves the field.
        if !state.find.is_empty() {
            state.find.clear();
        } else if !state.typing {
            *open = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(state: &SettingsPanel, s: &mut Settings) -> usize {
        let around = Around { current_dir: Path::new("/tmp"), sections: &["Places".into()], templates: &[], drives: &[("Root".into(), "/".into())] };
        let mut n = 0;
        let mut drawn = Context::default().run_ui(egui::RawInput::default(), |ui| {
            let mut out = SettingsOut::default();
            n = page_rows(ui, state, s, &around, &mut out);
            assert!(!out.restore_sidebar && !out.forget_views && !out.clean_icons);
        });
        drawn.textures_delta.clear();
        n
    }

    #[test]
    fn looking_at_the_settings_changes_none_and_the_search_covers_every_topic() {
        // (Every choice other than the default, so a control that can't show one would give itself away.)
        for mut s in [Settings::default(), Settings { startup: Startup::Folder, copy_engine: true, jobs_keep: 50, search_view_default: false, thumbnails: false, new_file_template: "gone.txt".into(), ..Default::default() }] {
            let before = s.clone();
            let mut state = SettingsPanel::default();
            let mut all = 0;
            for t in Topic::ALL {
                state.topic = t;
                let n = lines(&state, &mut s);
                assert!(n >= 4, "{t:?}: {n}");
                all += n;
            }
            for (find, want) in [("a", 20..=all), ("yile trash", 2..=2), ("TRASH ask", 1..=1), ("nothing like it", 0..=0)] {
                state.find = find.into();
                let n = lines(&state, &mut s);
                assert!(want.contains(&n), "{find}: {n}");
            }
            assert!(s == before);
        }
    }
}
