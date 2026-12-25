use super::{
    entry::FileEntry,
    group::{group_key, DateCtx},
    sort::compare,
    view::{GroupBy, SortKey, ViewSettings},
};
use std::collections::{BTreeMap, HashMap, HashSet};

pub struct Group {
    pub label: String,
    /// Indices into `Listing::raw`, in display order.
    pub items: Vec<usize>,
    pub collapsed: bool,
    pub total_size: u64,
}

/// A directory listing plus its derived, ready-to-draw order: filtered, sorted and grouped.
#[derive(Default)]
pub struct Listing {
    pub raw: Vec<FileEntry>,
    pub groups: Vec<Group>,
    /// Indices into `raw` of every item that is currently on screen (collapsed groups excluded), in order.
    pub shown: Vec<usize>,
    /// Entry id (see `FileEntry::id`) -> index into `raw`.
    pub by_id: HashMap<String, usize>,
    /// Bumped on every rebuild; used to invalidate layout caches.
    pub gen: u64,
    pub grouped: bool,
    pub hidden_count: usize,
    pub visible_count: usize,
    pub dir_count: usize,
    pub file_count: usize,
    /// The files among them together (not what is inside the folders).
    pub file_bytes: u64,
}

impl Listing {
    pub fn clear(&mut self) {
        self.raw.clear();
        self.groups.clear();
        self.shown.clear();
        self.by_id.clear();
        self.hidden_count = 0;
        self.visible_count = 0;
        self.dir_count = 0;
        self.file_count = 0;
        self.file_bytes = 0;
        self.gen += 1;
    }

    /// The entry with this id (see `FileEntry::id`).
    pub fn get(&self, id: &str) -> Option<&FileEntry> {
        self.by_id.get(id).map(|&i| &self.raw[i])
    }

    pub fn rebuild(&mut self, v: &ViewSettings, filter: &str, collapsed: &HashSet<String>) {
        let filt = Filter::new(filter);
        let mut idx: Vec<usize> = Vec::with_capacity(self.raw.len());
        self.hidden_count = 0;
        self.dir_count = 0;
        self.file_count = 0;
        self.file_bytes = 0;
        for (i, e) in self.raw.iter().enumerate() {
            if e.hidden && !v.show_hidden {
                self.hidden_count += 1;
                continue;
            }
            if !filt.matches(&e.key) {
                continue;
            }
            if e.is_dir {
                self.dir_count += 1;
            } else {
                self.file_count += 1;
                self.file_bytes += e.size;
            }
            idx.push(i);
        }
        self.visible_count = idx.len();
        {
            let raw = &self.raw;
            idx.sort_by(|&a, &b| compare(&raw[a], &raw[b], v.sort, v.ascending, v.folders_first));
        }

        self.groups.clear();
        self.grouped = v.group != GroupBy::None;
        if !self.grouped {
            let total = idx.iter().map(|&i| self.raw[i].size).sum();
            self.groups.push(Group { label: String::new(), items: idx, collapsed: false, total_size: total });
        } else {
            let d = DateCtx::now();
            let mut map: BTreeMap<(i64, String), Vec<usize>> = BTreeMap::new();
            for i in idx {
                map.entry(group_key(&self.raw[i], v.group, &d)).or_default().push(i);
            }
            let mut list: Vec<((i64, String), Vec<usize>)> = map.into_iter().collect();
            let reverse = match (v.group, v.sort) {
                (GroupBy::Name, SortKey::Name) | (GroupBy::Type, SortKey::Type) | (GroupBy::Size, SortKey::Size) => {
                    !v.ascending
                }
                (GroupBy::Modified, SortKey::Modified) => v.ascending,
                _ => false,
            };
            if reverse {
                list.reverse();
            }
            for ((_, label), items) in list {
                let total = items.iter().map(|&i| self.raw[i].size).sum();
                let is_collapsed = collapsed.contains(&label);
                self.groups.push(Group { label, items, collapsed: is_collapsed, total_size: total });
            }
        }

        self.shown.clear();
        for g in &self.groups {
            if !g.collapsed {
                self.shown.extend_from_slice(&g.items);
            }
        }
        self.by_id.clear();
        self.by_id.reserve(self.raw.len());
        for (i, e) in self.raw.iter().enumerate() {
            self.by_id.insert(e.id.clone(), i);
        }
        self.gen += 1;
    }

    pub fn shown_pos(&self, id: &str) -> Option<usize> {
        let target = *self.by_id.get(id)?;
        self.shown.iter().position(|&i| i == target)
    }
}

pub struct Filter {
    needle: String,
    glob: bool,
}

impl Filter {
    pub fn new(text: &str) -> Self {
        let needle = text.trim().to_lowercase();
        let glob = needle.contains('*') || needle.contains('?');
        Self { needle, glob }
    }

    pub fn matches(&self, key: &str) -> bool {
        if self.needle.is_empty() {
            true
        } else if self.glob {
            glob_match(&self.needle, key)
        } else {
            key.contains(&self.needle)
        }
    }
}

pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    fn listing(entries: Vec<FileEntry>) -> Listing {
        Listing { raw: entries, ..Default::default() }
    }

    #[test]
    fn glob() {
        assert!(glob_match("*.png", "a.png"));
        assert!(!glob_match("*.png", "a.jpg"));
        assert!(glob_match("a?c", "abc"));
        assert!(glob_match("*", ""));
        assert!(glob_match("a*b*c", "aXXbYYc"));
    }

    #[test]
    fn sorts_filters_and_hides() {
        let mut l = listing(vec![
            FileEntry::synthetic("b.txt", false, 1, None),
            FileEntry::synthetic("a10.txt", false, 1, None),
            FileEntry::synthetic("a2.txt", false, 1, None),
            FileEntry::synthetic("dir", true, 0, None),
            FileEntry::synthetic(".hidden", false, 1, None),
        ]);
        let mut v = ViewSettings::default();
        l.rebuild(&v, "", &HashSet::new());
        let names: Vec<&str> = l.shown.iter().map(|&i| l.raw[i].name.as_str()).collect();
        assert_eq!(names, ["dir", "a2.txt", "a10.txt", "b.txt"]);
        assert_eq!(l.hidden_count, 1);
        v.show_hidden = true;
        l.rebuild(&v, "a", &HashSet::new());
        let names: Vec<&str> = l.shown.iter().map(|&i| l.raw[i].name.as_str()).collect();
        assert_eq!(names, ["a2.txt", "a10.txt"]);
    }

    #[test]
    fn groups_by_name_and_collapses() {
        let mut l = listing(vec![
            FileEntry::synthetic("apple", false, 1, None),
            FileEntry::synthetic("avocado", false, 1, None),
            FileEntry::synthetic("banana", false, 1, None),
        ]);
        let v = ViewSettings { group: GroupBy::Name, ..Default::default() };
        l.rebuild(&v, "", &HashSet::new());
        assert_eq!(l.groups.len(), 2);
        assert_eq!(l.groups[0].label, "A");
        assert_eq!(l.shown.len(), 3);
        let collapsed: HashSet<String> = ["A".to_string()].into_iter().collect();
        l.rebuild(&v, "", &collapsed);
        assert_eq!(l.shown.len(), 1);
        assert!(l.groups[0].collapsed);
    }

    #[test]
    fn date_groups_newest_first_when_descending() {
        let now = SystemTime::now();
        let old = now - Duration::from_secs(60 * 60 * 24 * 800);
        let mut l = listing(vec![
            FileEntry::synthetic("old", false, 1, Some(old)),
            FileEntry::synthetic("new", false, 1, Some(now)),
        ]);
        let v = ViewSettings { group: GroupBy::Modified, sort: SortKey::Modified, ascending: false, ..Default::default() };
        l.rebuild(&v, "", &HashSet::new());
        assert_eq!(l.groups[0].label, "Today");
        let v = ViewSettings { ascending: true, ..v };
        l.rebuild(&v, "", &HashSet::new());
        assert_eq!(l.groups[0].label, "Older");
    }

    #[test]
    fn size_groups_split_folders() {
        let mut l = listing(vec![
            FileEntry::synthetic("d", true, 0, None),
            FileEntry::synthetic("big", false, 3_000_000_000, None),
            FileEntry::synthetic("small", false, 10, None),
        ]);
        let v = ViewSettings { group: GroupBy::Size, ..Default::default() };
        l.rebuild(&v, "", &HashSet::new());
        let labels: Vec<&str> = l.groups.iter().map(|g| g.label.as_str()).collect();
        assert_eq!(labels, ["Folders", "Tiny (under 16 KiB)", "Huge (1 GiB and up)"]);
    }
}
