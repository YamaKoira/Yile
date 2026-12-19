//! Folder color rules: a text file (`folder-colors.txt` in Yile's config folder, opened from Settings) that gives
//! every folder with a certain name a color, wherever it is: `Downloads: red`. A color set on the folder itself wins.
//!
//! Cheap: the rules are read once (and again only when the file's date changes, looked at every 2 s), and a folder's
//! rule is found on the folder-icon thread together with its own color, so drawing costs nothing extra.

use crate::foldericons::COLORS;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant, SystemTime},
};

const FILE: &str = "folder-colors.txt";
const CHECK_EVERY: Duration = Duration::from_secs(2);

#[derive(Default)]
struct Rules {
    /// Lower-case name → color key.
    exact: HashMap<String, String>,
    /// Lower-case patterns with `*`, in file order (the first match wins).
    wild: Vec<(String, String)>,
    /// The file's date when read (None: no file).
    mtime: Option<SystemTime>,
    loaded: bool,
    checked: Option<Instant>,
}

static RULES: Mutex<Option<Rules>> = Mutex::new(None);

pub fn path() -> PathBuf {
    crate::config::config_dir().join(FILE)
}

fn file_time() -> Option<SystemTime> {
    std::fs::metadata(path()).and_then(|m| m.modified()).ok()
}

/// One line: `Name: color`. Notes (#) and blank lines give None, and so do unknown colors.
fn parse_line(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let (name, color) = line.rsplit_once(':')?;
    let (name, color) = (name.trim().to_lowercase(), color.trim().to_lowercase());
    if name.is_empty() || !COLORS.iter().any(|(k, _, _)| *k == color) {
        return None;
    }
    Some((name, color))
}

fn read() -> Rules {
    let mtime = file_time();
    let mut rules = Rules { mtime, loaded: true, checked: Some(Instant::now()), ..Default::default() };
    let Ok(text) = std::fs::read_to_string(path()) else {
        return rules;
    };
    for (name, color) in text.lines().filter_map(parse_line) {
        if name.contains('*') {
            rules.wild.push((name, color));
        } else {
            rules.exact.entry(name).or_insert(color);
        }
    }
    rules
}

/// `*` matches any run of characters (both already lower case).
fn glob(pattern: &str, name: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if !name.starts_with(first) || name.len() < first.len() + last.len() || !name[first.len()..].ends_with(last) {
        return false;
    }
    let mut rest = &name[first.len()..name.len() - last.len()];
    for part in &parts[1..parts.len() - 1] {
        match rest.find(part) {
            Some(i) => rest = &rest[i + part.len()..],
            None => return false,
        }
    }
    true
}

/// The color key a rule gives this folder, if any (folder-icon thread).
pub fn color_for(dir: &Path) -> Option<String> {
    let name = dir.file_name()?.to_string_lossy().to_lowercase();
    let mut guard = RULES.lock().unwrap();
    let rules = guard.get_or_insert_with(read);
    if let Some(c) = rules.exact.get(&name) {
        return Some(c.clone());
    }
    rules.wild.iter().find(|(p, _)| glob(p, &name)).map(|(_, c)| c.clone())
}

/// Every frame: true when the file was saved since it was read (the rules are read again then, and folder colors
/// need looking up again). Looks at the file's date at most every 2 s.
pub fn changed() -> bool {
    let mut guard = RULES.lock().unwrap();
    let Some(rules) = guard.as_mut() else {
        return false; // Not read yet: nothing shown from it to update.
    };
    if rules.checked.is_some_and(|t| t.elapsed() < CHECK_EVERY) {
        return false;
    }
    rules.checked = Some(Instant::now());
    if file_time() == rules.mtime && rules.loaded {
        return false;
    }
    *rules = read();
    true
}

/// Makes the file (with a short guide) if it isn't there yet, and gives its path.
pub fn ensure_file() -> std::io::Result<PathBuf> {
    let p = path();
    if p.exists() {
        return Ok(p);
    }
    let mut names: Vec<&str> = COLORS.iter().map(|(k, _, _)| *k).collect();
    names.sort_unstable();
    let text = format!(
        "# Yile folder color rules\n\
         #\n\
         # Every folder with one of these names gets that color, wherever it is. One per line:\n\
         #     Name: color\n\
         # Names ignore upper and lower case. * matches anything, e.g. \"Season *: teal\".\n\
         # A color you set on a folder yourself (right-click, Color) wins over these.\n\
         # Lines starting with # are notes. Yile picks up the changes when you save.\n\
         #\n\
         # Colors: {}\n\
         #\n\
         # Downloads: red\n",
        names.join(", ")
    );
    let text = if cfg!(windows) { text.replace('\n', "\r\n") } else { text };
    crate::config::write_text_atomic(FILE, &text)?;
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines() {
        assert_eq!(parse_line("Downloads: red"), Some(("downloads".into(), "red".into())));
        assert_eq!(parse_line("  Season *:Teal  "), Some(("season *".into(), "teal".into())));
        assert_eq!(parse_line("# Downloads: red"), None);
        assert_eq!(parse_line("Downloads: mauve"), None);
        assert_eq!(parse_line("Downloads"), None);
        assert_eq!(parse_line(": red"), None);
    }

    #[test]
    fn globs() {
        assert!(glob("season *", "season 1"));
        assert!(glob("*.git", "repo.git"));
        assert!(glob("a*b*c", "axxbyyc"));
        assert!(!glob("a*b*c", "axxc"));
        assert!(!glob("season *", "seasons"));
        assert!(glob("*", "anything"));
        assert!(!glob("ab*ba", "aba"));
    }
}
