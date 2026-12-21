//! The folder icon library: pictures kept in an `Icons` folder (next to yile.exe, and in Yile's settings folder, like
//! Templates), offered in the right-click menu's Folder icon submenu. Its subfolders become submenus
//! (`Icons\website\twitter.png` -> Folder icon > website > twitter). Read again at most every 2 s, only while the
//! menu is open; small previews are made once per picture.

use eframe::egui::{ColorImage, Context, TextureHandle, TextureOptions};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant, SystemTime},
};

const PREVIEW_PX: u32 = 32;
const MAX_DEPTH: usize = 6;

#[derive(Default, Debug, PartialEq)]
pub struct Node {
    pub name: String,
    pub dirs: Vec<Node>,
    /// (name without extension, file)
    pub pics: Vec<(String, PathBuf)>,
}

impl Node {
    pub fn is_empty(&self) -> bool {
        self.dirs.is_empty() && self.pics.is_empty()
    }
}

pub fn app_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("Icons"))).unwrap_or_else(|| PathBuf::from("Icons"))
}

pub fn user_dir() -> PathBuf {
    crate::config::config_dir().join("Icons")
}

/// The library's folders, in the order they're searched.
fn roots() -> Vec<PathBuf> {
    let mut roots = vec![app_dir(), user_dir()];
    // A development build runs from target\debug, so it also reads the repo's own Icons folder.
    if cfg!(debug_assertions) {
        roots.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("Icons"));
    }
    roots
}

/// Colour keys a variant can be named after (`Art.red.png`).
fn is_color_key(k: &str) -> bool {
    k == "white" || crate::foldericons::COLORS.iter().any(|(c, _, _)| c.eq_ignore_ascii_case(k))
}

/// A colour variant's file name stem (`Art.red`): not listed in the menu on its own.
fn is_variant(stem: &str) -> bool {
    stem.rsplit_once('.').is_some_and(|(base, k)| !base.is_empty() && is_color_key(k))
}

/// A library picture as library-relative text (`Yile/Art.png`), if it's in the library.
pub fn relative(path: &Path) -> Option<String> {
    roots().iter().find_map(|r| path.strip_prefix(r).ok()).map(|rel| rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/"))
}

/// The `key` colour of a library picture (`Yile/Art.png` -> `Yile/Art.red.png`), if the library has one.
pub fn variant(lib: &str, key: &str) -> Option<PathBuf> {
    let (dir, file) = lib.rsplit_once('/').unwrap_or(("", lib));
    let (stem, ext) = file.rsplit_once('.').unwrap_or((file, "png"));
    let name = format!("{stem}.{key}.{ext}");
    let rel: PathBuf = dir.split('/').filter(|p| !p.is_empty()).chain(std::iter::once(name.as_str())).collect();
    roots().into_iter().map(|r| r.join(&rel)).find(|p| p.is_file())
}

fn is_picture(p: &Path) -> bool {
    p.extension().map(|e| e.to_string_lossy().to_lowercase()).is_some_and(|e| crate::foldericons::PICTURE_EXTS.contains(&e.as_str()))
}

/// Adds what's in `dir` to `node` (folders with the same name from both places are merged).
fn scan_into(node: &mut Node, dir: &Path, depth: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = e.path();
        if path.is_dir() {
            if depth >= MAX_DEPTH {
                continue;
            }
            let i = match node.dirs.iter().position(|d| d.name.eq_ignore_ascii_case(&name)) {
                Some(i) => i,
                None => {
                    node.dirs.push(Node { name, ..Default::default() });
                    node.dirs.len() - 1
                }
            };
            scan_into(&mut node.dirs[i], &path, depth + 1);
        } else if is_picture(&path) {
            let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or(name);
            if is_variant(&stem) {
                continue;
            }
            if !node.pics.iter().any(|(n, _)| n.eq_ignore_ascii_case(&stem)) {
                node.pics.push((stem, path));
            }
        }
    }
}

fn sort(node: &mut Node) {
    node.dirs.retain(|d| !d.is_empty());
    node.dirs.sort_by_key(|d| d.name.to_lowercase());
    node.pics.sort_by_key(|(n, _)| n.to_lowercase());
    node.dirs.iter_mut().for_each(sort);
}

pub fn scan(roots: &[PathBuf]) -> Node {
    let mut root = Node::default();
    for r in roots {
        scan_into(&mut root, r, 0);
    }
    sort(&mut root);
    root
}

struct Cache {
    tree: Option<(Instant, Arc<Node>)>,
    previews: HashMap<PathBuf, (Option<SystemTime>, Option<TextureHandle>)>,
}

static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(|| Mutex::new(Cache { tree: None, previews: HashMap::new() }));

/// The library as it is now (read again if the last look is over 2 s old).
pub fn tree() -> Arc<Node> {
    let mut c = CACHE.lock().unwrap();
    if let Some((at, t)) = &c.tree {
        if at.elapsed() < Duration::from_secs(2) {
            return t.clone();
        }
    }
    let t = Arc::new(scan(&roots()));
    c.tree = Some((Instant::now(), t.clone()));
    t
}

/// A small preview of a library picture (made once; again if the file changes). None if it can't be read.
pub fn preview(ctx: &Context, path: &Path) -> Option<TextureHandle> {
    let mtime = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    let mut c = CACHE.lock().unwrap();
    if let Some((m, t)) = c.previews.get(path) {
        if *m == mtime {
            return t.clone();
        }
    }
    let tex = image::open(path).ok().map(|img| {
        let small = img.thumbnail(PREVIEW_PX, PREVIEW_PX).to_rgba8();
        let ci = ColorImage::from_rgba_unmultiplied([small.width() as usize, small.height() as usize], small.as_raw());
        ctx.load_texture(format!("yile-iconlib:{}", path.display()), ci, TextureOptions::LINEAR)
    });
    if c.previews.len() > 500 {
        c.previews.clear();
    }
    c.previews.insert(path.to_path_buf(), (mtime, tex.clone()));
    tex
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subfolders_become_submenus_and_merge() {
        let b = std::env::temp_dir().join(format!("yile-iconlib-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&b);
        let (a, u) = (b.join("app"), b.join("user"));
        for d in [a.join("website"), u.join("Website"), u.join("empty"), a.join(".hidden")] {
            std::fs::create_dir_all(d).unwrap();
        }
        for f in [a.join("star.red.png"), a.join("star.png"), a.join("website").join("twitter.png"), u.join("Website").join("reddit.ico"), u.join("notes.txt")] {
            std::fs::write(f, b"x").unwrap();
        }
        let t = scan(&[a, u]);
        assert_eq!(t.pics.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["star"]);
        assert_eq!(t.dirs.len(), 1); // merged, empty and hidden left out
        assert_eq!(t.dirs[0].pics.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["reddit", "twitter"]);
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn variant_names() {
        assert!(is_variant("Art.red") && is_variant("Art.white") && !is_variant("Art") && !is_variant("v1.2") && !is_variant(".red"));
    }
}
