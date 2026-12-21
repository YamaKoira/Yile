//! Folder color rules: text files that give folders (and, if asked, files) with certain names a color.
//!
//! ```text
//! red Downloads
//! blue Documents, Pictures "Saved Games"
//! "Season *" teal
//! green <2026>             only the "2026" part of folder names
//! pink <<_>>               every "_" in file names (files only)
//! red orange "Hot stuff"   letters take turns: red, orange, red...
//! ~~Old~~                  struck through
//! ```
//! One line holds colors and names, in any order. Quotes are only needed for names with spaces (or a name that is
//! itself a color word); commas are optional. Names ignore case, `*` matches anything (whole names only).
//!
//! * A plain name is a whole folder name. The first line naming it wins.
//! * `<piece>` colors only that piece, wherever it is in a folder's name; `<<piece>>` does the same in file names
//!   (files only, so `<<screenshot>>` leaves a "Screenshots" folder alone).
//!   `<` and `>` can't be in a Windows file name, so a rule never clashes with a real name. Pieces paint over the
//!   whole-name color; where two pieces overlap, the earlier line wins.
//! * Two or more colors on a line take turns letter by letter (spaces don't count as letters).
//! * `~~name~~` (or `~~<piece>~~`, `~~<<piece>>~~`) strikes it through. A line with only strikes needs no color.
//! * `gray` is the normal text color (handy in a mix: `white gray`); `white` is brighter.
//!
//! Drawing only: nothing here changes sorting or the names themselves.
//!
//! Two layers: one list for all drives (`folder-colors.txt` in Yile's settings folder), and one per drive
//! (`<drive>\.ycore\folder-colors.txt`, so it travels with the drive; the system drive, which has no `.ycore`, keeps
//! its list in the settings folder as `folder-colors-C.txt`). A color set on the folder itself wins over whole-name
//! rules, then the drive's list, then the one for all drives.
//!
//! Cheap: a list is read the first time a name on its drive is looked up, and again only when its date changes
//! (looked at every 2 s). A name's look is worked out once and kept until a list changes, so drawing costs a lookup.

use crate::foldericons::COLORS;
use eframe::egui::Color32;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};

const FILE: &str = "folder-colors.txt";
const CHECK_EVERY: Duration = Duration::from_secs(2);

/// Colors only the rules files know (the right-click menu keeps its presets).
const EXTRA: &[(&str, [u8; 3])] = &[("white", [240, 240, 240])];

/// "gray"/"grey": the normal text color.
fn is_gray(word: &str) -> bool {
    word == "gray" || word == "grey"
}

fn is_color_word(word: &str) -> bool {
    is_gray(word) || COLORS.iter().any(|(k, _, _)| *k == word) || EXTRA.iter().any(|(k, _)| *k == word)
}

/// A color key's look: None = the normal text color (gray, unknown).
fn paint_of(key: &str) -> Paint {
    if let Some(c) = crate::foldericons::color_of(key) {
        return Paint::Color(c);
    }
    match EXTRA.iter().find(|(k, _)| *k == key) {
        Some((_, [r, g, b])) => Paint::Color(Color32::from_rgb(*r, *g, *b)),
        None => Paint::Plain,
    }
}

/// A rule color key's color (None: gray, the normal text color).
pub fn color_of_key(key: &str) -> Option<Color32> {
    match paint_of(key) {
        Paint::Color(c) => Some(c),
        Paint::Plain => None,
    }
}

/// How one letter is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Paint {
    /// The normal text color (as if the folder had no color).
    Plain,
    Color(Color32),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cell {
    /// None: whatever the name would be drawn in anyway.
    pub paint: Option<Paint>,
    pub strike: bool,
}

/// One cell per character of the name.
#[derive(Debug, PartialEq, Eq)]
pub struct NameStyle {
    pub cells: Vec<Cell>,
}

impl NameStyle {
    /// The first colour used in the name (for the folder icon).
    pub fn first_color(&self) -> Option<Color32> {
        self.cells.iter().find_map(|c| match c.paint {
            Some(Paint::Color(c)) => Some(c),
            _ => None,
        })
    }
}

/// What one name on a line stands for.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    /// A whole folder name (lower case, may hold `*`).
    Whole(String),
    /// A piece of a name (lower case, taken as written); `files`: in file names (only), else in folder names.
    Piece { text: String, files: bool },
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Rule {
    target: Target,
    /// Taking turns letter by letter; empty: strike only.
    colors: Vec<String>,
    strike: bool,
}

/// One rules file, read.
struct List {
    file: PathBuf,
    /// Lower-case whole name → colors (first line wins).
    exact: HashMap<String, Vec<String>>,
    /// Whole-name patterns with `*` and their colors, in file order (the first match wins).
    wild: Vec<(String, Vec<String>)>,
    /// Struck whole names and patterns.
    strike_whole: Vec<String>,
    /// Piece rules, in file order.
    pieces: Vec<Rule>,
    /// The file's date when read (None: no file).
    mtime: Option<SystemTime>,
}

impl List {
    fn empty(file: PathBuf, mtime: Option<SystemTime>) -> Self {
        List { file, exact: HashMap::new(), wild: Vec::new(), strike_whole: Vec::new(), pieces: Vec::new(), mtime }
    }

    fn from_text(file: PathBuf, mtime: Option<SystemTime>, text: &str) -> Self {
        let mut list = List::empty(file, mtime);
        for rule in text.lines().flat_map(parse_line) {
            match &rule.target {
                Target::Whole(name) => {
                    if rule.strike {
                        list.strike_whole.push(name.clone());
                    }
                    if rule.colors.is_empty() {
                        continue;
                    }
                    if name.contains('*') {
                        list.wild.push((name.clone(), rule.colors.clone()));
                    } else {
                        list.exact.entry(name.clone()).or_insert_with(|| rule.colors.clone());
                    }
                }
                Target::Piece { .. } => list.pieces.push(rule),
            }
        }
        list
    }

    fn read(file: PathBuf) -> Self {
        let mtime = file_time(&file);
        if mtime.is_none() {
            return List::empty(file, None);
        }
        match std::fs::read_to_string(&file) {
            Ok(text) => List::from_text(file, mtime, &text),
            Err(_) => List::empty(file, mtime),
        }
    }

    /// The whole-name colors for this (lower-case) folder name.
    fn get(&self, name: &str) -> Option<&Vec<String>> {
        self.exact.get(name).or_else(|| self.wild.iter().find(|(p, _)| glob(p, name)).map(|(_, c)| c))
    }

    fn struck(&self, name: &str) -> bool {
        self.strike_whole.iter().any(|p| if p.contains('*') { glob(p, name) } else { p == name })
    }

    fn is_empty(&self) -> bool {
        self.exact.is_empty() && self.wild.is_empty() && self.strike_whole.is_empty() && self.pieces.is_empty()
    }
}

struct Rules {
    all: List,
    /// By drive (see [`drive_key`]).
    drives: HashMap<String, List>,
    checked: Instant,
    /// Worked-out looks by path: (name shown, is folder, has its own color, look (None: plain)). Keyed so a lookup
    /// needs no allocation.
    styles: HashMap<PathBuf, Vec<(String, bool, bool, Option<Arc<NameStyle>>)>>,
}

static RULES: Mutex<Option<Rules>> = Mutex::new(None);

/// The folders on screen now (see [`changed`]).
static ON_SCREEN: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Tells which folders are on screen (cheap when they're the same as last time).
pub fn set_on_screen(dirs: &[&Path]) {
    let mut g = ON_SCREEN.lock().unwrap_or_else(|e| e.into_inner());
    if g.len() != dirs.len() || g.iter().zip(dirs).any(|(a, b)| a != b) {
        *g = dirs.iter().map(|d| d.to_path_buf()).collect();
    }
}

fn with_rules<R>(f: impl FnOnce(&mut Rules) -> R) -> R {
    let mut guard = RULES.lock().unwrap_or_else(|e| e.into_inner());
    let rules = guard.get_or_insert_with(|| Rules {
        all: List::read(all_drives_file()),
        drives: HashMap::new(),
        checked: Instant::now(),
        styles: HashMap::new(),
    });
    f(rules)
}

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

/// One word of a line: its characters, each with whether it was inside quotes.
type Word = Vec<(char, bool)>;

/// Splits a line into words: spaces and commas outside quotes separate; quotes are dropped but remembered, so
/// `<"Saved Games">` stays one word.
fn words(line: &str) -> Vec<Word> {
    let mut out = Vec::new();
    let mut cur: Word = Vec::new();
    let mut quoted = false;
    let mut had_quotes = false;
    for c in line.chars() {
        if c == '"' {
            quoted = !quoted;
            had_quotes = true;
        } else if !quoted && (c.is_whitespace() || c == ',') {
            if !cur.is_empty() || had_quotes {
                out.push(std::mem::take(&mut cur));
            }
            had_quotes = false;
        } else {
            cur.push((c, quoted));
        }
    }
    if !cur.is_empty() || had_quotes {
        out.push(cur);
    }
    out
}

fn starts_with(w: &[(char, bool)], s: &str) -> bool {
    let n = s.chars().count();
    w.len() >= n && w.iter().zip(s.chars()).all(|(&(c, q), m)| !q && c == m)
}

fn ends_with(w: &[(char, bool)], s: &str) -> bool {
    let n = s.chars().count();
    w.len() >= n && w[w.len() - n..].iter().zip(s.chars()).all(|(&(c, q), m)| !q && c == m)
}

/// A word that is a name: its target and whether it is struck through.
fn target_of(mut w: &[(char, bool)]) -> Option<(Target, bool)> {
    let mut strike = false;
    if starts_with(w, "~~") {
        strike = true;
        w = &w[2..];
        if ends_with(w, "~~") {
            w = &w[..w.len() - 2];
        }
    }
    let piece = if starts_with(w, "<<") {
        w = &w[2..];
        Some(true)
    } else if starts_with(w, "<") {
        w = &w[1..];
        Some(false)
    } else {
        None
    };
    if piece.is_some() {
        // Closing marks are optional, and may come in any order with a closing strike.
        loop {
            if ends_with(w, ">") {
                w = &w[..w.len() - 1];
            } else if ends_with(w, "~~") {
                w = &w[..w.len() - 2];
                strike = true;
            } else {
                break;
            }
        }
    }
    let text: String = w.iter().map(|&(c, _)| c).collect::<String>().trim().to_lowercase();
    if text.is_empty() {
        return None;
    }
    let target = match piece {
        Some(files) => Target::Piece { text, files },
        None => Target::Whole(text),
    };
    Some((target, strike))
}

/// One line: the rules it holds. Notes (#), blank lines, lines with names but no color (and no strikes) give none.
fn parse_line(line: &str) -> Vec<Rule> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return Vec::new();
    }
    let mut colors = Vec::new();
    let mut targets = Vec::new();
    for w in words(line) {
        let plain = w.iter().all(|&(_, q)| !q);
        let lower: String = w.iter().map(|&(c, _)| c).collect::<String>().to_lowercase();
        if plain && is_color_word(&lower) {
            colors.push(if is_gray(&lower) { "gray".to_owned() } else { lower });
        } else if let Some(t) = target_of(&w) {
            targets.push(t);
        }
    }
    targets
        .into_iter()
        .filter(|(_, strike)| *strike || !colors.is_empty())
        .map(|(target, strike)| Rule { target, colors: colors.clone(), strike })
        .collect()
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

/// The color key a whole-name rule gives this folder, if any (folder-icon thread). With several colors taking
/// turns, the first stands for the folder where only one color fits (thumbnail badges and such).
pub fn color_for(dir: &Path) -> Option<String> {
    let name = dir.file_name()?.to_string_lossy().to_lowercase();
    let key = drive_key(dir);
    with_rules(|rules| {
        let drive = rules.drives.entry(key).or_insert_with(|| List::read(drive_file(dir)));
        drive.get(&name).or_else(|| rules.all.get(&name)).and_then(|c| c.first()).cloned()
    })
}

/// Lower case, one character for one: keeps positions lined up with the name as written.
fn lower_chars(s: &str) -> Vec<char> {
    s.chars().map(|c| c.to_lowercase().next().unwrap_or(c)).collect()
}

/// Paints `cells[range]` with `colors` taking turns (spaces keep the current color without using a turn). Cells
/// already painted by an earlier rule stay.
fn paint(cells: &mut [Cell], chars: &[char], range: std::ops::Range<usize>, colors: &[String], strike: bool) {
    let mut turn = 0;
    for i in range {
        if !colors.is_empty() {
            if cells[i].paint.is_none() {
                cells[i].paint = Some(paint_of(&colors[turn % colors.len()]));
            }
            if !chars[i].is_whitespace() {
                turn += 1;
            }
        }
        cells[i].strike |= strike;
    }
}

/// Works a name's look out from the lists (drive's first). `own_color`: the folder has a color of its own, which
/// wins over whole-name colors (it is drawn as the base color).
fn work_out(name: &str, is_dir: bool, own_color: bool, lists: [&List; 2]) -> Option<NameStyle> {
    let chars: Vec<char> = name.chars().collect();
    let lower = lower_chars(name);
    let lower_name: String = lower.iter().collect();
    let mut cells = vec![Cell::default(); chars.len()];

    // Pieces first: they paint over the whole-name color.
    for list in lists {
        for rule in &list.pieces {
            let Target::Piece { text, files } = &rule.target else { continue };
            if is_dir == *files {
                continue; // <piece> is for folders, <<piece>> for files.
            }
            let piece = lower_chars(text);
            if piece.is_empty() || piece.len() > lower.len() {
                continue;
            }
            let mut i = 0;
            while i + piece.len() <= lower.len() {
                if lower[i..i + piece.len()] == piece[..] {
                    paint(&mut cells, &chars, i..i + piece.len(), &rule.colors, rule.strike);
                    i += piece.len();
                } else {
                    i += 1;
                }
            }
        }
    }

    if is_dir {
        if !own_color {
            if let Some(colors) = lists.iter().find_map(|l| l.get(&lower_name)) {
                // One color is already the base color: only turns need painting letter by letter.
                if colors.len() > 1 || colors.iter().any(|c| matches!(paint_of(c), Paint::Plain)) {
                    paint(&mut cells, &chars, 0..chars.len(), colors, false);
                }
            }
        }
        if lists.iter().any(|l| l.struck(&lower_name)) {
            cells.iter_mut().for_each(|c| c.strike = true);
        }
    }

    cells.iter().any(|c| *c != Cell::default()).then_some(NameStyle { cells })
}

/// How to draw `name` (as shown for `path`: usually its file name, or a tab's or bookmark's label) beyond its base
/// color, if the rules say anything about it. Cheap after the first call (kept until a rules file changes).
/// `own_color`: the folder has a color of its own.
pub fn style(path: &Path, name: &str, is_dir: bool, own_color: bool) -> Option<Arc<NameStyle>> {
    if name.is_empty() {
        return None;
    }
    with_rules(|rules| {
        if let Some(known) = rules.styles.get(path) {
            if let Some((.., found)) = known.iter().find(|(n, d, o, _)| n == name && *d == is_dir && *o == own_color) {
                return found.clone();
            }
        }
        let drive = rules.drives.entry(drive_key(path)).or_insert_with(|| List::read(drive_file(path)));
        let found = if drive.is_empty() && rules.all.is_empty() {
            None
        } else {
            work_out(name, is_dir, own_color, [drive, &rules.all]).map(Arc::new)
        };
        if rules.styles.len() > 20_000 {
            rules.styles.clear();
        }
        rules.styles.entry(path.to_path_buf()).or_default().push((name.to_owned(), is_dir, own_color, found.clone()));
        found
    })
}

/// [`style`] for something on screen, knowing whether a folder has its own color. Nothing for network paths.
pub fn style_for(path: &Path, name: &str, is_dir: bool) -> Option<Arc<NameStyle>> {
    if crate::platform::is_network_path(path) {
        return None;
    }
    let own = is_dir && crate::foldericons::has_own_color(path);
    style(path, name, is_dir, own)
}

/// Every frame: true when a rules file in use was saved since it was read (it's read again, and folder colors need
/// looking up again). Looks at the files' dates at most every 2 s.
pub fn changed() -> bool {
    let mut guard = RULES.lock().unwrap_or_else(|e| e.into_inner());
    let Some(rules) = guard.as_mut() else {
        return false; // Nothing read yet: nothing shown from them to update.
    };
    if rules.checked.elapsed() < CHECK_EVERY {
        return false;
    }
    rules.checked = Instant::now();
    // Only the drives of the folders on screen: checking a drive's rules file every 2 s would keep a spinning disk
    // that's just shown in the sidebar from ever going to sleep. The others are checked once you open them.
    let shown: std::collections::HashSet<String> = ON_SCREEN.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|d| drive_key(d)).collect();
    let mut any = false;
    let drives = rules.drives.iter_mut().filter(|(k, _)| shown.contains(*k)).map(|(_, l)| l);
    for list in std::iter::once(&mut rules.all).chain(drives) {
        if file_time(&list.file) != list.mtime {
            *list = List::read(std::mem::take(&mut list.file));
            any = true;
        }
    }
    if any {
        rules.styles.clear();
    }
    any
}

fn guide(drive: Option<&Path>) -> String {
    let mut names: Vec<&str> = COLORS.iter().map(|(k, _, _)| *k).chain(EXTRA.iter().map(|(k, _)| *k)).collect();
    names.push("gray");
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
         # Each line has colors and names, in any order:\n\
         #     red Downloads\n\
         #     blue Documents, Pictures \"Saved Games\"\n\
         # Quotes only for names with spaces (or a name that is a color word). Commas are optional.\n\
         # Names ignore upper and lower case; * matches anything (\"Season *\" teal).\n\
         # The same color can have more lines; for a name listed twice, the first line wins.\n\
         # A color set on a folder itself (right-click, Color) wins over whole names.\n\
         #\n\
         # Parts of names:\n\
         #     green <2026>          colors only \"2026\", wherever it is in a folder's name\n\
         #     pink <<_>>            the same, in file names (files only)\n\
         #     yellow <\"my pics\">    quotes go inside the marks\n\
         # Parts paint over the whole name's color. Where two parts overlap, the earlier line wins.\n\
         #\n\
         # More colors on one line take turns letter by letter (spaces don't count):\n\
         #     red orange Downloads\n\
         #     white gray <<draft>>  gray is the normal text color, white is brighter\n\
         #\n\
         # Strike through: ~~Old~~, ~~<old>~~, ~~<<old>>~~ (no color needed; add one to color it too).\n\
         #\n\
         # It's only how names look: sorting and the names themselves don't change.\n\
         # Lines starting with # are notes. Yile picks up changes when you save.\n\
         #\n\
         # Colors: {}\n\
         \n",
        names.join(", ")
    );
    if cfg!(windows) { text.replace('\n', "\r\n") } else { text }
}

const GUIDE_TITLE: &str = "# Yile folder color rules";

/// `text` with its guide replaced by `guide`, or None when nothing needs changing (already current, or the file
/// doesn't start with Yile's guide: then it's left alone). The guide is the leading block of `#` lines up to and
/// including "# Colors: ...", plus the blank lines after it; notes of your own after that stay.
fn refresh_guide(text: &str, guide: &str) -> Option<String> {
    if !text.trim_start_matches('\u{feff}').starts_with(GUIDE_TITLE) {
        return None;
    }
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let leading = lines.iter().take_while(|l| l.trim_start().starts_with('#')).count();
    let mut end = lines[..leading]
        .iter()
        .position(|l| l.trim_start().starts_with("# Colors:"))
        .map(|i| i + 1)
        .unwrap_or(leading);
    while end < lines.len() && lines[end].trim().is_empty() {
        end += 1;
    }
    let rest: String = lines[end..].concat();
    let updated = format!("{guide}{rest}");
    (updated != text).then_some(updated)
}

/// The rules file for all drives (None) or for the drive `drive` is on, made with a short guide if it isn't there
/// yet. Gives its path.
pub fn ensure_file(drive: Option<&Path>) -> std::io::Result<PathBuf> {
    let file = match drive {
        None => all_drives_file(),
        Some(d) => drive_file(d),
    };
    if file.exists() {
        // Bring the guide at the top up to date (it may be from an older Yile); the rules under it stay as they are.
        if let Ok(text) = std::fs::read_to_string(&file) {
            let shown = drive.and_then(crate::ycore::mount_point);
            if let Some(updated) = refresh_guide(&text, &guide(shown.as_deref().or(drive))) {
                let tmp = file.with_extension("txt.tmp");
                if std::fs::write(&tmp, updated).is_ok() {
                    let _ = std::fs::rename(&tmp, &file);
                }
            }
        }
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

    fn whole(name: &str, colors: &[&str]) -> Rule {
        Rule { target: Target::Whole(name.into()), colors: colors.iter().map(|c| c.to_string()).collect(), strike: false }
    }

    fn piece(text: &str, files: bool, colors: &[&str], strike: bool) -> Rule {
        Rule { target: Target::Piece { text: text.into(), files }, colors: colors.iter().map(|c| c.to_string()).collect(), strike }
    }

    #[test]
    fn lines() {
        assert_eq!(parse_line("red Downloads"), vec![whole("downloads", &["red"])]);
        assert_eq!(parse_line("\"Downloads\" red"), vec![whole("downloads", &["red"])]);
        assert_eq!(
            parse_line("Red \"Downloads\", \"Documents\", Pictures"),
            vec![whole("downloads", &["red"]), whole("documents", &["red"]), whole("pictures", &["red"])]
        );
        assert_eq!(parse_line("teal \"Saved Games\""), vec![whole("saved games", &["teal"])]);
        assert_eq!(parse_line("green \"Red\""), vec![whole("red", &["green"])]);
        assert_eq!(parse_line("\"Season *\" teal"), vec![whole("season *", &["teal"])]);
        assert_eq!(parse_line("# red Downloads"), vec![]);
        assert_eq!(parse_line("mauve Downloads"), vec![]); // "mauve" is a name, and there's no color
        assert_eq!(parse_line("red"), vec![]);
        assert_eq!(parse_line("red \"\""), vec![]);
        // Taking turns, gray/grey.
        assert_eq!(parse_line("red orange folder"), vec![whole("folder", &["red", "orange"])]);
        assert_eq!(parse_line("white grey x"), vec![whole("x", &["white", "gray"])]);
    }

    #[test]
    fn pieces_and_strikes() {
        assert_eq!(parse_line("green <2026>"), vec![piece("2026", false, &["green"], false)]);
        assert_eq!(parse_line("pink <<_>>"), vec![piece("_", true, &["pink"], false)]);
        assert_eq!(parse_line("yellow <\"my pics\">"), vec![piece("my pics", false, &["yellow"], false)]);
        assert_eq!(parse_line("yellow \"<red>\""), vec![whole("<red>", &["yellow"])]); // all quoted: a plain name
        assert_eq!(parse_line("~~Old~~"), vec![Rule { target: Target::Whole("old".into()), colors: vec![], strike: true }]);
        assert_eq!(parse_line("~~<<old>>~~"), vec![piece("old", true, &[], true)]);
        assert_eq!(parse_line("red ~~<old>~~"), vec![piece("old", false, &["red"], true)]);
        assert_eq!(parse_line("<old>"), vec![]); // no color, no strike
        assert_eq!(parse_line("red <2026"), vec![piece("2026", false, &["red"], false)]); // closing mark optional
    }

    #[test]
    fn guide_refresh() {
        let new_guide = "# Yile folder color rules\n# new\n# Colors: red\n\n";
        let old = "# Yile folder color rules\n# old\n# Colors: blue\n\n# my note\nred Downloads\n";
        assert_eq!(refresh_guide(old, new_guide).as_deref(), Some("# Yile folder color rules\n# new\n# Colors: red\n\n# my note\nred Downloads\n"));
        // Already current, or not Yile's guide: left alone.
        assert_eq!(refresh_guide("# Yile folder color rules\n# new\n# Colors: red\n\nred x\n", new_guide), None);
        assert_eq!(refresh_guide("# mine\nred x\n", new_guide), None);
        assert_eq!(refresh_guide("red x\n", new_guide), None);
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

    fn list(text: &str) -> List {
        List::from_text(PathBuf::new(), None, text)
    }

    #[test]
    fn first_line_wins() {
        let l = list("red Downloads\nblue downloads Music\nred Pictures\n\"Season *\" teal\n");
        assert_eq!(l.get("downloads").map(|c| c[0].as_str()), Some("red"));
        assert_eq!(l.get("music").map(|c| c[0].as_str()), Some("blue"));
        assert_eq!(l.get("season 2").map(|c| c[0].as_str()), Some("teal"));
        assert_eq!(l.get("other"), None);
    }

    fn color(key: &str) -> Option<Paint> {
        Some(paint_of(key))
    }

    #[test]
    fn looks() {
        let l = list("red <downloaded>\nyellow <pictures>\ngreen <2026>\npink <<_>>\nblue <pic>\n");
        let empty = list("");
        let s = work_out("Downloaded_pictures_2026", true, false, [&l, &empty]).unwrap();
        assert_eq!(s.cells[0].paint, color("red"));
        assert_eq!(s.cells[10].paint, None); // <<_>> is for files only
        assert_eq!(s.cells[11].paint, color("yellow")); // "pictures" came before "pic"
        assert_eq!(s.cells[20].paint, color("green"));
        // Files only get <<>> rules, folders only <> rules.
        let f = work_out("Downloaded_pictures_2026", false, false, [&l, &empty]).unwrap();
        assert_eq!(f.cells[0].paint, None);
        assert_eq!(f.cells[10].paint, color("pink"));
        let shots = list("yellow <<screenshot>>\n");
        assert!(work_out("Screenshots", true, false, [&shots, &empty]).is_none());
        assert!(work_out("Screenshot_2026.png", false, false, [&shots, &empty]).is_some());
        assert!(work_out("readme.txt", false, false, [&l, &empty]).is_none());
    }

    #[test]
    fn turns_and_strikes() {
        let l = list("red orange \"a b\"\n~~Old~~\nwhite gray <<xy>>\nteal Plain\n");
        let empty = list("");
        let s = work_out("A b", true, false, [&l, &empty]).unwrap();
        assert_eq!(s.cells[0].paint, color("red"));
        assert_eq!(s.cells[2].paint, color("orange")); // the space didn't take a turn
        // An own color wins over the whole-name turns.
        assert!(work_out("A b", true, true, [&l, &empty]).is_none());
        // A single whole color is the base color: nothing to draw letter by letter.
        assert!(work_out("plain", true, false, [&l, &empty]).is_none());
        let o = work_out("old", true, false, [&l, &empty]).unwrap();
        assert!(o.cells.iter().all(|c| c.strike && c.paint.is_none()));
        let x = work_out("xy.png", false, false, [&l, &empty]).unwrap();
        assert_eq!(x.cells[0].paint, color("white"));
        assert_eq!(x.cells[1].paint, Some(Paint::Plain));
        assert_eq!(x.cells[2].paint, None);
    }

    #[test]
    fn drive_list_first() {
        let drive = list("blue <x>\n");
        let all = list("red <x>\nred Docs\n");
        let s = work_out("x", true, false, [&drive, &all]).unwrap();
        assert_eq!(s.cells[0].paint, color("blue"));
    }
}
