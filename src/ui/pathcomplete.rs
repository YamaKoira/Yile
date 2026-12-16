//! Address bar completion: the rest of the first matching folder as grey ghost text, Ctrl+Tab / Shift+Tab (or Down /
//! Up) to cycle through the matches, Tab to go into the highlighted one, and a small list of the matches under the bar.
//!
//! Folders only, matched by the start of their name (case ignored). The folder being typed in is listed on its own
//! thread, so a slow drive never stalls typing. Network paths are never listed.

use crate::{platform, workspace::pane::clean_path_text};
use std::{
    cell::RefCell,
    path::PathBuf,
    sync::mpsc::{channel, Receiver},
};

/// Shown in the list under the bar at most.
pub const MAX_SHOWN: usize = 8;

#[derive(Default)]
struct Completer {
    /// The folder whose subfolders are in `names` (or being listed).
    dir: Option<PathBuf>,
    names: Vec<String>,
    rx: Option<Receiver<(PathBuf, Vec<String>)>>,
    /// Tab cycling: the text as typed (before any completion) and which match is in the box now.
    cycle: Option<(String, usize)>,
}

thread_local! {
    static STATE: RefCell<Completer> = RefCell::new(Completer::default());
}

/// `text` split after its last separator: ("C:\Users\", "Do"). None when there is no separator yet.
pub fn split(text: &str) -> Option<(&str, &str)> {
    let i = text.rfind(['\\', '/'])?;
    Some((&text[..=i], &text[i + 1..]))
}

/// Never list anything that looks like a network location.
fn is_network(text: &str) -> bool {
    let t = text.trim_start_matches('"');
    t.starts_with("\\\\") || t.starts_with("//")
}

/// Subfolder names of `names` that start with `leaf` (case ignored), in order.
pub fn matching<'a>(names: &'a [String], leaf: &str) -> Vec<&'a String> {
    let l = leaf.to_lowercase();
    names.iter().filter(|n| n.to_lowercase().starts_with(&l)).collect()
}

pub struct View {
    /// The text the user typed (the cycle's base when cycling).
    pub typed: String,
    pub matches: Vec<String>,
    /// Which match is in the box (cycling), if any.
    pub current: Option<usize>,
}

/// Call each frame while the bar is being edited. Keeps the folder listing up to date and returns what to show.
pub fn update(text: &str, wake: impl Fn() + Send + 'static) -> Option<View> {
    STATE.with(|st| {
        let mut st = st.borrow_mut();
        if let Some(rx) = &st.rx {
            if let Ok((dir, names)) = rx.try_recv() {
                if st.dir.as_ref() == Some(&dir) {
                    st.names = names;
                }
                st.rx = None;
            }
        }
        // While cycling, the box holds a completed name; matches still come from what was typed.
        let typed = match &st.cycle {
            Some((base, _)) => base.clone(),
            None => text.to_owned(),
        };
        if is_network(&typed) {
            return None;
        }
        let (dir_text, leaf) = split(&typed)?;
        let dir = clean_path_text(dir_text);
        if platform::is_network_path(&dir) {
            return None;
        }
        if st.dir.as_ref() != Some(&dir) {
            st.dir = Some(dir.clone());
            st.names.clear();
            let (tx, rx) = channel();
            st.rx = Some(rx);
            let _ = std::thread::Builder::new().name("yile-pathcomplete".into()).spawn(move || {
                let mut names = crate::files::list_subdirs(&dir, 5000);
                names.sort_by_key(|n| n.to_lowercase());
                let _ = tx.send((dir, names));
                wake();
            });
        }
        let matches: Vec<String> = matching(&st.names, leaf).into_iter().cloned().collect();
        Some(View { typed: typed.clone(), matches, current: st.cycle.as_ref().map(|c| c.1) })
    })
}

/// The ghost text: the rest of the first match, when the box holds exactly what was typed.
pub fn ghost(text: &str, view: &View) -> Option<String> {
    if view.current.is_some() || text != view.typed {
        return None;
    }
    let (_, leaf) = split(text)?;
    if leaf.is_empty() {
        return None;
    }
    let first = view.matches.first()?;
    Some(first.chars().skip(leaf.chars().count()).collect())
}

/// Tab: go into the highlighted match (the first one when none is highlighted), ready for the next level.
pub fn enter(view: &View) -> Option<String> {
    let name = view.matches.get(view.current.unwrap_or(0))?;
    let text = accept(&view.typed, name, true);
    reset();
    Some(text)
}

/// Ctrl+Tab (+1) / Shift+Tab (-1): highlight the next match and put it in the box. Returns the new text.
pub fn step(view: &View, dir: i32) -> Option<String> {
    if view.matches.is_empty() {
        return None;
    }
    let n = view.matches.len() as i32;
    let next = match view.current {
        Some(c) => (c as i32 + dir).rem_euclid(n) as usize,
        None if dir > 0 => 0,
        None => (n - 1) as usize,
    };
    STATE.with(|st| st.borrow_mut().cycle = Some((view.typed.clone(), next)));
    Some(accept(&view.typed, &view.matches[next], false))
}

/// `typed` with its last part replaced by `name` (and a separator after it with `descend`).
pub fn accept(typed: &str, name: &str, descend: bool) -> String {
    let Some((dir_text, _)) = split(typed) else { return typed.to_owned() };
    let sep = dir_text.chars().last().unwrap_or('\\');
    let mut s = format!("{dir_text}{name}");
    if descend {
        s.push(sep);
    }
    s
}

/// Typing (anything but Tab) ends a cycle: what's in the box becomes the new "typed".
pub fn reset() {
    STATE.with(|st| st.borrow_mut().cycle = None);
}

/// The bar closed: forget everything.
pub fn clear() {
    STATE.with(|st| *st.borrow_mut() = Completer::default());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_and_matches() {
        assert_eq!(split(r"C:\Users\Do"), Some((r"C:\Users\", "Do")));
        assert_eq!(split("/home/ya"), Some(("/home/", "ya")));
        assert_eq!(split("abc"), None);
        let names: Vec<String> = ["Documents", "Downloads", "desktop", "Music"].iter().map(|s| s.to_string()).collect();
        assert_eq!(matching(&names, "do").len(), 2);
        assert_eq!(matching(&names, "DE").len(), 1);
        assert_eq!(matching(&names, "").len(), 4);
    }

    #[test]
    fn accepts_and_ghosts() {
        assert_eq!(accept(r"C:\Users\Do", "Downloads", true), r"C:\Users\Downloads\");
        assert_eq!(accept("/home/ya", "yama", false), "/home/yama");
        let v = View { typed: r"C:\Do".into(), matches: vec!["Documents".into()], current: None };
        assert_eq!(ghost(r"C:\Do", &v).as_deref(), Some("cuments"));
        assert_eq!(ghost(r"C:\", &v), None);
    }

    #[test]
    fn never_network() {
        assert!(is_network(r"\\server\share\"));
        assert!(is_network("//server/share/"));
        assert!(update(r"\\server\share\x", || {}).is_none());
    }
}
