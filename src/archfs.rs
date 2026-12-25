//! Archives as folders: `D:\stuff\photos.zip\2024\beach` is a place inside `photos.zip`. Yile lists, searches and copies
//! out of such places like out of a folder; they are read-only. What's inside is asked from 7-Zip once per archive
//! (`sevenzip`) and remembered until the file changes.

use crate::{
    model::{listing::Filter, FileEntry},
    sevenzip,
};
use std::{
    collections::HashMap,
    path::{Component, Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::{Duration, SystemTime},
};

/// How many archives' contents are remembered.
const KEEP: usize = 8;

/// Archives a double-click opens in Yile. Others 7-Zip can read (.iso, .vhd, .jar, .apk…) usually mean something else to
/// a double-click, so those only open through the right-click menu.
pub fn opens_by_default(p: &Path) -> bool {
    let ext = crate::model::entry::ext_of(&p.to_string_lossy());
    matches!(ext.as_str(), "7z" | "zip" | "rar" | "tar" | "gz" | "tgz" | "bz2" | "tbz2" | "xz" | "txz" | "zst" | "tzst" | "cab" | "lzh" | "arj")
}

/// The archive a path leads into and the place inside it ("" = its top, always with `/`). None for ordinary paths.
/// Only looks at the disk when some part of the path is named like an archive.
pub fn split(path: &Path) -> Option<(PathBuf, String)> {
    let named = |c: &Component| matches!(c, Component::Normal(n) if crate::archive::is_archive(&crate::model::entry::ext_of(&n.to_string_lossy())));
    if !path.components().any(|c| named(&c)) {
        return None;
    }
    let mut parts = path.components();
    let mut acc = PathBuf::new();
    while let Some(c) = parts.next() {
        acc.push(c.as_os_str());
        if named(&c) && acc.is_file() {
            let inner: Vec<String> = parts.map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
            return Some((acc, inner.join("/")));
        }
    }
    None
}

/// Somewhere in an archive, its top included. (An archive file itself is a place to go to, too.)
pub fn is_place(path: &Path) -> bool {
    split(path).is_some()
}

/// Something listed inside an archive (not the archive file itself).
pub fn is_inside(path: &Path) -> bool {
    split(path).is_some_and(|(_, inner)| !inner.is_empty())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Child {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub encrypted: bool,
}

/// Everything in an archive, by folder ("" = the top).
#[derive(Default, Debug)]
pub struct Index {
    folders: HashMap<String, Vec<Child>>,
}

impl Index {
    pub fn new(items: Vec<sevenzip::Item>) -> Self {
        let mut folders: HashMap<String, Vec<Child>> = HashMap::from([(String::new(), Vec::new())]);
        // Where each folder is listed in its parent, to fill in its date when its own line comes after its contents.
        let mut seen: HashMap<String, usize> = HashMap::new();
        for it in items {
            let parts: Vec<&str> = it.path.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
            // 7-Zip never unpacks outside the destination; such names have no place here to be shown at.
            if parts.is_empty() || parts.contains(&"..") {
                continue;
            }
            let mut parent = String::new();
            for (i, name) in parts.iter().enumerate() {
                let last = i + 1 == parts.len();
                let is_dir = !last || it.is_dir;
                let full = if parent.is_empty() { (*name).to_owned() } else { format!("{parent}/{name}") };
                let list = folders.entry(parent.clone()).or_default();
                match seen.get(&full) {
                    // The same file twice (some archives keep old versions): the last one is what gets unpacked.
                    Some(&at) if last && !is_dir && !list[at].is_dir => (list[at].size, list[at].modified) = (it.size, it.modified),
                    Some(&at) if last => list[at].modified = it.modified,
                    Some(_) => {}
                    None => {
                        seen.insert(full.clone(), list.len());
                        let (size, modified) = if last { (if is_dir { 0 } else { it.size }, it.modified) } else { (0, None) };
                        list.push(Child { name: (*name).to_owned(), is_dir, size, modified, encrypted: last && it.encrypted });
                    }
                }
                if is_dir {
                    folders.entry(full.clone()).or_default();
                }
                parent = full;
            }
        }
        Self { folders }
    }

    pub fn children(&self, inner: &str) -> Option<&[Child]> {
        self.folders.get(inner).map(Vec::as_slice)
    }

    pub fn find(&self, inner: &str) -> Option<&Child> {
        let (dir, name) = inner.rsplit_once('/').unwrap_or(("", inner));
        self.folders.get(dir)?.iter().find(|c| c.name == name)
    }

    /// Files below `inner` (or that one file): (bytes, how many, whether any needs a password).
    pub fn total(&self, inner: &str) -> (u64, u64, bool) {
        if let Some(c) = self.find(inner).filter(|c| !c.is_dir) {
            return (c.size, 1, c.encrypted);
        }
        let mut sum = (0, 0, false);
        let mut todo = vec![inner.to_owned()];
        while let Some(dir) = todo.pop() {
            for c in self.children(&dir).unwrap_or_default() {
                if c.is_dir {
                    todo.push(join(&dir, &c.name));
                } else {
                    sum = (sum.0 + c.size, sum.1 + 1, sum.2 || c.encrypted);
                }
            }
        }
        sum
    }
}

pub fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() { name.to_owned() } else { format!("{dir}/{name}") }
}

/// `inner` below `base`, with this system's separators.
pub fn on_disk(base: &Path, inner: &str) -> PathBuf {
    inner.split('/').filter(|p| !p.is_empty()).fold(base.to_path_buf(), |a, p| a.join(p))
}

fn entry(archive: &Path, dir: &str, c: &Child) -> FileEntry {
    FileEntry {
        key: c.name.to_lowercase(),
        ext: if c.is_dir { String::new() } else { crate::model::entry::ext_of(&c.name) },
        id: c.name.clone(),
        path: on_disk(archive, dir).join(&c.name),
        name: c.name.clone(),
        is_dir: c.is_dir,
        is_link: false,
        hidden: c.name.starts_with('.'),
        size: c.size,
        modified: c.modified,
        origin: None,
        folder: None,
    }
}

type Stamp = (Option<SystemTime>, u64);
static INDEXES: Mutex<Vec<(PathBuf, Stamp, Arc<Index>)>> = Mutex::new(Vec::new());

/// What's in this archive. Asks for its password when even the names are encrypted (blocks: worker threads only).
pub fn index(archive: &Path, cancelled: &dyn Fn() -> bool) -> Result<Arc<Index>, String> {
    let md = std::fs::metadata(archive).map_err(|e| e.to_string())?;
    let stamp = (md.modified().ok(), md.len());
    if let Some((_, _, i)) = INDEXES.lock().unwrap().iter().find(|(p, s, _)| p == archive && *s == stamp) {
        return Ok(i.clone());
    }
    let items = with_password(archive, cancelled, &mut |pw| sevenzip::list(archive, pw, cancelled))?;
    let i = Arc::new(Index::new(items));
    let mut all = INDEXES.lock().unwrap();
    all.retain(|(p, _, _)| p != archive);
    if all.len() >= KEEP {
        all.remove(0);
    }
    all.push((archive.to_path_buf(), stamp, i.clone()));
    Ok(i)
}

/// What a folder in an archive holds. None when there is no such folder.
pub fn read_dir(archive: &Path, inner: &str) -> Result<Option<Vec<FileEntry>>, String> {
    let i = index(archive, &|| false)?;
    Ok(i.children(inner).map(|c| c.iter().map(|c| entry(archive, inner, c)).collect()))
}

/// Everything below a folder in an archive whose name matches, as search results. Also how many folders that was.
pub fn search(archive: &Path, inner: &str, filter: &Filter, show_hidden: bool) -> Result<(Vec<FileEntry>, usize), String> {
    let i = index(archive, &|| false)?;
    let (mut found, mut folders) = (Vec::new(), 0);
    let mut todo = std::collections::VecDeque::from([(inner.to_owned(), String::new())]);
    while let Some((dir, rel)) = todo.pop_front() {
        folders += 1;
        for c in i.children(&dir).unwrap_or_default() {
            let e = entry(archive, &dir, c);
            if e.hidden && !show_hidden {
                continue;
            }
            if c.is_dir {
                let sub = if rel.is_empty() { c.name.clone() } else { format!("{rel}{}{}", std::path::MAIN_SEPARATOR, c.name) };
                todo.push_back((join(&dir, &c.name), sub));
            }
            if filter.matches(&e.key) {
                found.push(e.into_result(&rel));
            }
        }
    }
    Ok((found, folders))
}

/// Bytes and files in a folder inside an archive, if `path` is one (from what's already known: never blocks long).
pub fn count(path: &Path) -> Option<(u64, u64)> {
    let (archive, inner) = split(path)?;
    let i = index(&archive, &|| false).ok()?;
    let (bytes, files, _) = i.total(&inner);
    Some((bytes, files))
}

// ---- passwords -------------------------------------------------------------------------------------------------------

/// Typed in this session, by archive. Never written anywhere.
static PASSWORDS: Mutex<Vec<(PathBuf, String)>> = Mutex::new(Vec::new());

struct Question {
    id: u64,
    archive: PathBuf,
    /// The last one was wrong.
    again: bool,
    /// None: not answered yet. Some(None): you'd rather not.
    answer: Option<Option<String>>,
}
static QUESTIONS: Mutex<Vec<Question>> = Mutex::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(1);
static WAKE: OnceLock<crate::files::scan::Wake> = OnceLock::new();

pub fn set_wake(w: crate::files::scan::Wake) {
    let _ = WAKE.set(w);
}

fn wake() {
    if let Some(w) = WAKE.get() {
        w();
    }
}

/// A password somebody waits for: (id, archive, whether the last one was wrong). For the window to ask you.
pub fn question() -> Option<(u64, PathBuf, bool)> {
    QUESTIONS.lock().unwrap().iter().find(|q| q.answer.is_none()).map(|q| (q.id, q.archive.clone(), q.again))
}

/// Is it still waiting for this one? (Its job may have been cancelled.)
pub fn is_asking(id: u64) -> bool {
    QUESTIONS.lock().unwrap().iter().any(|q| q.id == id && q.answer.is_none())
}

pub fn answer(id: u64, password: Option<String>) {
    if let Some(q) = QUESTIONS.lock().unwrap().iter_mut().find(|q| q.id == id) {
        q.answer = Some(password);
    }
}

fn ask(archive: &Path, again: bool, cancelled: &dyn Fn() -> bool) -> Option<String> {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    QUESTIONS.lock().unwrap().push(Question { id, archive: archive.to_path_buf(), again, answer: None });
    wake();
    let answer = loop {
        std::thread::sleep(Duration::from_millis(80));
        // (Finishing in the background: nobody is there to answer.)
        if cancelled() || crate::jobs::in_background() {
            break None;
        }
        if let Some(a) = QUESTIONS.lock().unwrap().iter_mut().find(|q| q.id == id).and_then(|q| q.answer.take()) {
            break a;
        }
    };
    QUESTIONS.lock().unwrap().retain(|q| q.id != id);
    wake();
    answer
}

pub fn known_password(archive: &Path) -> Option<String> {
    PASSWORDS.lock().unwrap().iter().find(|(p, _)| p == archive).map(|(_, w)| w.clone())
}

/// Runs `f` with the archive's password (none at first), asking you for one as long as that's what's wrong.
pub fn with_password<T>(archive: &Path, cancelled: &dyn Fn() -> bool, f: &mut dyn FnMut(Option<&str>) -> Result<T, sevenzip::Fail>) -> Result<T, String> {
    let mut pw = known_password(archive);
    loop {
        match f(pw.as_deref()) {
            Ok(v) => {
                if let Some(w) = pw {
                    let mut all = PASSWORDS.lock().unwrap();
                    all.retain(|(p, _)| p != archive);
                    all.push((archive.to_path_buf(), w));
                }
                return Ok(v);
            }
            Err(sevenzip::Fail::Password) => match ask(archive, pw.is_some(), cancelled) {
                Some(w) => pw = Some(w),
                None => return Err("it needs a password".into()),
            },
            Err(sevenzip::Fail::Cancelled) => return Err("cancelled".into()),
            Err(sevenzip::Fail::Other(e)) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(path: &str, is_dir: bool, size: u64) -> sevenzip::Item {
        sevenzip::Item { path: path.into(), is_dir, size, modified: None, encrypted: false }
    }

    #[test]
    fn folders_come_from_paths_even_without_their_own_line() {
        let i = Index::new(vec![item("a/b/x.txt", false, 5), item("a", true, 0), item("top", false, 2), item("../evil", false, 1), item("a/b/x.txt", false, 7), item("e", true, 0)]);
        let names = |d: &str| i.children(d).unwrap().iter().map(|c| (c.name.clone(), c.is_dir, c.size)).collect::<Vec<_>>();
        assert_eq!(names(""), [("a".into(), true, 0), ("top".into(), false, 2), ("e".into(), true, 0)]);
        assert_eq!(names("a/b"), [("x.txt".into(), false, 7)]);
        assert_eq!(names("e"), []);
        assert!(i.children("nope").is_none());
        assert_eq!(i.total("a"), (7, 1, false));
        assert_eq!(i.total("top"), (2, 1, false));
        assert_eq!(i.total(""), (9, 2, false));
    }

    #[test]
    fn only_real_archive_files_are_places() {
        let root = std::env::temp_dir().join(format!("yile-archfs-{}", std::process::id()));
        std::fs::create_dir_all(root.join("folder.zip/sub")).unwrap();
        std::fs::write(root.join("folder.zip/real.7z"), b"x").unwrap();
        assert_eq!(split(&root.join("folder.zip/sub")), None, "a folder that is only named like one");
        assert_eq!(split(&root.join("folder.zip/real.7z")), Some((root.join("folder.zip/real.7z"), String::new())));
        assert_eq!(split(&root.join("folder.zip/real.7z/a/b")), Some((root.join("folder.zip/real.7z"), "a/b".into())));
        assert!(is_place(&root.join("folder.zip/real.7z")) && !is_inside(&root.join("folder.zip/real.7z")));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
