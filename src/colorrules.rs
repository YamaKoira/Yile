//! Folder color rules: text files that give every folder with a certain name a color.
//!
//! ```text
//! red Downloads
//! blue Documents, Pictures "Saved Games"
//! "Season *" teal
//! ```
//! One color per line, with any number of names, in any order. Quotes are only needed for names with spaces (or a
//! name that is itself a color word); commas are optional. Names ignore case, `*` matches anything. The same color
//! can come back on another line; for a name listed twice, the first line wins.
//!
//! Two layers: one list for all drives (`folder-colors.txt` in Yile's settings folder), and one per drive
//! (`<drive>\.ycore\folder-colors.txt`, so it travels with the drive; the system drive, which has no `.ycore`, keeps
//! its list in the settings folder as `folder-colors-C.txt`). A color set on the folder itself wins, then the
//! drive's list, then the one for all drives.
//!
//! Cheap: a list is read the first time a folder of its drive is looked up, and again only when its date changes
//! (looked at every 2 s). A folder's rule is found on the folder-icon thread together with its own color, and cached
//! with it, so drawing costs nothing extra.

use crate::foldericons::COLORS;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant, SystemTime},
};

const FILE: &str = "folder-colors.txt";
const CHECK_EVERY: Duration = Duration::from_secs(2);

/// One rules file, read.
struct List {
    file: PathBuf,
    /// Lower-case name → color key.
    exact: HashMap<String, String>,
    /// Lower-case patterns with `*`, in file order (the first match wins).
    wild: Vec<(String, String)>,
    /// The file's date when read (None: no file).
    mtime: Option<SystemTime>,
}

impl List {
    fn read(file: PathBuf) -> Self {
        let mtime = file_time(&file);
        let mut list = List { file, exact: HashMap::new(), wild: Vec::new(), mtime };
        if mtime.is_none() {
            return list;
        }
        let Ok(text) = std::fs::read_to_string(&list.file) else {
            return list;
        };
        for (color, names) in text.lines().filter_map(parse_line) {
            for name in names {
                if name.contains('*') {
                    list.wild.push((name, color.clone()));
                } else {
                    list.exact.entry(name).or_insert_with(|| color.clone());
                }
            }
        }
        list
    }

    fn get(&self, name: &str) -> Option<&String> {
        self.exact.get(name).or_else(|| self.wild.iter().find(|(p, _)| glob(p, name)).map(|(_, c)| c))
    }
}

struct Rules {
    all: List,
    /// By drive (see [`drive_key`]).
    drives: HashMap<String, List>,
    checked: Instant,
}

static RULES: Mutex<Option<Rules>> = Mutex::new(None);

fn file_time(file: &Path) -> Option<SystemTime> {
    std::fs::metadata(file).and_then(|m| m.modified()).ok()
}

/// The list for all drives.
pub fn all_drives_file() -> PathBuf {
    crate::config::config_dir().join(FILE)
}

/// Which drive a path is on, as a key ("H:\", "/run/media/yama/Data", "/").
fn drive_key(path: &Path) -> String {
    crate::ycore::mount_point(path).map(|m| m.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into())
}

/// The rules file of the drive `path` is on: in its `.ycore`, or (system drive, `/`) in Yile's settings folder.
pub fn drive_file(path: &Path) -> PathBuf {
    if let Some(store) = crate::ycore::dir_for(path) {
        return store.join(FILE);
    }
    let key = drive_key(path);
    let tag: String = key.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    let tag = if tag.is_empty() { "root".to_owned() } else { tag };
    crate::config::config_dir().join(format!("folder-colors-{tag}.txt"))
}

/// Splits a line into words: `"quoted words"` stay together, spaces and commas separate. (text, was quoted)
fn words(line: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let mut chars = line.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() || c == ',' {
            chars.next();
        } else if c == '"' {
            chars.next();
            let w: String = chars.by_ref().take_while(|&c| c != '"').collect();
            out.push((w, true));
        } else {
            let mut w = String::new();
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() || c == ',' || c == '"' {
                    break;
                }
                w.push(c);
                chars.next();
            }
            out.push((w, false));
        }
    }
    out
}

/// One line: a color and the names it's for. Notes (#), blank lines and lines without exactly one color (or
/// without names) give None.
fn parse_line(line: &str) -> Option<(String, Vec<String>)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let mut color = None;
    let mut names = Vec::new();
    for (w, quoted) in words(line) {
        let lower = w.trim().to_lowercase();
        if lower.is_empty() {
            continue;
        }
        if !quoted && COLORS.iter().any(|(k, _, _)| *k == lower) {
            if color.replace(lower).is_some() {
                return None; // Two colors: which one? Skip the line.
            }
        } else {
            names.push(lower);
        }
    }
    let color = color?;
    (!names.is_empty()).then_some((color, names))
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
    let key = drive_key(dir);
    let mut guard = RULES.lock().unwrap();
    let rules = guard.get_or_insert_with(|| Rules { all: List::read(all_drives_file()), drives: HashMap::new(), checked: Instant::now() });
    let drive = rules.drives.entry(key).or_insert_with(|| List::read(drive_file(dir)));
    drive.get(&name).or_else(|| rules.all.get(&name)).cloned()
}

/// Every frame: true when a rules file in use was saved since it was read (it's read again, and folder colors need
/// looking up again). Looks at the files' dates at most every 2 s.
pub fn changed() -> bool {
    let mut guard = RULES.lock().unwrap();
    let Some(rules) = guard.as_mut() else {
        return false; // Nothing read yet: nothing shown from them to update.
    };
    if rules.checked.elapsed() < CHECK_EVERY {
        return false;
    }
    rules.checked = Instant::now();
    let mut any = false;
    for list in std::iter::once(&mut rules.all).chain(rules.drives.values_mut()) {
        if file_time(&list.file) != list.mtime {
            *list = List::read(std::mem::take(&mut list.file));
            any = true;
        }
    }
    any
}

fn guide(drive: Option<&Path>) -> String {
    let mut names: Vec<&str> = COLORS.iter().map(|(k, _, _)| *k).collect();
    names.sort_unstable();
    let scope = match drive {
        None => "Folders with these names get these colors on every drive. Each drive can have its own list too\n\
                 # (Settings, or right-click the drive in the sidebar), which wins over this one."
            .to_owned(),
        Some(d) => format!(
            "Folders with these names get these colors on {} only. This list wins over the one for all drives.",
            d.display()
        ),
    };
    let text = format!(
        "# Yile folder color rules\n\
         #\n\
         # {scope}\n\
         # One color per line, then the folder names, in any order:\n\
         #     red Downloads\n\
         #     blue Documents, Pictures \"Saved Games\"\n\
         # Quotes only for names with spaces (or a name that is a color word). Commas are optional.\n\
         # Names ignore upper and lower case; * matches anything (\"Season *\" teal).\n\
         # The same color can have more lines. A color set on a folder itself (right-click, Color) wins over these.\n\
         # Lines starting with # are notes. Yile picks up changes when you save.\n\
         #\n\
         # Colors: {}\n\
         \n",
        names.join(", ")
    );
    if cfg!(windows) { text.replace('\n', "\r\n") } else { text }
}

/// The rules file for all drives (None) or for the drive `drive` is on, made with a short guide if it isn't there
/// yet. Gives its path.
pub fn ensure_file(drive: Option<&Path>) -> std::io::Result<PathBuf> {
    let file = match drive {
        None => all_drives_file(),
        Some(d) => drive_file(d),
    };
    if file.exists() {
        return Ok(file);
    }
    let dir = file.parent().unwrap_or(Path::new("."));
    if !dir.exists() {
        std::fs::create_dir_all(dir)?;
        if dir.file_name().is_some_and(crate::ycore::is_store_name) {
            crate::platform::hide_path(dir);
        }
    }
    let shown = drive.and_then(crate::ycore::mount_point);
    let tmp = file.with_extension("txt.tmp");
    std::fs::write(&tmp, guide(shown.as_deref().or(drive)))?;
    std::fs::rename(&tmp, &file)?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(s: &str) -> Option<(String, Vec<String>)> {
        parse_line(s)
    }

    #[test]
    fn lines() {
        assert_eq!(line("red Downloads"), Some(("red".into(), vec!["downloads".into()])));
        assert_eq!(line("\"Downloads\" red"), Some(("red".into(), vec!["downloads".into()])));
        assert_eq!(
            line("Red \"Downloads\", \"Documents\", Pictures"),
            Some(("red".into(), vec!["downloads".into(), "documents".into(), "pictures".into()]))
        );
        assert_eq!(line("blue Documents Pictures"), Some(("blue".into(), vec!["documents".into(), "pictures".into()])));
        assert_eq!(line("teal \"Saved Games\""), Some(("teal".into(), vec!["saved games".into()])));
        assert_eq!(line("green \"Red\""), Some(("green".into(), vec!["red".into()])));
        assert_eq!(line("\"Season *\" teal"), Some(("teal".into(), vec!["season *".into()])));
        assert_eq!(line("# red Downloads"), None);
        assert_eq!(line("red blue Downloads"), None);
        assert_eq!(line("mauve Downloads"), None);
        assert_eq!(line("red"), None);
        assert_eq!(line("red \"\""), None);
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

    #[test]
    fn first_line_wins() {
        let dir = std::env::temp_dir().join(format!("yile-colorrules-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join(FILE);
        std::fs::write(&f, "red Downloads\nblue downloads Music\nred Pictures\n\"Season *\" teal\n").unwrap();
        let list = List::read(f);
        assert_eq!(list.get("downloads").map(String::as_str), Some("red"));
        assert_eq!(list.get("music").map(String::as_str), Some("blue"));
        assert_eq!(list.get("pictures").map(String::as_str), Some("red"));
        assert_eq!(list.get("season 2").map(String::as_str), Some("teal"));
        assert_eq!(list.get("other"), None);
        let _ = std::fs::remove_dir_all(dir);
    }
}
