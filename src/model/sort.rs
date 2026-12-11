use super::{entry::FileEntry, view::SortKey};
use std::cmp::Ordering;

/// Natural ordering: "file2" < "file10". Callers pass lower-cased keys.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let mut ai = a.chars().peekable();
    let mut bi = b.chars().peekable();
    loop {
        match (ai.peek().copied(), bi.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let na = take_digits(&mut ai);
                let nb = take_digits(&mut bi);
                let ta = na.trim_start_matches('0');
                let tb = nb.trim_start_matches('0');
                let o = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                if o != Ordering::Equal {
                    return o;
                }
                let o = na.len().cmp(&nb.len());
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(x), Some(y)) => {
                if x != y {
                    // Punctuation like "[!]" or "_old" goes first, then numbers, then letters.
                    return char_class(x).cmp(&char_class(y)).then(x.cmp(&y));
                }
                ai.next();
                bi.next();
            }
        }
    }
}

fn char_class(c: char) -> u8 {
    if c.is_ascii_digit() {
        1
    } else if c.is_alphabetic() {
        2
    } else {
        0
    }
}

fn take_digits(it: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    let mut s = String::new();
    while let Some(&c) = it.peek() {
        if c.is_ascii_digit() {
            s.push(c);
            it.next();
        } else {
            break;
        }
    }
    s
}

pub fn compare(a: &FileEntry, b: &FileEntry, key: SortKey, ascending: bool, folders_first: bool) -> Ordering {
    if folders_first && a.is_dir != b.is_dir {
        return b.is_dir.cmp(&a.is_dir);
    }
    let by_name = || natural_cmp(&a.key, &b.key).then_with(|| a.name.cmp(&b.name));
    let o = match key {
        SortKey::Name => by_name(),
        SortKey::Modified => a.modified.cmp(&b.modified).then_with(by_name),
        SortKey::Size => {
            if a.is_dir && b.is_dir {
                by_name()
            } else {
                a.size.cmp(&b.size).then_with(by_name)
            }
        }
        // In a trash the Type column shows where items came from, so it sorts by that.
        SortKey::Type if a.origin.is_some() || b.origin.is_some() => {
            let folder = |e: &FileEntry| e.origin.as_deref().map(|o| o.to_lowercase()).unwrap_or_default();
            folder(a).cmp(&folder(b)).then_with(by_name)
        }
        SortKey::Type => a.ext.cmp(&b.ext).then_with(by_name),
        SortKey::Folder => {
            let folder = |e: &FileEntry| e.folder.as_deref().map(str::to_lowercase).unwrap_or_default();
            natural_cmp(&folder(a), &folder(b)).then_with(by_name)
        }
    };
    if ascending {
        o
    } else {
        o.reverse()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_numbers() {
        assert_eq!(natural_cmp("file2", "file10"), Ordering::Less);
        assert_eq!(natural_cmp("a10b", "a9b"), Ordering::Greater);
        assert_eq!(natural_cmp("x", "x"), Ordering::Equal);
        assert_eq!(natural_cmp("a", "ab"), Ordering::Less);
        assert_eq!(natural_cmp("img001", "img01"), Ordering::Greater);
    }

    #[test]
    fn symbols_sort_before_numbers_and_letters() {
        let mut v = vec!["4chan", "affinity", "[!]", "_misc", "(new)", "Zeta"];
        v.sort_by(|a, b| natural_cmp(&a.to_lowercase(), &b.to_lowercase()));
        assert_eq!(v, ["(new)", "[!]", "_misc", "4chan", "affinity", "Zeta"]);
    }

    #[test]
    fn folders_first_ignores_direction() {
        let d = FileEntry::synthetic("zdir", true, 0, None);
        let f = FileEntry::synthetic("afile", false, 5, None);
        assert_eq!(compare(&d, &f, SortKey::Name, true, true), Ordering::Less);
        assert_eq!(compare(&d, &f, SortKey::Name, false, true), Ordering::Less);
        assert_eq!(compare(&d, &f, SortKey::Name, true, false), Ordering::Greater);
    }

    #[test]
    fn size_sorts_and_reverses() {
        let a = FileEntry::synthetic("a", false, 10, None);
        let b = FileEntry::synthetic("b", false, 20, None);
        assert_eq!(compare(&a, &b, SortKey::Size, true, true), Ordering::Less);
        assert_eq!(compare(&a, &b, SortKey::Size, false, true), Ordering::Greater);
    }
}
