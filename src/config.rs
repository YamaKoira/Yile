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

/// A settings-like file that several Yile windows (separate programs) share. Each window remembers what the file
/// said when it last read or wrote it (`base`). Saving merges: the parts this window changed since then are written,
/// everything else is taken from the file as it is now. So a window that changed nothing never puts back old values,
/// and two windows changing different things both keep their change. Top-level keys are the unit (a setting, or one
/// folder's view).
pub struct Synced {
    name: &'static str,
    base: serde_json::Value,
    stamp: Option<std::time::SystemTime>,
}

impl Synced {
    pub fn load<T: DeserializeOwned + Serialize + Default>(name: &'static str) -> (T, Synced) {
        let value: T = read_json(name).unwrap_or_default();
        let base = serde_json::to_value(&value).unwrap_or_default();
        (value, Synced { name, base, stamp: stamp(name) })
    }

    /// For a value already read from `name` just now (it's the base).
    pub fn new<T: Serialize>(name: &'static str, current: &T) -> Synced {
        Synced { name, base: serde_json::to_value(current).unwrap_or_default(), stamp: stamp(name) }
    }

    /// This window has changes the file doesn't have yet.
    pub fn differs<T: Serialize>(&self, mine: &T) -> bool {
        serde_json::to_value(mine).is_ok_and(|v| v != self.base)
    }

    /// Writes this window's changes into the file. Returns the merged result when it holds other windows' changes
    /// too (the window takes it over), None when it's just this window's own.
    pub fn save<T: DeserializeOwned + Serialize>(&mut self, mine: &T) -> Option<T> {
        let mine_v = serde_json::to_value(mine).ok()?;
        let disk = read_json::<T>(self.name).and_then(|t| serde_json::to_value(t).ok()).unwrap_or_else(|| self.base.clone());
        let merged = merge3(&self.base, &mine_v, &disk);
        if let Ok(text) = serde_json::to_string_pretty(&merged) {
            let _ = write_text_atomic(self.name, &text);
        }
        self.stamp = stamp(self.name);
        let others = merged != mine_v;
        self.base = merged.clone();
        if others {
            serde_json::from_value(merged).ok()
        } else {
            None
        }
    }

    /// Another window saved the file since this one last looked: what this window should have now (its own unsaved
    /// changes kept on top). None when nothing changed. Only a date check unless the file did change.
    pub fn pull<T: DeserializeOwned + Serialize>(&mut self, mine: &T) -> Option<T> {
        let now = stamp(self.name);
        if now == self.stamp {
            return None;
        }
        self.stamp = now;
        // Read as the type and back: missing entries get their defaults, so the base compares like for like.
        let disk = serde_json::to_value(read_json::<T>(self.name)?).ok()?;
        if disk == self.base {
            return None;
        }
        let mine_v = serde_json::to_value(mine).ok()?;
        let merged = merge3(&self.base, &mine_v, &disk);
        // The file is now the base: what this window still differs in is exactly its own unsaved changes.
        self.base = disk;
        serde_json::from_value(merged).ok()
    }
}

fn stamp(name: &str) -> Option<std::time::SystemTime> {
    fs::metadata(config_dir().join(name)).and_then(|m| m.modified()).ok()
}

/// Three-way merge of JSON objects by top-level key: keys `mine` changed (or removed) since `base` come from
/// `mine`, all others from `disk`. Non-objects: `mine` if it changed, else `disk`.
pub fn merge3(base: &serde_json::Value, mine: &serde_json::Value, disk: &serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    match (base, mine, disk) {
        (Value::Object(b), Value::Object(m), Value::Object(d)) => {
            let mut out = d.clone();
            for k in b.keys().chain(m.keys()) {
                if m.get(k) != b.get(k) {
                    match m.get(k) {
                        Some(v) => {
                            out.insert(k.clone(), v.clone());
                        }
                        None => {
                            out.remove(k);
                        }
                    }
                }
            }
            Value::Object(out)
        }
        _ if mine != base => mine.clone(),
        _ => disk.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::merge3;
    use serde_json::json;

    #[test]
    fn merging_keeps_both_windows_changes() {
        let base = json!({"theme": "dark", "zoom": 1.0, "home": "H:/home"});
        // This window changed the zoom; another changed the theme and the home folder.
        let mine = json!({"theme": "dark", "zoom": 1.5, "home": "H:/home"});
        let disk = json!({"theme": "light", "zoom": 1.0, "home": "D:/home"});
        assert_eq!(merge3(&base, &mine, &disk), json!({"theme": "light", "zoom": 1.5, "home": "D:/home"}));
        // A window that changed nothing writes back exactly what's there.
        assert_eq!(merge3(&base, &base, &disk), disk);
    }

    #[test]
    fn merging_folder_views_adds_and_removes_per_folder() {
        let base = json!({"a": 1, "b": 2});
        let mine = json!({"a": 1, "c": 3}); // forgot b, learned c
        let disk = json!({"a": 9, "b": 2, "d": 4}); // another window: changed a, learned d
        assert_eq!(merge3(&base, &mine, &disk), json!({"a": 9, "c": 3, "d": 4}));
    }
}
