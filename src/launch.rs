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

/// Linux: anything with the executable bit (binaries, AppImages, scripts with a #!), and the usual script types.
#[cfg(not(windows))]
pub fn accepts_drop(path: &Path, ext: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    SCRIPTS.contains(&ext) || std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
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
