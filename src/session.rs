use crate::{config, model::ViewSettings};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct PaneState {
    pub dir: String,
    pub view: ViewSettings,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct TabState {
    pub panes: Vec<PaneState>,
    pub active_pane: usize,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub struct WindowState {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub maximized: bool,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct Session {
    pub tabs: Vec<TabState>,
    pub active_tab: usize,
    pub window: Option<WindowState>,
    pub sidebar_width: f32,
    /// Split view: how much of the width the left pane gets (0 = not set yet: half).
    pub split_ratio: f32,
}

impl Session {
    pub fn load() -> Option<Self> {
        let s: Session = config::read_json("session.json")?;
        if s.tabs.is_empty() || s.tabs.iter().any(|t| t.panes.is_empty()) {
            return None;
        }
        Some(s)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    pub fn save_json(json: &str) {
        let _ = config::write_text_atomic("session.json", json);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_tolerates_missing_fields() {
        let s = Session {
            tabs: vec![TabState { panes: vec![PaneState { dir: "C:\\x".into(), view: ViewSettings::default() }], active_pane: 0 }],
            active_tab: 0,
            window: Some(WindowState { x: 1.0, y: 2.0, w: 900.0, h: 600.0, maximized: false }),
            sidebar_width: 210.0,
            split_ratio: 0.5,
        };
        let back: Session = serde_json::from_str(&s.to_json()).unwrap();
        assert_eq!(s, back);
        let partial: Session = serde_json::from_str(r#"{"tabs":[{"panes":[{"dir":"/tmp"}]}]}"#).unwrap();
        assert_eq!(partial.tabs[0].panes[0].view, ViewSettings::default());
    }
}
