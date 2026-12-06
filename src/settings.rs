use crate::{config, model::ViewSettings};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Theme {
    #[default]
    Dark,
    Light,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Settings {
    pub theme: Theme,
    pub restore_session: bool,
    pub confirm_trash: bool,
    pub native_drag_out: bool,
    pub row_height: f32,
    pub default_view: ViewSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::Dark,
            restore_session: true,
            confirm_trash: false,
            native_drag_out: true,
            row_height: 26.0,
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
