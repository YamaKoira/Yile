use directories::ProjectDirs;
use serde::{de::DeserializeOwned, Serialize};
use std::{fs, path::PathBuf};

pub fn config_dir() -> PathBuf {
    ProjectDirs::from("", "Yama", "Yile").map(|d| d.config_dir().to_path_buf()).unwrap_or_else(|| PathBuf::from("."))
}

pub fn read_json<T: DeserializeOwned>(name: &str) -> Option<T> {
    let text = fs::read_to_string(config_dir().join(name)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Writes next to the target and renames, so a crash mid-write can't leave a half-written file behind.
pub fn write_text_atomic(name: &str, text: &str) -> std::io::Result<()> {
    let dir = config_dir();
    fs::create_dir_all(&dir)?;
    let tmp = dir.join(format!("{name}.tmp"));
    fs::write(&tmp, text)?;
    fs::rename(&tmp, dir.join(name))
}

pub fn write_json<T: Serialize>(name: &str, value: &T) {
    if let Ok(text) = serde_json::to_string_pretty(value) {
        let _ = write_text_atomic(name, &text);
    }
}
