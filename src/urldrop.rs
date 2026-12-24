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
        // Two hex digits after '%' (checked as bytes: a link can also hold raw "%€", which isn't an escape).
        if raw[i] == b'%' && i + 2 < raw.len() {
            if let (Some(hi), Some(lo)) = ((raw[i + 1] as char).to_digit(16), (raw[i + 2] as char).to_digit(16)) {
                bytes.push((hi * 16 + lo) as u8);
                i += 3;
                continue;
            }
        }
        bytes.push(raw[i]);
        i += 1;
    }
    let decoded = String::from_utf8_lossy(&bytes).into_owned();
    let name = safe_name(&decoded);
    if name.is_empty() {
        return "download".into();
    }
    name.chars().take(120).collect()
}

/// A name with the characters Windows doesn't allow replaced, and no trailing dots or spaces.
pub fn safe_name(name: &str) -> String {
    let name: String = name.chars().map(|c| if "<>:\"/\\|?*".contains(c) || (c as u32) < 32 { '_' } else { c }).collect();
    name.trim().trim_end_matches('.').to_owned()
}

/// The page a browser drag came from: the "SourceURL:" line in the header of its "HTML Format" data.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn source_url_from_cf_html(text: &str) -> Option<String> {
    text.lines()
        .take_while(|l| !l.trim_start().starts_with('<'))
        .find_map(|l| l.strip_prefix("SourceURL:"))
        .map(|u| u.trim().to_owned())
        .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
}

/// The referrer sent with a download: the page it was dragged from, or else the site's own front page (many image
/// hosts refuse requests that don't seem to come from their site).
pub fn referer_for(url: &str, page: Option<&str>) -> String {
    if let Some(p) = page {
        return p.to_owned();
    }
    let (scheme, rest) = url.split_once("://").unwrap_or(("https", url));
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    format!("{scheme}://{host}/")
}

/// The file extension a server's Content-Type stands for (for links without one in their name).
fn extension_for(content_type: &str) -> Option<&'static str> {
    let t = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    Some(match t.as_str() {
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/avif" => "avif",
        "image/bmp" => "bmp",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "audio/mpeg" => "mp3",
        "application/pdf" => "pdf",
        "application/zip" => "zip",
        _ => return None,
    })
}

/// The server sent a web page although the link's name says it's something else (a picture, a video...): the site
/// only gives the file to its own pages, or shows a check first. Saving that page under the picture's name is what
/// made "broken" files.
pub fn got_page_instead(name: &str, content_type: &str) -> bool {
    let t = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    let ext = Path::new(name).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    t == "text/html" && !ext.is_empty() && !matches!(ext.as_str(), "html" | "htm" | "php" | "asp" | "aspx" | "jsp")
}

/// What a browser says it is: some sites turn away anything that doesn't look like one.
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:133.0) Gecko/20100101 Firefox/133.0";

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

/// Takes a free name for `name` in `dir` by making the (still empty) file: two pictures called "image.jpg" dropped one
/// right after the other would otherwise both be downloaded into the same file.
fn claim(dir: &Path, name: &str) -> Result<PathBuf, String> {
    for _ in 0..100 {
        let p = unique_path(dir, name, false);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&p) {
            Ok(_) => return Ok(p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("couldn't find a free name for it".into())
}

/// Blocking; run it on a worker thread. `page` is where the link was dragged from (sent as the referrer).
pub fn download(url: &str, dir: &Path, page: Option<&str>) -> Result<PathBuf, String> {
    download_with(url, dir, page, None)
}

/// [`download`], reporting bytes so far into `progress` (its `done`; the size isn't known beforehand) and stopping
/// when it's cancelled.
pub fn download_with(url: &str, dir: &Path, page: Option<&str>, progress: Option<&crate::progress::Progress>) -> Result<PathBuf, String> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("Only http and https links can be downloaded.".into());
    }
    let name = file_name_from_url(url);
    let target = claim(dir, &name)?;
    // First as a browser coming from the page; if the site refuses (403), once more under Yile's own name: bot
    // protection often turns away a program claiming to be a browser but lets an honestly named one through.
    let referer = referer_for(url, page);
    let honest = format!("Yile/{} (file manager)", env!("CARGO_PKG_VERSION"));
    if let Some(p) = progress {
        p.set_current(&name);
        p.set_phase(crate::progress::phase::RUNNING);
    }
    let mut result = fetch(url, &target, USER_AGENT, Some(&referer), progress);
    if matches!(&result, Err(e) if refused(e)) {
        result = fetch(url, &target, &honest, None, progress);
    }
    let content_type = match result {
        Ok(t) => t,
        Err(e) => {
            let _ = std::fs::remove_file(&target);
            return Err(if refused(&e) {
                "the site refused to give the file to anything but the browser (403). Drag the picture itself, or for a video, open it in its own tab and use the browser's Save Video As.".into()
            } else if e.is_empty() {
                "The download failed.".into()
            } else {
                e
            });
        }
    };
    if got_page_instead(&name, &content_type) {
        let _ = std::fs::remove_file(&target);
        return Err("the site sent a web page instead of the file (it only gives it to the browser). Drag the picture itself into Yile instead of its link.".into());
    }
    // A link without an extension: name the file after what arrived ("download" + image/png = download.png).
    if Path::new(&name).extension().is_none() {
        if let Some(ext) = extension_for(&content_type) {
            let named = unique_path(dir, &format!("{name}.{ext}"), false);
            if std::fs::rename(&target, &named).is_ok() {
                return Ok(named);
            }
        }
    }
    Ok(target)
}

/// curl's error for "403 Forbidden" (with --fail): `curl: (22) The requested URL returned error: 403`.
pub fn refused(err: &str) -> bool {
    err.contains("(22)") && err.contains("403")
}

/// Windows' own curl.exe, by its full path: looked up by name, Windows would try Yile's own folder first (one you
/// can write to), so a curl.exe put there would run instead.
fn curl_program() -> std::path::PathBuf {
    if cfg!(windows) {
        let root = std::env::var_os("SystemRoot").map(std::path::PathBuf::from).unwrap_or_else(|| r"C:\Windows".into());
        let own = root.join("System32").join("curl.exe");
        if own.is_file() {
            return own;
        }
        return "curl.exe".into();
    }
    "curl".into()
}

fn no_curl(e: std::io::Error) -> String {
    if cfg!(windows) { format!("Couldn't run curl.exe (needs Windows 10 or newer): {e}") } else { format!("Couldn't run curl ({e}). Install it.") }
}

/// One curl run into `target`. Ok = the Content-Type of what arrived; Err = curl's message.
fn fetch(url: &str, target: &Path, agent: &str, referer: Option<&str>, progress: Option<&crate::progress::Progress>) -> Result<String, String> {
    let mut cmd = std::process::Command::new(curl_program());
    // --globoff: [ ] and { } in a link are part of it, not curl's own "download 1 to 10" notation.
    cmd.args(["-L", "--fail", "-sS", "--globoff", "--max-redirs", "10", "--connect-timeout", "20", "-A", agent]);
    if let Some(r) = referer {
        cmd.arg("-e").arg(r);
    }
    // Print the type of what arrived, to tell a file from a web page sent in its place.
    cmd.args(["-w", "%{content_type}", "-o"]).arg(target).arg(url);
    cmd.stdin(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = match progress {
        None => cmd.output().map_err(|e| no_curl(e))?,
        Some(p) => {
            // Watched: the growing file's size is the progress; Cancel stops curl.
            cmd.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
            let mut child = cmd.spawn().map_err(|e| no_curl(e))?;
            loop {
                if p.cancelled() {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = std::fs::remove_file(target);
                    return Err("cancelled".into());
                }
                if let Ok(md) = std::fs::metadata(target) {
                    p.done.store(md.len(), std::sync::atomic::Ordering::Relaxed);
                }
                match child.try_wait() {
                    Ok(Some(_)) => {
                        if let Ok(md) = std::fs::metadata(target) {
                            p.done.store(md.len(), std::sync::atomic::Ordering::Relaxed);
                        }
                        break;
                    }
                    Ok(None) => std::thread::sleep(std::time::Duration::from_millis(150)),
                    Err(e) => return Err(e.to_string()),
                }
            }
            child.wait_with_output().map_err(|e| e.to_string())?
        }
    };
    if out.status.success() && target.exists() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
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
        // A '%' that isn't an escape, right before a character of several bytes, used to crash Yile.
        assert_eq!(file_name_from_url("https://x.org/a%€b.jpg"), "a%€b.jpg");
        assert_eq!(file_name_from_url("https://x.org/%E2%82%AC%2"), "€%2");
        assert_eq!(file_name_from_url("https://x.org/caf%C3%A9.png"), "café.png");
    }

    #[test]
    fn a_web_page_in_place_of_a_picture_is_caught() {
        assert!(got_page_instead("71e39a.jpg", "text/html; charset=UTF-8"));
        assert!(!got_page_instead("71e39a.jpg", "image/jpeg"));
        assert!(!got_page_instead("index.php", "text/html"));
        assert!(!got_page_instead("download", "text/html"), "no extension: nothing to contradict");
        assert_eq!(extension_for("image/png"), Some("png"));
        assert_eq!(extension_for("text/html"), None);
    }

    #[test]
    fn the_referrer_is_the_page_or_the_site() {
        let html = "Version:0.9\r\nStartHTML:000000189\r\nEndHTML:000000500\r\nSourceURL:https://gelbooru.com/index.php?page=post&s=view&id=1\r\n<html><body>SourceURL:https://evil.test/</body></html>";
        assert_eq!(source_url_from_cf_html(html).as_deref(), Some("https://gelbooru.com/index.php?page=post&s=view&id=1"));
        assert_eq!(source_url_from_cf_html("Version:0.9\r\n<html>"), None);
        assert_eq!(referer_for("https://img4.gelbooru.com/images/71/e3/x.jpg", None), "https://img4.gelbooru.com/");
        assert_eq!(referer_for("https://img4.gelbooru.com/x.jpg", Some("https://gelbooru.com/p")), "https://gelbooru.com/p");
    }

    /// A tiny local server that refuses anything calling itself Firefox and serves a picture to anyone else.
    #[test]
    fn a_refused_download_is_tried_again_under_yiles_own_name() {
        use std::io::{Read, Write};
        for v in ["http_proxy", "HTTP_PROXY", "https_proxy", "HTTPS_PROXY", "all_proxy", "ALL_PROXY"] {
            std::env::remove_var(v);
        }
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let mut agents = Vec::new();
            for _ in 0..2 {
                let (mut s, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap();
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let agent = req.lines().find_map(|l| l.strip_prefix("User-Agent: ")).unwrap_or("").to_string();
                let reply = if agent.contains("Firefox") {
                    "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
                } else {
                    "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: 4\r\nConnection: close\r\n\r\nPNG!".to_string()
                };
                s.write_all(reply.as_bytes()).unwrap();
                agents.push(agent);
            }
            agents
        });
        let dir = std::env::temp_dir().join(format!("yile-urldrop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let got = download(&format!("http://127.0.0.1:{port}/pic.png"), &dir, None).unwrap();
        assert_eq!(std::fs::read(&got).unwrap(), b"PNG!");
        let agents = server.join().unwrap();
        assert!(agents[0].contains("Firefox") && agents[1].starts_with("Yile/"), "{agents:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_watched_download_reports_its_bytes() {
        use std::io::{Read, Write};
        for v in ["http_proxy", "HTTP_PROXY", "https_proxy", "HTTPS_PROXY", "all_proxy", "ALL_PROXY"] {
            std::env::remove_var(v);
        }
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf).unwrap();
            s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: 5\r\nConnection: close\r\n\r\nPNG!!").unwrap();
        });
        let dir = std::env::temp_dir().join(format!("yile-urldrop-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = crate::progress::Progress::default();
        let got = download_with(&format!("http://127.0.0.1:{port}/w.png"), &dir, None, Some(&p)).unwrap();
        server.join().unwrap();
        assert_eq!(std::fs::read(&got).unwrap(), b"PNG!!");
        assert_eq!(p.done.load(std::sync::atomic::Ordering::Relaxed), 5);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_downloads_of_one_name_get_two_files() {
        let dir = std::env::temp_dir().join(format!("yile-urldrop-claim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (claim(&dir, "image.jpg").unwrap(), claim(&dir, "image.jpg").unwrap());
        assert_eq!((a, b), (dir.join("image.jpg"), dir.join("image (2).jpg")));
        // A failed one leaves nothing behind.
        assert!(download("http://127.0.0.1:9/image[1].jpg", &dir, None).is_err());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_refusal_is_recognised() {
        assert!(refused("curl: (22) The requested URL returned error: 403"));
        assert!(!refused("curl: (22) The requested URL returned error: 404"));
        assert!(!refused("curl: (6) Could not resolve host: x"));
    }

    #[test]
    fn shortcut_files() {
        assert_eq!(shortcut_name("https://x.org/dir/page.html?q=1"), "page.url");
        assert!(shortcut_text("https://x.org").contains("URL=https://x.org"));
    }
}
