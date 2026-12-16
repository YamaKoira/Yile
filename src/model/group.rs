use super::{entry::FileEntry, view::GroupBy};
use chrono::{Datelike, Local, NaiveDate};
use std::time::SystemTime;

pub struct DateCtx {
    pub today: NaiveDate,
}

impl DateCtx {
    pub fn now() -> Self {
        Self { today: Local::now().date_naive() }
    }
}

pub fn date_bucket(modified: Option<SystemTime>, today: NaiveDate) -> (i64, &'static str) {
    let Some(m) = modified else { return (8, "Unknown") };
    let d = chrono::DateTime::<Local>::from(m).date_naive();
    if d >= today {
        return (0, "Today");
    }
    if Some(d) == today.pred_opt() {
        return (1, "Yesterday");
    }
    let week_start = today - chrono::Duration::days(today.weekday().num_days_from_monday() as i64);
    if d >= week_start {
        return (2, "Earlier this week");
    }
    if d >= week_start - chrono::Duration::days(7) {
        return (3, "Last week");
    }
    if d.year() == today.year() && d.month() == today.month() {
        return (4, "Earlier this month");
    }
    if d.year() == today.year() {
        return (5, "Earlier this year");
    }
    if d.year() == today.year() - 1 {
        return (6, "Last year");
    }
    (7, "Older")
}

pub fn size_bucket(size: u64) -> (i64, &'static str) {
    match size {
        0 => (1, "Empty"),
        1..=16_383 => (2, "Tiny (under 16 KiB)"),
        16_384..=1_048_575 => (3, "Small (under 1 MiB)"),
        1_048_576..=134_217_727 => (4, "Medium (under 128 MiB)"),
        134_217_728..=1_073_741_823 => (5, "Large (under 1 GiB)"),
        _ => (6, "Huge (1 GiB and up)"),
    }
}

pub fn media_bucket(kind: crate::ui::fileicon::Kind) -> (i64, String) {
    use crate::ui::fileicon::Kind::*;
    let (r, l) = match kind {
        Folder => (0, "Folders"),
        Image => (1, "Images"),
        Video => (3, "Videos"),
        Audio => (4, "Audio"),
        Document | Sheet | Slides | Pdf | Text => (5, "Documents"),
        Archive => (6, "Archives"),
        Code => (7, "Code"),
        Exe => (8, "Programs"),
        Disk | Font | Other => (11, "Other"),
    };
    (r, l.to_owned())
}

/// "Group by media type" for one entry: animated GIF / PNG / WebP get their own group next to Images, and
/// Photoshop files (an image icon, but not pictures to look at) go with Other.
fn media_key(e: &FileEntry) -> (i64, String) {
    use crate::ui::fileicon::{kind_of, Kind};
    if !e.is_dir {
        // Programs on their own: an .exe is easy to find, not lost among a program's .dll files.
        match e.ext.as_str() {
            "lnk" | "bat" | "cmd" | "ps1" | "vbs" | "desktop" | "sh" => return (9, "Shortcuts & scripts".to_owned()),
            "dll" | "sys" | "ocx" | "drv" | "cpl" | "ax" | "pyd" | "so" | "dylib" | "efi" | "mui" => return (10, "Libraries".to_owned()),
            _ => {}
        }
    }
    let kind = kind_of(&e.ext, e.is_dir);
    if kind == Kind::Image {
        if matches!(e.ext.as_str(), "psd" | "psb") {
            return media_bucket(Kind::Other);
        }
        if crate::animated::is_animated(&e.path, &e.ext, e.size, e.modified) {
            return (2, "Animated images".to_owned());
        }
    }
    media_bucket(kind)
}

pub fn name_bucket(name: &str) -> (i64, String) {
    match name.chars().next() {
        None => (0, "#".into()),
        Some(c) if c.is_ascii_digit() => (1, "0-9".into()),
        Some(c) if c.is_alphabetic() => {
            let u: String = c.to_uppercase().collect();
            (2 + u.chars().next().map(|x| x as i64).unwrap_or(0), u)
        }
        Some(_) => (0, "#".into()),
    }
}

/// Returns `(rank, label)`; groups are ordered by rank, then label.
pub fn group_key(e: &FileEntry, by: GroupBy, d: &DateCtx) -> (i64, String) {
    match by {
        GroupBy::None => (0, String::new()),
        GroupBy::Name => name_bucket(&e.name),
        GroupBy::Type => {
            if e.is_dir {
                (0, "Folders".into())
            } else {
                (1, crate::platform::type_name(&e.ext, false))
            }
        }
        GroupBy::Size => {
            if e.is_dir {
                (0, "Folders".into())
            } else {
                let (r, l) = size_bucket(e.size);
                (r, l.into())
            }
        }
        GroupBy::Modified => {
            let (r, l) = date_bucket(e.modified, d.today);
            (r, l.into())
        }
        GroupBy::MediaType => media_key(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_groups() {
        assert_eq!(name_bucket("apple").1, "A");
        assert_eq!(name_bucket("Ärtsoppa").1, "Ä");
        assert_eq!(name_bucket("7zip").1, "0-9");
        assert_eq!(name_bucket("_x").1, "#");
        assert!(name_bucket("a").0 < name_bucket("b").0);
    }

    #[test]
    fn size_groups() {
        assert_eq!(size_bucket(0).1, "Empty");
        assert_eq!(size_bucket(5_000_000).1, "Medium (under 128 MiB)");
        assert!(size_bucket(10).0 < size_bucket(10_000_000_000).0);
    }

    #[test]
    fn date_groups() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 5).unwrap();
        assert_eq!(date_bucket(None, today).1, "Unknown");
        assert_eq!(date_bucket(Some(SystemTime::UNIX_EPOCH), today).1, "Older");
    }
}
