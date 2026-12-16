//! Dropping files onto a program or script starts it with those files as its arguments, as dropping onto an .exe in
//! Explorer does (Explorer also takes drops on .bat/.cmd; Yile adds the script types people actually drop onto).

use std::path::Path;

/// Script types Yile hands dropped files to, besides real executables.
#[cfg(windows)]
const RUNNABLE: &[&str] = &["exe", "com", "bat", "cmd", "ps1", "sh", "bash", "lua", "py", "pyw"];
#[cfg(not(windows))]
const SCRIPTS: &[&str] = &["sh", "bash", "lua", "py"];

/// Whether `path` (a file with lower-case extension `ext`) can take a drop.
#[cfg(windows)]
pub fn accepts_drop(_path: &Path, ext: &str) -> bool {
    RUNNABLE.contains(&ext)
}

/// Linux: the usual script types, and executable files that really are programs: a binary (ELF, which AppImages are
/// too) or a script starting with `#!`. The executable bit alone isn't enough: NTFS and FAT drives mount with it set
/// on every file, which made a video look like something to open other videos with.
#[cfg(not(windows))]
pub fn accepts_drop(path: &Path, ext: &str) -> bool {
    use std::{io::Read, os::unix::fs::PermissionsExt};
    if SCRIPTS.contains(&ext) {
        return true;
    }
    if !std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0) {
        return false;
    }
    let mut head = [0u8; 4];
    std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut head)).is_ok() && (head == *b"\x7fELF" || head.starts_with(b"#!"))
}

/// Quotes one argument for a Windows command line (paths can't hold `"`; a dropped link could, so it's escaped).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn quote_arg(s: &str) -> String {
    let s = s.replace('"', "%22");
    // A trailing backslash ("D:\") would escape the closing quote.
    if s.ends_with('\\') {
        format!("\"{s}\\\"")
    } else {
        format!("\"{s}\"")
    }
}

/// Every argument quoted and joined, or an error when Windows couldn't take a command line that long
/// (cmd.exe, which runs .bat/.cmd, allows far less than a program does).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn command_line(args: &[String], ext: &str) -> Result<String, String> {
    let line = args.iter().map(|a| quote_arg(a)).collect::<Vec<_>>().join(" ");
    let limit = if matches!(ext, "bat" | "cmd") { 8000 } else { 32000 };
    if line.encode_utf16().count() > limit {
        return Err(format!("That's too many files to hand to one program at once ({} items). Try fewer at a time.", args.len()));
    }
    Ok(line)
}

#[cfg(all(test, not(windows)))]
mod linux_tests {
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn only_real_programs_take_drops() {
        let dir = std::env::temp_dir().join("yile-launch-test");
        std::fs::create_dir_all(&dir).unwrap();
        let make = |name: &str, bytes: &[u8]| {
            let p = dir.join(name);
            std::fs::write(&p, bytes).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o777)).unwrap();
            p
        };
        assert!(!super::accepts_drop(&make("clip.webm", b"\x1aE\xdf\xa3 video"), "webm"));
        assert!(super::accepts_drop(&make("tool", b"\x7fELF...."), ""));
        assert!(super::accepts_drop(&make("run", b"#!/bin/sh\necho"), ""));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting() {
        assert_eq!(quote_arg(r"C:\a b\c.jpg"), r#""C:\a b\c.jpg""#);
        assert_eq!(quote_arg(r"D:\"), r#""D:\\""#);
        assert_eq!(quote_arg(r#"https://x/?q="y""#), r#""https://x/?q=%22y%22""#);
        assert_eq!(command_line(&["a".into(), "b c".into()], "exe").unwrap(), r#""a" "b c""#);
        let many: Vec<String> = (0..2000).map(|i| format!(r"C:\folder\file{i}.jpg")).collect();
        assert!(command_line(&many, "bat").is_err());
    }
}
