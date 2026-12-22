use crate::{
    config,
    places::{Bookmark, Place, PlaceKind},
    platform::DriveInfo,
};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct SideItem {
    pub name: String,
    pub path: String,
    pub separator: bool,
    pub home: bool,
    /// A bookmarked file (opens instead of navigating).
    pub file: bool,
    /// A collapsible sub-group header; the entries that follow with a deeper `indent` belong to it.
    pub group: bool,
    pub collapsed: bool,
    pub indent: u8,
    /// The Trash entry: opens Yile's trash and accepts dropped files.
    pub trash: bool,
    /// A sub-group's title colour (a foldericons::COLORS key).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

/// Whether other entries can be nested under this one: sub-groups and folder bookmarks (Home included), not
/// files, separators or the Trash.
pub fn holds(i: &SideItem) -> bool {
    i.group || (!i.separator && !i.file && !i.trash && !i.path.is_empty())
}

/// Whether this entry has entries nested under it right now.
pub fn has_children(items: &[SideItem], idx: usize) -> bool {
    holds(&items[idx]) && items.get(idx + 1).is_some_and(|n| n.indent > items[idx].indent)
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum SectionKind {
    #[default]
    Normal,
    /// Filled automatically with the local drives. Can be collapsed and reordered, never removed.
    Drives,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct Section {
    pub id: u64,
    pub title: String,
    pub kind: SectionKind,
    pub collapsed: bool,
    pub items: Vec<SideItem>,
    /// The group title's colour (a foldericons::COLORS key), drawn darkened like the titles are.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

/// The user-editable sidebar: named groups of folders, separators, and the drives group.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct SidebarCfg {
    pub sections: Vec<Section>,
    pub drive_order: Vec<String>,
    pub next_id: u64,
    /// Set once the Trash entry has been added, so removing it is respected.
    pub trash_added: bool,
}

impl SidebarCfg {
    /// Bookmarks of one section (by title) for the taskbar Jump List, in sidebar order: (name, path, is a file). Groups, separators, Home and
    /// Trash entries and the drives are left out (Windows shows about ten items anyway).
    pub fn jump_list_items(&self, section: &str) -> Vec<(String, std::path::PathBuf, bool)> {
        self.sections
            .iter()
            .filter(|s| s.kind == SectionKind::Normal && s.title.eq_ignore_ascii_case(section))
            .flat_map(|s| s.items.iter())
            .filter(|i| !i.separator && !i.group && !i.trash && !i.home && !i.path.is_empty())
            .map(|i| (i.name.clone(), std::path::PathBuf::from(&i.path), i.file))
            .collect()
    }

    /// Point the sidebar's Home entries at `home` (after the Home folder setting changed). True if one changed.
    pub fn set_home(&mut self, home: &std::path::Path) -> bool {
        let home = home.to_string_lossy().into_owned();
        let mut changed = false;
        for item in self.sections.iter_mut().flat_map(|s| s.items.iter_mut()).filter(|i| i.home) {
            if item.path != home {
                item.path = home.clone();
                changed = true;
            }
        }
        changed
    }

    pub fn defaults(places: &[Place], bookmarks: &[Bookmark]) -> Self {
        let mut place_items: Vec<SideItem> = places
            .iter()
            .map(|p| SideItem { name: p.name.to_owned(), path: p.path.to_string_lossy().into_owned(), home: p.kind == PlaceKind::Home, ..Default::default() })
            .collect();
        place_items.push(SideItem { name: "Trash".into(), trash: true, ..Default::default() });
        let bookmark_items = bookmarks.iter().map(|b| SideItem { name: b.name.clone(), path: b.path.to_string_lossy().into_owned(), ..Default::default() }).collect();
        Self {
            sections: vec![
                Section { id: 1, title: "Places".into(), kind: SectionKind::Normal, collapsed: false, items: place_items, color: None },
                Section { id: 2, title: "Bookmarks".into(), kind: SectionKind::Normal, collapsed: false, items: bookmark_items, color: None },
                Section { id: 3, title: "Drives".into(), kind: SectionKind::Drives, collapsed: false, items: Vec::new(), color: None },
            ],
            drive_order: Vec::new(),
            next_id: 4,
            trash_added: true,
        }
    }

    pub fn load(places: &[Place], bookmarks: &[Bookmark]) -> Self {
        Self::reload().unwrap_or_else(|| Self::defaults(places, bookmarks).complete())
    }

    /// The saved sidebar, or None when there isn't one that can be read right now.
    pub fn reload() -> Option<Self> {
        config::read_json("sidebar.json").filter(|c: &SidebarCfg| !c.sections.is_empty()).map(Self::complete)
    }

    /// Adds what every sidebar has (the drives; once, the trash).
    fn complete(self) -> Self {
        let mut cfg = self;
        if !cfg.sections.iter().any(|s| s.kind == SectionKind::Drives) {
            cfg.sections.push(Section { id: cfg.next_id.max(100), title: "Drives".into(), kind: SectionKind::Drives, collapsed: false, items: Vec::new(), color: None });
            cfg.next_id = cfg.next_id.max(100) + 1;
        }
        if !cfg.trash_added {
            cfg.trash_added = true;
            if !cfg.sections.iter().any(|s| s.items.iter().any(|i| i.trash)) {
                if let Some(si) = cfg.sections.iter().position(|s| s.kind == SectionKind::Normal) {
                    cfg.sections[si].items.push(SideItem { name: "Trash".into(), trash: true, ..Default::default() });
                }
            }
        }
        cfg
    }

    pub fn add_trash(&mut self, sec: usize) {
        if let Some(s) = self.sections.get_mut(sec).filter(|s| s.kind == SectionKind::Normal) {
            s.items.push(SideItem { name: "Trash".into(), trash: true, ..Default::default() });
        }
    }

    pub fn save(&self) {
        config::write_json("sidebar.json", self);
    }

    /// Where "bookmark this folder" goes by default.
    pub fn bookmark_target(&self) -> Option<usize> {
        self.sections.iter().position(|s| s.kind == SectionKind::Normal && s.title.eq_ignore_ascii_case("bookmarks")).or_else(|| self.sections.iter().position(|s| s.kind == SectionKind::Normal))
    }

    /// Adds a folder or a file; files open when clicked.
    pub fn add_folder(&mut self, sec: usize, path: &Path) {
        let Some(s) = self.sections.get_mut(sec) else { return };
        if s.kind != SectionKind::Normal || s.items.iter().any(|i| !i.separator && !i.group && Path::new(&i.path) == path) {
            return;
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string());
        s.items.push(SideItem { name, path: path.to_string_lossy().into_owned(), file: path.is_file(), ..Default::default() });
    }

    /// Number of entries a header owns (itself plus everything nested under it); 1 for anything else.
    pub fn block_len(&self, sec: usize, idx: usize) -> usize {
        let items = &self.sections[sec].items;
        if !holds(&items[idx]) {
            return 1;
        }
        1 + items[idx + 1..].iter().take_while(|i| i.indent > items[idx].indent).count()
    }

    /// Moves an entry (with whatever is nested under it) inside `parent` as its last child, and opens `parent`.
    pub fn move_into(&mut self, from: (usize, usize), parent: (usize, usize)) {
        let ok = |c: &Self, (s, i): (usize, usize)| c.sections.get(s).is_some_and(|sec| i < sec.items.len());
        if !ok(self, from) || !ok(self, parent) || self.sections[parent.0].kind != SectionKind::Normal || !holds(&self.sections[parent.0].items[parent.1]) {
            return;
        }
        let len = self.block_len(from.0, from.1);
        if from.0 == parent.0 && parent.1 >= from.1 && parent.1 < from.1 + len {
            return; // can't go inside itself
        }
        let mut block: Vec<SideItem> = self.sections[from.0].items.drain(from.1..from.1 + len).collect();
        let pi = if from.0 == parent.0 && from.1 < parent.1 { parent.1 - len } else { parent.1 };
        let at = pi + self.block_len(parent.0, pi);
        let items = &mut self.sections[parent.0].items;
        items[pi].collapsed = false;
        let d = (items[pi].indent as i8 + 1) - block[0].indent as i8;
        for it in &mut block {
            it.indent = (it.indent as i8 + d).max(0) as u8;
        }
        for (n, it) in block.into_iter().enumerate() {
            items.insert(at + n, it);
        }
    }

    pub fn insert_group(&mut self, sec: usize, at: usize, indent: u8, name: &str) {
        if let Some(s) = self.sections.get_mut(sec) {
            let at = at.min(s.items.len());
            s.items.insert(at, SideItem { name: name.to_owned(), group: true, indent, ..Default::default() });
        }
    }

    pub fn insert_separator(&mut self, sec: usize, at: usize, indent: u8) {
        if let Some(s) = self.sections.get_mut(sec) {
            let at = at.min(s.items.len());
            s.items.insert(at, SideItem { separator: true, indent, ..Default::default() });
        }
    }

    /// Where the entry at `at` ends up nested if inserted there: inside a group header (or a folder with entries
    /// under it) directly above it, otherwise level with its neighbour.
    fn indent_at(items: &[SideItem], at: usize) -> u8 {
        match at.checked_sub(1).and_then(|i| items.get(i)) {
            // Right under a group header, or between an open folder and its first nested entry.
            Some(p) if p.group || (holds(p) && items.get(at).is_some_and(|n| n.indent > p.indent)) => p.indent + 1,
            Some(p) => p.indent,
            None => 0,
        }
    }

    /// Indent (+1) or outdent (-1) an entry together with whatever is nested under it.
    pub fn shift_indent(&mut self, sec: usize, idx: usize, delta: i8) {
        if sec >= self.sections.len() || idx >= self.sections[sec].items.len() {
            return;
        }
        let len = self.block_len(sec, idx);
        let items = &mut self.sections[sec].items;
        let cur = items[idx].indent as i8;
        let max = idx.checked_sub(1).map(|p| items[p].indent as i8 + holds(&items[p]) as i8).unwrap_or(0);
        let new = (cur + delta).clamp(0, max.max(0));
        let d = new - cur;
        for it in &mut items[idx..idx + len] {
            it.indent = (it.indent as i8 + d).max(0) as u8;
        }
    }

    /// Removes an entry; a removed group or folder keeps what's nested under it (it moves up one level).
    pub fn remove_item(&mut self, sec: usize, idx: usize) {
        if sec >= self.sections.len() || idx >= self.sections[sec].items.len() {
            return;
        }
        let len = self.block_len(sec, idx);
        let items = &mut self.sections[sec].items;
        for it in &mut items[idx + 1..idx + len] {
            it.indent = it.indent.saturating_sub(1);
        }
        items.remove(idx);
    }

    pub fn new_section(&mut self, title: &str) {
        let id = self.next_id.max(10);
        self.next_id = id + 1;
        let at = self.sections.iter().position(|s| s.kind == SectionKind::Drives).unwrap_or(self.sections.len());
        self.sections.insert(at, Section { id, title: title.to_owned(), kind: SectionKind::Normal, collapsed: false, items: Vec::new(), color: None });
    }

    /// Moves an entry (with everything nested under it) so it lands at insertion index `to.1`, which is counted
    /// in the destination as it is *before* the move.
    pub fn move_item(&mut self, from: (usize, usize), to: (usize, usize)) {
        if from.0 >= self.sections.len() || to.0 >= self.sections.len() || from.1 >= self.sections[from.0].items.len() {
            return;
        }
        if self.sections[to.0].kind != SectionKind::Normal {
            return;
        }
        let len = self.block_len(from.0, from.1);
        if from.0 == to.0 && to.1 > from.1 && to.1 < from.1 + len {
            return; // can't drop a group into itself
        }
        let mut block: Vec<SideItem> = self.sections[from.0].items.drain(from.1..from.1 + len).collect();
        let mut ti = to.1;
        if from.0 == to.0 && to.1 > from.1 {
            ti -= len;
        }
        let dest = &mut self.sections[to.0].items;
        let ti = ti.min(dest.len());
        let new_indent = Self::indent_at(dest, ti) as i8;
        let d = new_indent - block[0].indent as i8;
        for it in &mut block {
            it.indent = (it.indent as i8 + d).max(0) as u8;
        }
        for (n, it) in block.into_iter().enumerate() {
            dest.insert(ti + n, it);
        }
    }

    pub fn move_section(&mut self, from: usize, to: usize) {
        if from >= self.sections.len() {
            return;
        }
        let s = self.sections.remove(from);
        let ti = if from < to { to - 1 } else { to };
        self.sections.insert(ti.min(self.sections.len()), s);
    }

    pub fn ordered_drives(&self, drives: &[DriveInfo]) -> Vec<DriveInfo> {
        let pos = |d: &DriveInfo| self.drive_order.iter().position(|k| *k == d.path.to_string_lossy()).unwrap_or(usize::MAX);
        let mut v = drives.to_vec();
        v.sort_by_key(pos); // stable: unknown drives keep their natural order at the end
        v
    }

    pub fn move_drive(&mut self, drives: &[DriveInfo], from: usize, to: usize) {
        let mut keys: Vec<String> = self.ordered_drives(drives).iter().map(|d| d.path.to_string_lossy().into_owned()).collect();
        if from >= keys.len() {
            return;
        }
        let k = keys.remove(from);
        let ti = if from < to { to - 1 } else { to };
        keys.insert(ti.min(keys.len()), k);
        self.drive_order = keys;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn cfg() -> SidebarCfg {
        let mut c = SidebarCfg::defaults(&[], &[]);
        c.sections[0].items.clear();
        for n in ["a", "b", "c"] {
            c.add_folder(1, Path::new(&format!("/x/{n}")));
        }
        c
    }

    fn names(c: &SidebarCfg, s: usize) -> Vec<&str> {
        c.sections[s].items.iter().map(|i| i.name.as_str()).collect()
    }

    #[test]
    fn reorders_items_within_and_across_sections() {
        let mut c = cfg();
        c.move_item((1, 0), (1, 3));
        assert_eq!(names(&c, 1), ["b", "c", "a"]);
        c.move_item((1, 2), (1, 0));
        assert_eq!(names(&c, 1), ["a", "b", "c"]);
        c.move_item((1, 1), (0, 0));
        assert_eq!(names(&c, 0), ["b"]);
        assert_eq!(names(&c, 1), ["a", "c"]);
        c.move_item((0, 0), (2, 0)); // can't drop into the drives group
        assert_eq!(names(&c, 0), ["b"]);
    }

    #[test]
    fn sub_groups_nest_collapse_and_move_as_a_block() {
        let mut c = SidebarCfg::defaults(&[], &[]);
        c.sections[0].items.clear();
        c.insert_group(1, 0, 0, "AI");
        for n in ["kobold.bat", "tavern.bat"] {
            c.add_folder(1, Path::new(&format!("/x/{n}")));
        }
        c.shift_indent(1, 1, 1);
        c.shift_indent(1, 2, 1);
        assert_eq!(c.sections[1].items.iter().map(|i| i.indent).collect::<Vec<_>>(), [0, 1, 1]);
        assert_eq!(c.block_len(1, 0), 3);
        c.add_folder(1, Path::new("/x/plain"));
        assert_eq!(c.sections[1].items[3].indent, 0);
        c.move_item((1, 0), (1, 4)); // group to the end, children travel with it
        assert_eq!(names(&c, 1), ["plain", "AI", "kobold.bat", "tavern.bat"]);
        assert_eq!(c.sections[1].items[2].indent, 1);
        c.move_item((1, 0), (1, 3)); // a plain entry dropped inside the group joins it
        assert_eq!(c.sections[1].items[2].indent, 1);
        c.move_item((1, 0), (1, 2)); // can't move a group into itself
        c.remove_item(1, 0);
        assert!(c.sections[1].items.iter().all(|i| i.indent <= 1));
    }

    #[test]
    fn folders_hold_entries_like_groups() {
        let mut c = SidebarCfg::defaults(&[], &[]);
        c.sections[1].items.clear();
        for n in ["Projects", "Yile", "Yuva", "notes.txt", "Other"] {
            c.add_folder(1, Path::new(&format!("/x/{n}")));
        }
        c.sections[1].items[3].file = true; // notes.txt
        c.shift_indent(1, 1, 1); // Yile under Projects
        c.shift_indent(1, 2, 1); // Yuva too (level with Yile)
        assert_eq!(c.sections[1].items.iter().map(|i| i.indent).collect::<Vec<_>>(), [0, 1, 1, 0, 0]);
        assert!(has_children(&c.sections[1].items, 0));
        assert_eq!(c.block_len(1, 0), 3);
        c.shift_indent(1, 4, 1); // a file above can't hold anything
        assert_eq!(c.sections[1].items[4].indent, 0);
        c.sections[1].items[0].collapsed = true;
        c.move_into((1, 4), (1, 0)); // Other goes inside Projects as the last entry, Projects opens
        assert_eq!(names(&c, 1), ["Projects", "Yile", "Yuva", "Other", "notes.txt"]);
        assert_eq!(c.sections[1].items[3].indent, 1);
        assert!(!c.sections[1].items[0].collapsed);
        c.move_into((1, 0), (1, 1)); // not into itself
        assert_eq!(c.block_len(1, 0), 4);
        c.move_item((1, 4), (1, 1)); // dropped between Projects and Yile: joins Projects
        assert_eq!(c.sections[1].items[1].indent, 1);
        c.remove_item(1, 0); // children move up a level
        assert!(c.sections[1].items.iter().all(|i| i.indent == 0));
    }

    #[test]
    fn dedupes_and_reorders_sections() {
        let mut c = cfg();
        c.add_folder(1, Path::new("/x/a"));
        assert_eq!(c.sections[1].items.len(), 3);
        c.new_section("Work");
        assert_eq!(c.sections[2].title, "Work");
        c.move_section(2, 0);
        assert_eq!(c.sections[0].title, "Work");
        assert_eq!(c.sections.last().unwrap().kind, SectionKind::Drives);
    }

    #[test]
    fn drive_order_is_remembered() {
        let d = |p: &str| DriveInfo { path: PathBuf::from(p), label: String::new(), total: 0, free: 0, removable: false, device: String::new(), mounted: true };
        let drives = vec![d("C:\\"), d("D:\\"), d("E:\\")];
        let mut c = cfg();
        c.move_drive(&drives, 2, 0);
        let order: Vec<_> = c.ordered_drives(&drives).iter().map(|x| x.path.to_string_lossy().into_owned()).collect();
        assert_eq!(order, ["E:\\", "C:\\", "D:\\"]);
    }
}
