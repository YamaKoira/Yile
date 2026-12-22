use directories::ProjectDirs;
use serde::{de::DeserializeOwned, Serialize};
use std::{fs, path::PathBuf};

pub fn config_dir() -> PathBuf {
    ProjectDirs::from("", "Yama", "Yile").map(|d| d.config_dir().to_path_buf()).unwrap_or_else(|| PathBuf::from("."))
}

pub fn read_json<T: DeserializeOwned>(name: &str) -> Option<T> {
    let text = read_text(name)?;
    match serde_json::from_str(&text) {
        Ok(v) => Some(v),
        Err(_) => {
            keep_unreadable(name);
            None
        }
    }
}

/// The file's text. Another Yile window replacing the file this very moment can make Windows refuse it: tried a few
/// times before giving up.
fn read_text(name: &str) -> Option<String> {
    let path = config_dir().join(name);
    for wait in [15, 40, 100, 0] {
        match fs::read_to_string(&path) {
            Ok(t) => return Some(t),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(wait)),
        }
    }
    None
}

/// A settings file that makes no sense (damaged, or from a much newer Yile) is copied to `<name>.unreadable` before
/// anything gets saved over it, so nothing in it is lost for good.
fn keep_unreadable(name: &str) {
    let dir = config_dir();
    let _ = fs::copy(dir.join(name), dir.join(format!("{name}.unreadable")));
}

/// Like [`read_json`], but one entry this Yile doesn't understand (a choice only a newer version has, after going
/// back to an older one) costs just that entry, not all the others. None when the file isn't there or isn't JSON.
pub fn read_json_lenient<T: DeserializeOwned + Serialize + Default>(name: &str) -> Option<T> {
    let text = read_text(name)?;
    if let Ok(v) = serde_json::from_str(&text) {
        return Some(v);
    }
    keep_unreadable(name);
    lenient(serde_json::from_str(&text).ok()?)
}

fn lenient<T: DeserializeOwned + Serialize + Default>(found: serde_json::Map<String, serde_json::Value>) -> Option<T> {
    let mut good = serde_json::to_value(T::default()).ok()?.as_object()?.clone();
    for (k, v) in found {
        let before = good.insert(k.clone(), v);
        if serde_json::from_value::<T>(good.clone().into()).is_err() {
            match before {
                Some(b) => good.insert(k, b),
                None => good.remove(&k),
            };
        }
    }
    serde_json::from_value(good.into()).ok()
}

/// Puts a freshly written file in the place of the old one. Windows refuses that for the moment something else (an
/// antivirus, the search indexer, another Yile window) is looking at the old file: tried a few times.
pub fn replace_file(new: &std::path::Path, old: &std::path::Path) -> std::io::Result<()> {
    let mut tries = if cfg!(windows) { 8 } else { 1 };
    loop {
        tries -= 1;
        match fs::rename(new, old) {
            Err(e) if tries > 0 && (e.kind() == std::io::ErrorKind::PermissionDenied || matches!(e.raw_os_error(), Some(32 | 33))) => {
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            r => return r,
        }
    }
}

/// Writes next to the target and renames, so a crash mid-write can't leave a half-written file behind.
pub fn write_text_atomic(name: &str, text: &str) -> std::io::Result<()> {
    let dir = config_dir();
    fs::create_dir_all(&dir)?;
    // Per process, so two windows saving at once never write the same temporary file.
    let tmp = dir.join(format!("{name}.{}.tmp", std::process::id()));
    let write = || {
        fs::write(&tmp, text)?;
        // On the disk before it takes the old one's place: a power cut must not leave an empty file.
        fs::File::options().write(true).open(&tmp)?.sync_all()?;
        replace_file(&tmp, &dir.join(name))
    };
    write().inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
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
        let value: T = read_json_lenient(name).unwrap_or_default();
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
    pub fn save<T: DeserializeOwned + Serialize + Default>(&mut self, mine: &T) -> Option<T> {
        let mine_v = serde_json::to_value(mine).ok()?;
        let disk = read_json_lenient::<T>(self.name).and_then(|t| serde_json::to_value(t).ok()).unwrap_or_else(|| self.base.clone());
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
    pub fn pull<T: DeserializeOwned + Serialize + Default>(&mut self, mine: &T) -> Option<T> {
        let now = stamp(self.name);
        if now == self.stamp {
            return None;
        }
        // Read as the type and back: missing entries get their defaults, so the base compares like for like. (Not
        // readable right now: looked at again next time.)
        let disk = serde_json::to_value(read_json_lenient::<T>(self.name)?).ok()?;
        self.stamp = now;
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
    use super::{lenient, merge3};
    use serde_json::json;

    #[test]
    fn one_unknown_choice_doesnt_cost_the_other_settings() {
        use crate::settings::{Settings, Theme};
        let found = json!({"theme": "Light", "spacing": "Gigantic", "home_path": "H:/home", "from_the_future": 1});
        let s: Settings = lenient(found.as_object().unwrap().clone()).unwrap();
        assert_eq!((s.theme, s.home_path.as_str(), s.spacing), (Theme::Light, "H:/home", Settings::default().spacing));
    }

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
