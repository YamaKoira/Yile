use std::path::{Path, PathBuf};

const RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2",
    "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Windows file name rules, applied everywhere so a rename can never produce something Explorer can't open.
pub fn validate_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("The name can't be empty.".into());
    }
    if name == "." || name == ".." {
        return Err("That name isn't allowed.".into());
    }
    if let Some(c) = name.chars().find(|c| "<>:\"/\\|?*".contains(*c) || (*c as u32) < 32) {
        return Err(format!("A name can't contain the character {c:?}."));
    }
    if name.ends_with(' ') || name.ends_with('.') {
        return Err("A name can't end with a space or a dot.".into());
    }
    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    if RESERVED.contains(&stem.as_str()) {
        return Err(format!("\"{stem}\" is a reserved name on Windows."));
    }
    if too_long(name) {
        return Err("That name is too long (255 characters at most).".into());
    }
    Ok(())
}

/// Longer than a file name can be: 255 UTF-16 units on Windows' filesystems, 255 bytes on Linux'.
pub fn too_long(name: &str) -> bool {
    name.encode_utf16().count() > 255 || (cfg!(unix) && name.len() > 255)
}

/// A path as the disk compares it: without case on Windows.
pub fn fold(p: &Path) -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(p.to_string_lossy().to_lowercase())
    } else {
        p.to_path_buf()
    }
}

/// Whether two paths are one and the same folder, however they're spelled ("H:\\Pics" and "h:\\pics", or through a
/// link).
pub fn same_dir(a: &Path, b: &Path) -> bool {
    if fold(a) == fold(b) {
        return true;
    }
    matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

/// `a` and `b` name the same entry of a folder: only the upper / lower case differs, and the disk doesn't tell those
/// apart. (On Linux "Photo.jpg" and "photo.jpg" are usually two files; on an exFAT or NTFS drive they're one.)
pub fn same_entry(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    if a.to_string_lossy().to_lowercase() != b.to_string_lossy().to_lowercase() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        matches!((std::fs::symlink_metadata(a), std::fs::symlink_metadata(b)), (Ok(a), Ok(b)) if (a.dev(), a.ino()) == (b.dev(), b.ino()))
    }
    #[cfg(not(unix))]
    true
}

/// Renaming `from` to `to` would land on something else that's already there (a rename silently replaces it).
pub fn name_taken(from: &Path, to: &Path) -> bool {
    std::fs::symlink_metadata(to).is_ok() && !same_entry(from, to)
}

/// Number of characters of `name` before the extension (what a rename should pre-select).
pub fn stem_len(name: &str, is_dir: bool) -> usize {
    if is_dir {
        return name.chars().count();
    }
    match name.rfind('.') {
        Some(i) if i > 0 => name[..i].chars().count(),
        _ => name.chars().count(),
    }
}

/// `name`, or `name (2)`, `name (3)`... whichever doesn't exist yet in `dir`.
pub fn unique_path(dir: &Path, name: &str, is_dir: bool) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() && std::fs::symlink_metadata(&first).is_err() {
        return first;
    }
    let (stem, ext) = if is_dir {
        (name.to_owned(), String::new())
    } else {
        match name.rfind('.') {
            Some(i) if i > 0 => (name[..i].to_owned(), name[i..].to_owned()),
            _ => (name.to_owned(), String::new()),
        }
    };
    let mut n = 2;
    loop {
        let candidate = dir.join(format!("{stem} ({n}){ext}"));
        if std::fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
        n += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates() {
        assert!(validate_name("ok.txt").is_ok());
        assert!(validate_name("a:b").is_err());
        assert!(validate_name("nul.txt").is_err());
        assert!(validate_name("trailing.").is_err());
        assert!(validate_name("").is_err());
    }

    #[test]
    fn only_a_real_other_item_takes_a_name() {
        let d = std::env::temp_dir().join(format!("yile-taken-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("äiti.txt"), b"1").unwrap();
        assert!(!name_taken(&d.join("äiti.txt"), &d.join("Äiti.txt")), "only the case changes");
        assert!(!name_taken(&d.join("äiti.txt"), &d.join("new.txt")));
        std::fs::write(d.join("new.txt"), b"2").unwrap();
        assert!(name_taken(&d.join("äiti.txt"), &d.join("new.txt")));
        // Where case makes two different files (Linux), the other one counts as taken.
        std::fs::write(d.join("Äiti.txt"), b"3").unwrap();
        let two = std::fs::read(d.join("äiti.txt")).unwrap() != std::fs::read(d.join("Äiti.txt")).unwrap();
        assert_eq!(name_taken(&d.join("äiti.txt"), &d.join("Äiti.txt")), two);
        assert!(same_dir(&d, &d.join(".")));
        assert!(validate_name(&"x".repeat(256)).is_err() && validate_name(&"x".repeat(255)).is_ok());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn stems() {
        assert_eq!(stem_len("photo.jpg", false), 5);
        assert_eq!(stem_len(".gitignore", false), 10);
        assert_eq!(stem_len("v1.2", true), 4);
        assert_eq!(stem_len("archive.tar.gz", false), 11);
    }

    #[test]
    fn uniques() {
        let dir = std::env::temp_dir().join(format!("yile-naming-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), b"x").unwrap();
        assert_eq!(unique_path(&dir, "a.txt", false), dir.join("a (2).txt"));
        assert_eq!(unique_path(&dir, "b.txt", false), dir.join("b.txt"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
