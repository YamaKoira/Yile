//! Links dragged in from a browser: download the file (Windows' own curl.exe does the transfer, so Yile ships no
//! network code), or with Ctrl keep just the link as an internet shortcut.

use crate::files::naming::unique_path;
use std::path::{Path, PathBuf};

/// The file name a URL points at: last path segment, percent-decoded, safe for Windows.
pub fn file_name_from_url(url: &str) -> String {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let path = path.split(['?', '#']).next().unwrap_or("");
    let seg = path.rsplit('/').find(|s| !s.is_empty()).unwrap_or(host.split(['?', '#']).next().unwrap_or("download"));
    let mut bytes = Vec::new();
    let raw = seg.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%' && i + 2 < raw.len() + 0 && i + 2 <= raw.len() - 1 {
            if let Ok(v) = u8::from_str_radix(&seg[i + 1..i + 3], 16) {
                bytes.push(v);
                i += 3;
                continue;
            }
        }
        bytes.push(raw[i]);
        i += 1;
    }
    let decoded = String::from_utf8_lossy(&bytes).into_owned();
    let mut name: String = decoded.chars().map(|c| if "<>:\"/\\|?*".contains(c) || (c as u32) < 32 { '_' } else { c }).collect();
    name = name.trim().trim_end_matches('.').to_owned();
    if name.is_empty() {
        name = "download".into();
    }
    name.chars().take(120).collect()
}

pub fn shortcut_text(url: &str) -> String {
    format!("[InternetShortcut]\r\nURL={url}\r\n")
}

pub fn shortcut_name(url: &str) -> String {
    let n = file_name_from_url(url);
    let stem = Path::new(&n).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or(n);
    format!("{stem}.url")
}

pub fn make_shortcut(url: &str, dir: &Path) -> Result<PathBuf, String> {
    let target = unique_path(dir, &shortcut_name(url), false);
    std::fs::write(&target, shortcut_text(url)).map_err(|e| e.to_string())?;
    Ok(target)
}

/// Blocking; run it on a worker thread.
pub fn download(url: &str, dir: &Path) -> Result<PathBuf, String> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("Only http and https links can be downloaded.".into());
    }
    let target = unique_path(dir, &file_name_from_url(url), false);
    let mut cmd = std::process::Command::new("curl.exe");
    cmd.args(["-L", "--fail", "-sS", "--max-redirs", "10", "--connect-timeout", "20", "-A", "Mozilla/5.0", "-o"]).arg(&target).arg(url);
    cmd.stdin(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd.output().map_err(|e| format!("Couldn't run curl.exe (needs Windows 10 or newer): {e}"))?;
    if out.status.success() && target.exists() {
        Ok(target)
    } else {
        let _ = std::fs::remove_file(&target);
        let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        Err(if err.is_empty() { "The download failed.".into() } else { err })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_from_urls() {
        assert_eq!(file_name_from_url("https://x.org/a/b/cat%20pic.jpg?w=3#top"), "cat pic.jpg");
        assert_eq!(file_name_from_url("http://cdn.example.com/video.webm"), "video.webm");
        assert_eq!(file_name_from_url("https://example.com/"), "example.com");
        assert_eq!(file_name_from_url("https://x.org/a:b*c.txt"), "a_b_c.txt");
    }

    #[test]
    fn shortcut_files() {
        assert_eq!(shortcut_name("https://x.org/dir/page.html?q=1"), "page.url");
        assert!(shortcut_text("https://x.org").contains("URL=https://x.org"));
    }
}
