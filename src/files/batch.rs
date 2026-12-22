//! Batch rename: working out the new names (pure, unit-tested) and doing the renames safely.
//!
//! Simple mode gives every item one name, numbered "name (1).ext", "name (2).ext"... Advanced mode applies rules in
//! order to each item's own name. Rules work on the name without its extension (folders: the whole name); the
//! extension stays as it is.

use super::naming::validate_name;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Case {
    #[default]
    Keep,
    Lower,
    Upper,
    /// First letter of each word upper case, the rest lower.
    Title,
    /// First letter of the name upper case, the rest lower.
    Sentence,
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum NumberAt {
    #[default]
    End,
    Start,
    /// The number becomes the whole name.
    Replace,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Rules {
    pub remove_first: usize,
    pub remove_last: usize,
    pub remove_prefix: String,
    pub remove_suffix: String,
    pub add_prefix: String,
    pub add_suffix: String,
    pub find: String,
    pub replace: String,
    pub regex: bool,
    pub match_case: bool,
    pub case: Case,
    pub numbering: bool,
    pub number_start: u32,
    pub number_digits: u32,
    pub number_sep: String,
    pub number_at: NumberAt,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            remove_first: 0,
            remove_last: 0,
            remove_prefix: String::new(),
            remove_suffix: String::new(),
            add_prefix: String::new(),
            add_suffix: String::new(),
            find: String::new(),
            replace: String::new(),
            regex: false,
            match_case: false,
            case: Case::Keep,
            numbering: false,
            number_start: 1,
            number_digits: 1,
            // Nothing between the name and the number unless asked for ("photo1", not "photo 1").
            number_sep: String::new(),
            number_at: NumberAt::End,
        }
    }
}

/// One item going into the batch.
#[derive(Clone, Debug)]
pub struct Item {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Problem {
    /// Not allowed as a file name (the reason).
    Invalid(String),
    /// Two items in the batch would get the same name.
    Twice,
    /// Something else in the folder already has this name.
    Taken,
}

#[derive(Clone, Debug)]
pub struct Row {
    pub new_name: String,
    pub problem: Option<Problem>,
}

impl Row {
    pub fn changes(&self, item: &Item) -> bool {
        self.new_name != item.name
    }
}

/// The name split into the part rules work on and the extension (with its dot) that stays.
pub fn split_name(name: &str, is_dir: bool) -> (&str, &str) {
    if is_dir {
        return (name, "");
    }
    match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    }
}

/// A compiled find & replace (plain text or a regular expression).
pub enum Finder {
    None,
    Plain { find: String, match_case: bool },
    Regex(regex::Regex),
}

impl Finder {
    pub fn new(r: &Rules) -> Result<Self, String> {
        if r.find.is_empty() {
            return Ok(Finder::None);
        }
        if r.regex {
            regex::RegexBuilder::new(&r.find)
                .case_insensitive(!r.match_case)
                .build()
                .map(Finder::Regex)
                .map_err(|e| first_line(&e.to_string()))
        } else {
            Ok(Finder::Plain { find: r.find.clone(), match_case: r.match_case })
        }
    }

    fn apply(&self, text: &str, replace: &str) -> String {
        match self {
            Finder::None => text.to_owned(),
            Finder::Regex(re) => re.replace_all(text, replace).into_owned(),
            Finder::Plain { find, match_case: true } => text.replace(find.as_str(), replace),
            Finder::Plain { find, match_case: false } => replace_ignore_case(text, find, replace),
        }
    }
}

fn first_line(s: &str) -> String {
    // The regex crate's errors are several lines with a caret drawing; the last line says what's wrong.
    s.lines().filter(|l| !l.trim().is_empty()).last().unwrap_or(s).trim().trim_start_matches("error: ").to_owned()
}

fn replace_ignore_case(text: &str, find: &str, replace: &str) -> String {
    let needle: Vec<char> = find.chars().flat_map(char::to_lowercase).collect();
    if needle.is_empty() {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let lower: Vec<Vec<char>> = chars.iter().map(|c| c.to_lowercase().collect()).collect();
    let mut out = String::new();
    let mut i = 0;
    'outer: while i < chars.len() {
        // Does the needle start at char i?
        let mut k = 0;
        let mut j = i;
        while k < needle.len() {
            let Some(l) = lower.get(j) else { break };
            if needle[k..].starts_with(l) {
                k += l.len();
                j += 1;
            } else {
                break;
            }
        }
        if k == needle.len() {
            out.push_str(replace);
            i = j;
            continue 'outer;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn change_case(text: &str, case: Case) -> String {
    match case {
        Case::Keep => text.to_owned(),
        Case::Lower => text.to_lowercase(),
        Case::Upper => text.to_uppercase(),
        Case::Sentence => {
            let mut c = text.chars();
            match c.next() {
                Some(f) => f.to_uppercase().chain(c.as_str().to_lowercase().chars()).collect(),
                None => String::new(),
            }
        }
        Case::Title => {
            let mut out = String::with_capacity(text.len());
            let mut start = true;
            for ch in text.chars() {
                if start {
                    out.extend(ch.to_uppercase());
                } else {
                    out.extend(ch.to_lowercase());
                }
                start = !ch.is_alphanumeric() && ch != '\'';
            }
            out
        }
    }
}

fn strip_prefix_ci<'a>(text: &'a str, prefix: &str, match_case: bool) -> Option<&'a str> {
    if match_case {
        return text.strip_prefix(prefix);
    }
    let n = prefix.chars().count();
    let cut = text.char_indices().nth(n).map(|(i, _)| i).unwrap_or(text.len());
    (text.chars().count() >= n && text[..cut].to_lowercase() == prefix.to_lowercase()).then(|| &text[cut..])
}

fn strip_suffix_ci<'a>(text: &'a str, suffix: &str, match_case: bool) -> Option<&'a str> {
    if match_case {
        return text.strip_suffix(suffix);
    }
    let total = text.chars().count();
    let n = suffix.chars().count();
    if total < n {
        return None;
    }
    let cut = text.char_indices().nth(total - n).map(|(i, _)| i).unwrap_or(text.len());
    (text[cut..].to_lowercase() == suffix.to_lowercase()).then(|| &text[..cut])
}

/// The new name of the `index`-th item (0-based, in the order shown) under the advanced rules.
pub fn apply_rules(item: &Item, index: usize, r: &Rules, finder: &Finder) -> String {
    let (stem, ext) = split_name(&item.name, item.is_dir);
    let mut s: String = stem.to_owned();

    // 1. Remove the first / last N characters.
    let count = s.chars().count();
    let first = r.remove_first.min(count);
    let last = r.remove_last.min(count - first);
    s = s.chars().skip(first).take(count - first - last).collect();

    // 2. Remove a prefix / suffix (only where the name has it). Matching follows "Match case".
    if !r.remove_prefix.is_empty() {
        if let Some(rest) = strip_prefix_ci(&s, &r.remove_prefix, r.match_case) {
            s = rest.to_owned();
        }
    }
    if !r.remove_suffix.is_empty() {
        if let Some(rest) = strip_suffix_ci(&s, &r.remove_suffix, r.match_case) {
            s = rest.to_owned();
        }
    }

    // 3. Add a prefix / suffix.
    s = format!("{}{}{}", r.add_prefix, s, r.add_suffix);

    // 4. Find and replace.
    s = finder.apply(&s, &r.replace);

    // 5. Case.
    s = change_case(&s, r.case);

    // 6. Numbering.
    if r.numbering {
        let n = r.number_start as u64 + index as u64;
        let num = format!("{:0width$}", n, width = r.number_digits.clamp(1, 9) as usize);
        s = match r.number_at {
            NumberAt::End => format!("{s}{}{num}", r.number_sep),
            NumberAt::Start => format!("{num}{}{s}", r.number_sep),
            NumberAt::Replace => num,
        };
    }

    format!("{}{ext}", s.trim())
}

/// Lower-cased full path: Windows names don't care about case.
fn key(p: &Path) -> String {
    p.to_string_lossy().to_lowercase()
}

/// Works out every row. `exists` tells whether a path is taken on disk (swapped out in tests).
/// Simple mode (`simple` = Some(name)): several items in one folder become "name (1).ext", "name (2).ext"... skipping
/// numbers that something outside the batch already has; an item alone in its folder (one item, or search results
/// from different folders) gets "name.ext", or "name (1).ext" if that's taken.
pub fn plan(items: &[Item], simple: Option<&str>, rules: &Rules, finder: &Finder, exists: &dyn Fn(&Path) -> bool) -> Vec<Row> {
    // Taken by something that isn't part of the batch (batch items move out of the way).
    // On Linux "Photo.jpg" may be another file than the batch's "photo.jpg", so a name that only matches without case
    // counts as the batch's own only if it's really the same file.
    let sources: HashMap<String, Vec<&Path>> = items.iter().fold(HashMap::new(), |mut m, i| {
        m.entry(key(&i.path)).or_insert_with(Vec::new).push(i.path.as_path());
        m
    });
    let ours = |p: &Path| sources.get(&key(p)).is_some_and(|v| v.iter().any(|s| cfg!(windows) || *s == p || super::naming::same_entry(s, p)));
    let taken_outside = |p: &Path| exists(p) && !ours(p);
    let target_of = |item: &Item, name: &str| item.path.parent().map(|d| d.join(name)).unwrap_or_else(|| PathBuf::from(name));

    let mut names: Vec<String> = Vec::with_capacity(items.len());
    match simple {
        Some(base) => {
            let base = base.trim();
            // Numbering is per folder: in search results the items can be in different folders, and those can all
            // have the plain name. Only items sharing a folder are numbered, with that folder's own counter.
            names.resize(items.len(), String::new());
            let mut folders: Vec<(String, Vec<usize>)> = Vec::new();
            for (i, it) in items.iter().enumerate() {
                let dir = it.path.parent().map(key).unwrap_or_default();
                match folders.iter_mut().find(|(d, _)| *d == dir) {
                    Some((_, v)) => v.push(i),
                    None => folders.push((dir, vec![i])),
                }
            }
            for (_, idx) in &folders {
                if let [only] = idx[..] {
                    let it = &items[only];
                    let (_, ext) = split_name(&it.name, it.is_dir);
                    let mut name = format!("{base}{ext}");
                    if taken_outside(&target_of(it, &name)) {
                        let mut n = 1;
                        loop {
                            name = format!("{base} ({n}){ext}");
                            if !taken_outside(&target_of(it, &name)) {
                                break;
                            }
                            n += 1;
                        }
                    }
                    names[only] = name;
                } else {
                    // One counter for the folder; a number is skipped if the item's name with it is taken.
                    let mut n = 1u64;
                    for &i in idx {
                        let it = &items[i];
                        let (_, ext) = split_name(&it.name, it.is_dir);
                        loop {
                            let name = format!("{base} ({n}){ext}");
                            n += 1;
                            if !taken_outside(&target_of(it, &name)) || base.is_empty() {
                                names[i] = name;
                                break;
                            }
                        }
                    }
                }
            }
        }
        None => {
            for (i, it) in items.iter().enumerate() {
                names.push(apply_rules(it, i, rules, finder));
            }
        }
    }

    // Clashes inside the batch.
    let mut counts: HashMap<String, usize> = HashMap::new();
    for (it, name) in items.iter().zip(&names) {
        *counts.entry(key(&target_of(it, name))).or_default() += 1;
    }

    items
        .iter()
        .zip(names)
        .map(|(it, new_name)| {
            let target = target_of(it, &new_name);
            let problem = if new_name == it.name {
                None
            } else if let Err(e) = validate_name(&new_name) {
                Some(Problem::Invalid(e))
            } else if counts.get(&key(&target)).copied().unwrap_or(0) > 1 {
                Some(Problem::Twice)
            } else if taken_outside(&target) {
                Some(Problem::Taken)
            } else {
                None
            };
            Row { new_name, problem }
        })
        .collect()
}

/// Puts an item that was moved aside back under its name. If something else has that name by now, it goes beside it
/// ("name (2)"): a rename would silently replace the other one. Returns where it ended up if that isn't its old name.
fn put_back(tmp: &Path, from: &Path) -> Option<PathBuf> {
    let dir = from.parent().unwrap_or(Path::new(""));
    let name = from.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let free = if std::fs::symlink_metadata(from).is_err() { from.to_path_buf() } else { super::naming::unique_path(dir, &name, tmp.is_dir()) };
    match std::fs::rename(tmp, &free) {
        Ok(()) => (free != from).then_some(free),
        Err(_) => Some(tmp.to_path_buf()),
    }
}

/// Renames `pairs` (from -> to). Items whose current name another one is about to take (swaps, chains like a -> b,
/// b -> c, and changes of case only) are moved aside under a temporary name first; everything else is renamed
/// directly. If moving aside fails, what was moved is put back and nothing changes. Returns the pairs that were renamed
/// and the errors.
pub fn run(pairs: &[(PathBuf, PathBuf)]) -> (Vec<(PathBuf, PathBuf)>, Vec<String>) {
    // Thumbnails let go of these first: a video being read for its picture can't be renamed meanwhile.
    let _hands_off = crate::thumbs::let_go(pairs.iter().map(|(from, _)| from.clone()).collect());
    let mut errors = Vec::new();
    let targets: HashSet<String> = pairs.iter().map(|(_, to)| key(to)).collect();
    // (from, where it is meanwhile, to)
    let mut parked: Vec<(PathBuf, PathBuf, PathBuf)> = Vec::new();
    let stamp = std::process::id();
    // Deepest first: a folder renamed before something inside it would take that thing's path away.
    let mut order: Vec<&(PathBuf, PathBuf)> = pairs.iter().collect();
    order.sort_by_key(|(from, _)| std::cmp::Reverse(from.components().count()));
    for (i, (from, to)) in order.into_iter().enumerate() {
        if !targets.contains(&key(from)) {
            parked.push((from.clone(), from.clone(), to.clone()));
            continue;
        }
        let dir = from.parent().unwrap_or(Path::new(""));
        let mut n = 0;
        let tmp = loop {
            let t = dir.join(format!(".yile-rename-{stamp}-{i}-{n}"));
            if std::fs::symlink_metadata(&t).is_err() {
                break t;
            }
            n += 1;
        };
        if let Err(e) = std::fs::rename(from, &tmp) {
            errors.push(format!("{}: {e}", from.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()));
            // Put back what was already moved aside.
            for (f, t, _) in parked.drain(..).rev().filter(|(f, t, _)| f != t) {
                put_back(&t, &f);
            }
            return (Vec::new(), errors);
        }
        parked.push((from.clone(), tmp, to.clone()));
    }
    let mut done = Vec::new();
    for (from, tmp, to) in parked {
        let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let why = if std::fs::symlink_metadata(&to).is_ok() {
            "that name is taken".to_owned()
        } else {
            match std::fs::rename(&tmp, &to) {
                Ok(()) => {
                    done.push((from, to));
                    continue;
                }
                Err(e) => e.to_string(),
            }
        };
        let kept = (tmp != from).then(|| put_back(&tmp, &from)).flatten();
        errors.push(match kept {
            Some(p) => format!("{} couldn't be renamed to {} ({why}); it's called {} now", name(&from), name(&to), name(&p)),
            None => format!("{} couldn't be renamed to {} ({why})", name(&from), name(&to)),
        });
    }
    (done, errors)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(names: &[&str]) -> Vec<Item> {
        names.iter().map(|n| Item { path: PathBuf::from("/d").join(n), name: (*n).into(), is_dir: false }).collect()
    }

    fn names(rows: &[Row]) -> Vec<String> {
        rows.iter().map(|r| r.new_name.clone()).collect()
    }

    fn adv(names_in: &[&str], r: &Rules) -> Vec<Row> {
        let f = Finder::new(r).unwrap();
        plan(&items(names_in), None, r, &f, &|_| false)
    }

    #[test]
    fn simple_numbers_and_keeps_extensions() {
        let r = Rules::default();
        let rows = plan(&items(&["a.jpg", "b.png", "c"]), Some("Trip"), &r, &Finder::None, &|_| false);
        assert_eq!(names(&rows), ["Trip (1).jpg", "Trip (2).png", "Trip (3)"]);
        assert!(rows.iter().all(|r| r.problem.is_none()));
    }

    #[test]
    fn simple_numbers_per_folder() {
        // Search results: items in different folders keep the plain name; only ones sharing a folder are numbered.
        let r = Rules::default();
        let mk = |p: &str| Item { path: PathBuf::from(p), name: Path::new(p).file_name().unwrap().to_string_lossy().into_owned(), is_dir: false };
        let it = vec![mk("/a/x.jpg"), mk("/b/y.jpg"), mk("/c/z.png"), mk("/c/w.png")];
        let rows = plan(&it, Some("Cover"), &r, &Finder::None, &|_| false);
        assert_eq!(names(&rows), ["Cover.jpg", "Cover.jpg", "Cover (1).png", "Cover (2).png"]);
        assert!(rows.iter().all(|r| r.problem.is_none()));
        // Alone in its folder but the name is taken there: " (1)", as for a single rename.
        let taken = |p: &Path| p == Path::new("/a/Cover.jpg");
        let rows = plan(&it[..2], Some("Cover"), &r, &Finder::None, &taken);
        assert_eq!(names(&rows), ["Cover (1).jpg", "Cover.jpg"]);
    }

    #[test]
    fn simple_skips_taken_numbers() {
        let r = Rules::default();
        let taken = |p: &Path| p == Path::new("/d/Trip (2).jpg");
        let rows = plan(&items(&["a.jpg", "b.jpg"]), Some("Trip"), &r, &Finder::None, &taken);
        assert_eq!(names(&rows), ["Trip (1).jpg", "Trip (3).jpg"]);
    }

    #[test]
    fn simple_single_gets_one_when_taken() {
        let r = Rules::default();
        let taken = |p: &Path| p == Path::new("/d/Trip.jpg");
        let rows = plan(&items(&["a.jpg"]), Some("Trip"), &r, &Finder::None, &taken);
        assert_eq!(names(&rows), ["Trip (1).jpg"]);
        let rows = plan(&items(&["a.jpg"]), Some("Trip"), &r, &Finder::None, &|_| false);
        assert_eq!(names(&rows), ["Trip.jpg"]);
    }

    #[test]
    fn batch_members_dont_block_each_other() {
        // a -> b while b -> c: b is part of the batch, so it isn't "taken".
        let r = Rules { find: "x".into(), ..Default::default() };
        let exists = |p: &Path| p == Path::new("/d/b.txt");
        let it = items(&["b.txt"]);
        let f = Finder::new(&r).unwrap();
        let rows = plan(&it, None, &r, &f, &exists);
        assert!(rows[0].problem.is_none());
    }

    #[test]
    fn rules_in_order() {
        let r = Rules { remove_first: 4, add_prefix: "x_".into(), case: Case::Upper, ..Default::default() };
        assert_eq!(names(&adv(&["IMG_0001.jpg"], &r)), ["X_0001.jpg"]);
        let r = Rules { remove_last: 2, ..Default::default() };
        assert_eq!(names(&adv(&["abc.txt"], &r)), ["a.txt"]);
        let r = Rules { remove_prefix: "img_".into(), remove_suffix: "-edit".into(), ..Default::default() };
        assert_eq!(names(&adv(&["IMG_7-EDIT.png", "other.png"], &r)), ["7.png", "other.png"]);
    }

    #[test]
    fn find_replace_plain_and_regex() {
        let r = Rules { find: "cat".into(), replace: "dog".into(), ..Default::default() };
        assert_eq!(names(&adv(&["Wildcat CAT.txt"], &r)), ["Wilddog dog.txt"]);
        let r = Rules { find: "cat".into(), replace: "dog".into(), match_case: true, ..Default::default() };
        assert_eq!(names(&adv(&["Wildcat CAT.txt"], &r)), ["Wilddog CAT.txt"]);
        let r = Rules { find: r"(\d+)-(\d+)".into(), replace: "$2-$1".into(), regex: true, ..Default::default() };
        assert_eq!(names(&adv(&["shot 12-34.png"], &r)), ["shot 34-12.png"]);
        let r = Rules { find: "(".into(), regex: true, ..Default::default() };
        assert!(Finder::new(&r).is_err());
    }

    #[test]
    fn case_and_numbering() {
        let r = Rules { case: Case::Title, ..Default::default() };
        assert_eq!(names(&adv(&["my holiday_PICS.JPG"], &r)), ["My Holiday_Pics.JPG"]);
        let r = Rules { case: Case::Sentence, ..Default::default() };
        assert_eq!(names(&adv(&["MY FILE.txt"], &r)), ["My file.txt"]);
        let r = Rules { numbering: true, number_digits: 3, number_sep: " - ".into(), ..Default::default() };
        assert_eq!(names(&adv(&["a.jpg", "b.jpg"], &r)), ["a - 001.jpg", "b - 002.jpg"]);
        let r = Rules { numbering: true, number_at: NumberAt::Replace, number_start: 9, ..Default::default() };
        assert_eq!(names(&adv(&["a.jpg", "b.jpg"], &r)), ["9.jpg", "10.jpg"]);
    }

    #[test]
    fn clashes_and_invalid() {
        let r = Rules { remove_last: 1, ..Default::default() };
        let rows = adv(&["a1.txt", "a2.txt"], &r);
        assert_eq!(rows[0].problem, Some(Problem::Twice));
        let r = Rules { add_suffix: "?".into(), ..Default::default() };
        assert!(matches!(adv(&["a.txt"], &r)[0].problem, Some(Problem::Invalid(_))));
        let r = Rules { find: "a".into(), replace: "b".into(), ..Default::default() };
        let f = Finder::new(&r).unwrap();
        let rows = plan(&items(&["a.txt"]), None, &r, &f, &|p| p == Path::new("/d/b.txt"));
        assert_eq!(rows[0].problem, Some(Problem::Taken));
        // A case-only change is fine even though the "other" name exists (it's the same file on Windows).
        let r = Rules { case: Case::Upper, ..Default::default() };
        let f = Finder::new(&r).unwrap();
        let rows = plan(&items(&["a.txt"]), None, &r, &f, &|p| p == Path::new("/d/A.txt"));
        assert_eq!(rows[0].problem.is_none(), cfg!(windows), "where case matters it's another file, and taken");
    }

    #[test]
    fn folders_rename_whole_name() {
        let it = vec![Item { path: "/d/v1.0".into(), name: "v1.0".into(), is_dir: true }];
        let r = Rules { add_suffix: "!".into(), ..Default::default() };
        let rows = plan(&it, None, &r, &Finder::new(&r).unwrap(), &|_| false);
        assert_eq!(rows[0].new_name, "v1.0!");
    }

    #[test]
    fn run_swaps_and_chains() {
        let dir = std::env::temp_dir().join(format!("yile-batch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a"), "A").unwrap();
        std::fs::write(dir.join("b"), "B").unwrap();
        let (done, errs) = run(&[(dir.join("a"), dir.join("b")), (dir.join("b"), dir.join("a"))]);
        assert!(errs.is_empty());
        assert_eq!(done.len(), 2);
        assert_eq!(std::fs::read_to_string(dir.join("a")).unwrap(), "B");
        assert_eq!(std::fs::read_to_string(dir.join("b")).unwrap(), "A");
        // Case only, and a plain rename that needs no detour.
        let (done, errs) = run(&[(dir.join("a"), dir.join("A")), (dir.join("b"), dir.join("c"))]);
        assert!(errs.is_empty() && done.len() == 2, "{errs:?}");
        assert_eq!(std::fs::read_to_string(dir.join("A")).unwrap(), "B");
        // A chain whose last link fails (its name is taken): x is y by then, so y must not be put back over it.
        std::fs::write(dir.join("x"), "X").unwrap();
        std::fs::write(dir.join("y"), "Y").unwrap();
        std::fs::write(dir.join("z"), "Z").unwrap();
        let (done, errs) = run(&[(dir.join("x"), dir.join("y")), (dir.join("y"), dir.join("z"))]);
        assert_eq!((done.len(), errs.len()), (1, 1));
        assert_eq!(std::fs::read_to_string(dir.join("y")).unwrap(), "X");
        assert_eq!(std::fs::read_to_string(dir.join("z")).unwrap(), "Z");
        assert_eq!(std::fs::read_to_string(dir.join("y (2)")).unwrap(), "Y");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
