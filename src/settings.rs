use crate::{config, model::ViewSettings};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Theme {
    #[default]
    Dark,
    Light,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Startup {
    /// Reopen the tabs and window as they were.
    #[default]
    Restore,
    /// Always start in `start_path`.
    Folder,
    Home,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Spacing {
    /// Icons view: names sit on the thumbnail's lower edge (dark strip) and cells are as tight as they get.
    Minimal,
    Small,
    #[default]
    Medium,
    Large,
}

impl Spacing {
    pub fn step(self) -> f32 {
        match self {
            Spacing::Minimal | Spacing::Small => 0.0,
            Spacing::Medium => 1.0,
            Spacing::Large => 2.0,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum LabelLen {
    Small,
    #[default]
    Medium,
    Long,
}

impl LabelLen {
    /// Most characters a List column will make room for; longer names are cut with an ellipsis.
    pub fn chars(self) -> usize {
        match self {
            LabelLen::Small => 20,
            LabelLen::Medium => 32,
            LabelLen::Long => 56,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Ellipsis {
    /// "this is a very lo…"
    #[default]
    End,
    /// "this is a v…ame.png" (keeps the extension visible)
    Middle,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Settings {
    pub label_len: LabelLen,
    pub ellipsis: Ellipsis,
    /// Delete moves files into Yile's own trash (`.yuva\trash`) instead of the Windows Recycle Bin.
    pub use_yile_trash: bool,
    /// Dropping a web link downloads it (Ctrl keeps a .url shortcut).
    pub allow_url_drops: bool,
    /// Icon size in Icons view, synced across every folder.
    pub icon_size: f32,
    /// Icon size of a row in Details/List view (text scales with it), synced across every folder.
    pub row_size: f32,
    pub spacing: Spacing,
    pub hide_single_tab_bar: bool,
    pub list_thumbnails: bool,
    /// Ask Move/Copy in a menu under the cursor after a drop instead of following Shift/Ctrl.
    pub ask_on_drop: bool,
    pub theme: Theme,
    pub startup: Startup,
    pub start_path: String,
    pub remember_views: bool,
    pub auto_media_icons: bool,
    pub thumbnails: bool,
    pub thumb_cache_on_drive: bool,
    pub confirm_trash: bool,
    pub native_drag_out: bool,
    pub sevenzip_path: String,
    pub default_view: ViewSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::Dark,
            startup: Startup::Restore,
            start_path: String::new(),
            remember_views: true,
            auto_media_icons: true,
            label_len: LabelLen::Medium,
            ellipsis: Ellipsis::End,
            use_yile_trash: true,
            allow_url_drops: true,
            icon_size: 72.0,
            row_size: 18.0,
            spacing: Spacing::Medium,
            hide_single_tab_bar: true,
            list_thumbnails: false,
            ask_on_drop: false,
            thumbnails: true,
            thumb_cache_on_drive: true,
            confirm_trash: false,
            native_drag_out: true,
            sevenzip_path: String::new(),
            default_view: ViewSettings::default(),
        }
    }
}

impl Settings {
    pub fn load() -> Self {
        config::read_json("settings.json").unwrap_or_default()
    }

    pub fn save(&self) {
        config::write_json("settings.json", self);
    }
}
