//! yarn-host: the small helper the Yarn add-on talks to (Firefox "native messaging").
//!
//! Firefox starts it for every message and it answers one JSON reply per JSON message on stdin/stdout. It can:
//!   ping            version, and where Yile is
//!   open  {path}    open a downloaded file with its usual program
//!   show  {path}    show it in Yile, selected and scrolled to (`yile --tab <file>`); Explorer if Yile is missing
//!   icons {paths}   the file's own picture for the list: .exe icons, image and video thumbnails (Windows Shell)
//!   downloads_page  Firefox's own "Show all downloads" page (add-ons may not open about:downloads themselves)
//!
//! Only the Yarn add-on can start it: Firefox checks allowed_extensions in yarn_host.json (written by install.bat).

use serde_json::{json, Value};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The add-on that may start us. yarn-dev.bat builds with YARN_EXT_ID set, so the test copy (dist-dev) answers to
/// the test add-on and the real one to the real add-on.
const EXTENSION_ID: &str = match option_env!("YARN_EXT_ID") {
    Some(id) if !id.is_empty() => id,
    _ => "yarn@yile-yamakoira",
};
const DEV_BUILD: bool = match option_env!("YARN_EXT_ID") {
    Some(id) => !id.is_empty(),
    None => false,
};
const VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == EXTENSION_ID) {
        run();
    } else if args.iter().any(|a| a == "--version" || a == "-V" || a == "version") {
        println!("yarn-host {VERSION} ({})", if DEV_BUILD { format!("dev build, answers to {EXTENSION_ID}") } else { "release".into() });
    } else {
        println!("yarn-host {VERSION}: the helper of the Yarn add-on for Firefox. Firefox starts it; there's nothing to do here.");
    }
}

fn run() {
    let mut stdin = io::stdin().lock();
    let mut stdout = io::stdout().lock();
    loop {
        // Each message: 4-byte length (native byte order) + JSON.
        let mut len = [0u8; 4];
        if stdin.read_exact(&mut len).is_err() {
            break;
        }
        let len = u32::from_ne_bytes(len) as usize;
        // Yarn's messages are a few KB: anything huge isn't one.
        if len > 16 << 20 {
            break;
        }
        let mut msg = vec![0u8; len];
        if stdin.read_exact(&mut msg).is_err() {
            break;
        }
        let reply = match serde_json::from_slice::<Value>(&msg) {
            Ok(v) => handle(&v),
            Err(e) => json!({"ok": false, "error": format!("bad message: {e}")}),
        };
        let bytes = serde_json::to_vec(&reply).unwrap_or_default();
        let _ = stdout.write_all(&(bytes.len() as u32).to_ne_bytes());
        let _ = stdout.write_all(&bytes);
        let _ = stdout.flush();
    }
}

fn handle(msg: &Value) -> Value {
    let path = msg["path"].as_str().map(PathBuf::from);
    let done = |r: io::Result<()>| match r {
        Ok(()) => json!({"ok": true}),
        Err(e) => json!({"ok": false, "error": e.to_string()}),
    };
    match msg["type"].as_str() {
        Some("ping") => json!({"ok": true, "version": VERSION, "dev": DEV_BUILD, "yile": find_yile().map(|p| p.to_string_lossy().into_owned())}),
        Some("open") => match path.filter(|p| p.is_absolute() && p.exists()) {
            Some(p) => done(open(&p)),
            None => json!({"ok": false, "error": "The file isn't there anymore."}),
        },
        Some("show") => match path.filter(|p| p.is_absolute()) {
            Some(p) => match find_yile() {
                Some(yile) => done(show_in_yile(&yile, &p)),
                None => done(reveal(&p)),
            },
            None => json!({"ok": false, "error": "no path"}),
        },
        Some("icons") => {
            let size = msg["size"].as_u64().unwrap_or(64).clamp(16, 256) as u32;
            let mut icons = serde_json::Map::new();
            for p in msg["paths"].as_array().into_iter().flatten().filter_map(|v| v.as_str()).take(30) {
                let path = Path::new(p);
                if path.is_absolute() && path.is_file() {
                    if let Some(url) = icon::picture(path, size).and_then(|img| png_data_url(&img)) {
                        icons.insert(p.to_owned(), Value::String(url));
                    }
                }
            }
            json!({"ok": true, "icons": icons})
        }
        Some("downloads_page") => {
            let mut cmd = Command::new(browser_exe());
            cmd.args(["-new-tab", "about:downloads"]);
            done(launch(cmd))
        }
        _ => json!({"ok": false, "error": "unknown message"}),
    }
}

// ---- starting programs -----------------------------------------------------------------------------------------

/// Starts a program so that it outlives us: Firefox runs native hosts in a Windows "job" that can take down what
/// they started, so break away from it (as Reynard does). Waits a moment for helpers like explorer.exe to hand the
/// request over and exit.
#[allow(unused_mut)]
fn launch(mut cmd: Command) -> io::Result<()> {
    #[cfg(windows)]
    let mut child = {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        // We were just started by Firefox (the program you're in), so we may pass on the right to come to the front.
        win::allow_foreground();
        cmd.creation_flags(DETACHED_PROCESS | CREATE_BREAKAWAY_FROM_JOB);
        match cmd.spawn() {
            Ok(c) => c,
            Err(_) => {
                cmd.creation_flags(DETACHED_PROCESS);
                cmd.spawn()?
            }
        }
    };
    #[cfg(not(windows))]
    let mut child = {
        use std::process::Stdio;
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        cmd.spawn()?
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while std::time::Instant::now() < deadline {
        match child.try_wait() {
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(50)),
            _ => break,
        }
    }
    Ok(())
}

/// `yile --tab <file>`: the running Yile opens its folder in a new tab with the file selected (or a new window).
fn show_in_yile(yile: &Path, path: &Path) -> io::Result<()> {
    let mut cmd = Command::new(yile);
    cmd.arg("--tab").arg(path);
    launch(cmd)
}

#[cfg(windows)]
fn open(path: &Path) -> io::Result<()> {
    use std::os::windows::process::CommandExt;
    // Explorer opens a file with whatever program it's associated with. Always in quotes: Explorer splits its command
    // line at commas too, so "a,b.jpg" without them opens the Documents folder instead.
    let mut cmd = Command::new("explorer.exe");
    cmd.raw_arg(format!("\"{}\"", path.display()));
    launch(cmd)
}

#[cfg(windows)]
fn reveal(path: &Path) -> io::Result<()> {
    use std::os::windows::process::CommandExt;
    let mut cmd = Command::new("explorer.exe");
    cmd.raw_arg(format!("/select,\"{}\"", path.display()));
    launch(cmd)
}

#[cfg(not(windows))]
fn open(path: &Path) -> io::Result<()> {
    let mut cmd = Command::new("xdg-open");
    cmd.arg(path);
    launch(cmd)
}

#[cfg(not(windows))]
fn reveal(path: &Path) -> io::Result<()> {
    let mut cmd = Command::new("xdg-open");
    cmd.arg(path.parent().unwrap_or(path));
    launch(cmd)
}

/// yile(.exe): next to yarn-host first (the normal install), then where Yile's installer registered it, then PATH.
fn find_yile() -> Option<PathBuf> {
    let name = if cfg!(windows) { "yile.exe" } else { "yile" };
    if let Some(p) = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join(name))).filter(|p| p.is_file()) {
        return Some(p);
    }
    #[cfg(windows)]
    {
        if let Some(p) = win::app_path("yile.exe").filter(|p| p.is_file()) {
            return Some(p);
        }
        if let Some(p) = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Programs").join("Yile").join(name)).filter(|p| p.is_file()) {
            return Some(p);
        }
        if let Some(p) = std::env::var_os("ProgramFiles").map(|pf| PathBuf::from(pf).join("Yile").join(name)).filter(|p| p.is_file()) {
            return Some(p);
        }
    }
    #[cfg(not(windows))]
    {
        if let Some(p) = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/bin/yile")).filter(|p| p.is_file()) {
            return Some(p);
        }
    }
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(name)).find(|p| p.is_file())
}

/// The browser that started us (so Developer Edition opens its own downloads page), else plain "firefox".
fn browser_exe() -> PathBuf {
    #[cfg(windows)]
    let parent = win::parent_exe();
    #[cfg(target_os = "linux")]
    let parent = std::fs::read_to_string("/proc/self/stat")
        .ok()
        .and_then(|s| s.rsplit_once(')').and_then(|(_, rest)| rest.split_whitespace().nth(1).map(str::to_owned)))
        .and_then(|ppid| std::fs::read_link(format!("/proc/{ppid}/exe")).ok());
    #[cfg(not(any(windows, target_os = "linux")))]
    let parent: Option<PathBuf> = None;
    parent.unwrap_or_else(|| PathBuf::from(if cfg!(windows) { "firefox.exe" } else { "firefox" }))
}

// ---- pictures ----------------------------------------------------------------------------------------------------

fn png_data_url(img: &image::RgbaImage) -> Option<String> {
    let mut bytes = Vec::new();
    img.write_to(&mut io::Cursor::new(&mut bytes), image::ImageFormat::Png).ok()?;
    Some(format!("data:image/png;base64,{}", base64(&bytes)))
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

/// The size a `w` x `h` picture gets when it is shrunk to fit inside `px` x `px`, keeping its shape.
/// None = it already fits.
#[cfg_attr(not(windows), allow(dead_code))]
fn fit_within(w: u32, h: u32, px: u32) -> Option<(u32, u32)> {
    if w <= px && h <= px {
        return None;
    }
    let scale = px as f64 / w.max(h) as f64;
    let side = |n: u32| ((n as f64 * scale).round() as u32).clamp(1, px);
    Some((side(w), side(h)))
}

#[cfg(windows)]
mod icon {
    use std::ffi::c_void;
    use std::path::Path;
    use windows::core::{Interface, HSTRING};
    use windows::Win32::{
        Foundation::SIZE,
        Graphics::Gdi::{DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HGDIOBJ},
        System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED},
        UI::Shell::{IShellItem, IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK},
    };

    /// What Explorer would show for the file: a thumbnail for pictures and videos, the program's own icon for an .exe.
    /// (The same Shell call as Yile's thumbnails.)
    pub fn picture(path: &Path, px: u32) -> Option<image::RgbaImage> {
        unsafe {
            let inited = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            let out = shell_image(path, px);
            if inited {
                CoUninitialize();
            }
            let img = out?;
            // The Shell may hand back a bigger picture than asked for: shrink it to fit, keeping its shape
            // (a 16:9 video stays 16:9 instead of being squashed square).
            Some(match super::fit_within(img.width(), img.height(), px) {
                Some((w, h)) => image::imageops::thumbnail(&img, w, h),
                None => img,
            })
        }
    }

    unsafe fn shell_image(path: &Path, px: u32) -> Option<image::RgbaImage> {
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path.to_string_lossy().as_ref()), None).ok()?;
        let factory: IShellItemImageFactory = item.cast().ok()?;
        let hbm = factory.GetImage(SIZE { cx: px as i32, cy: px as i32 }, SIIGBF_BIGGERSIZEOK).ok()?;
        let mut bmp = BITMAP::default();
        GetObjectW(HGDIOBJ(hbm.0), std::mem::size_of::<BITMAP>() as i32, Some(&mut bmp as *mut BITMAP as *mut c_void));
        let (w, h) = (bmp.bmWidth, bmp.bmHeight);
        if w <= 0 || h <= 0 {
            let _ = DeleteObject(HGDIOBJ(hbm.0));
            return None;
        }
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() },
            ..Default::default()
        };
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let dc = GetDC(None);
        let lines = GetDIBits(dc, hbm, 0, h as u32, Some(buf.as_mut_ptr() as *mut c_void), &mut bi, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        let _ = DeleteObject(HGDIOBJ(hbm.0));
        if lines == 0 {
            return None;
        }
        let has_alpha = buf.chunks_exact(4).any(|p| p[3] != 0);
        for p in buf.chunks_exact_mut(4) {
            let (b, g, r, a) = (p[0], p[1], p[2], if has_alpha { p[3] } else { 255 });
            let un = |c: u8| if a > 0 && a < 255 { ((c as u32 * 255) / a as u32).min(255) as u8 } else { c };
            p[0] = un(r);
            p[1] = un(g);
            p[2] = un(b);
            p[3] = a;
        }
        image::RgbaImage::from_raw(w as u32, h as u32, buf)
    }
}

#[cfg(not(windows))]
mod icon {
    use std::path::Path;

    /// Linux: thumbnails for pictures (other files keep Firefox's own icon for their type).
    pub fn picture(path: &Path, px: u32) -> Option<image::RgbaImage> {
        let ext = path.extension()?.to_string_lossy().to_lowercase();
        if !matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp" | "ico") || std::fs::metadata(path).ok()?.len() > 60 * 1024 * 1024 {
            return None;
        }
        Some(image::open(path).ok()?.thumbnail(px, px).to_rgba8())
    }
}

// ---- Windows bits ------------------------------------------------------------------------------------------------

#[cfg(windows)]
mod win {
    use std::path::PathBuf;

    const HKEY_CURRENT_USER: isize = 0x8000_0001u32 as i32 as isize;
    const HKEY_LOCAL_MACHINE: isize = 0x8000_0002u32 as i32 as isize;
    const RRF_RT_REG_SZ: u32 = 0x0000_0002;
    const ASFW_ANY: u32 = u32::MAX;
    const TH32CS_SNAPPROCESS: u32 = 0x2;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

    #[repr(C)]
    #[allow(non_snake_case)]
    struct ProcessEntry32W {
        dwSize: u32,
        cntUsage: u32,
        th32ProcessID: u32,
        th32DefaultHeapID: usize,
        th32ModuleID: u32,
        cntThreads: u32,
        th32ParentProcessID: u32,
        pcPriClassBase: i32,
        dwFlags: u32,
        szExeFile: [u16; 260],
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn RegGetValueW(key: isize, sub_key: *const u16, value: *const u16, flags: u32, kind: *mut u32, data: *mut core::ffi::c_void, size: *mut u32) -> i32;
    }
    #[link(name = "user32")]
    extern "system" {
        fn AllowSetForegroundWindow(process_id: u32) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcessId() -> u32;
        fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> isize;
        fn Process32FirstW(snap: isize, entry: *mut ProcessEntry32W) -> i32;
        fn Process32NextW(snap: isize, entry: *mut ProcessEntry32W) -> i32;
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
        fn QueryFullProcessImageNameW(process: isize, flags: u32, name: *mut u16, size: *mut u32) -> i32;
        fn CloseHandle(handle: isize) -> i32;
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn allow_foreground() {
        // SAFETY: plain Win32 call.
        unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    }

    /// App Paths\<exe> (per-user first, where install.bat registers it now; then machine-wide, from older installs).
    pub fn app_path(exe: &str) -> Option<PathBuf> {
        let key = wide(&format!(r"Software\Microsoft\Windows\CurrentVersion\App Paths\{exe}"));
        for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
            let mut buf = vec![0u16; 1024];
            let mut size = (buf.len() * 2) as u32;
            // SAFETY: `buf` holds `size` bytes; a null value name means the default value.
            let status = unsafe { RegGetValueW(root, key.as_ptr(), std::ptr::null(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size) };
            if status == 0 {
                let len = (size as usize / 2).min(buf.len());
                let text = String::from_utf16_lossy(&buf[..len]);
                let text = text.trim_end_matches('\0').trim().trim_matches('"');
                if !text.is_empty() {
                    return Some(PathBuf::from(text));
                }
            }
        }
        None
    }

    /// The program that started us (Firefox, or Firefox Developer Edition, Nightly...).
    pub fn parent_exe() -> Option<PathBuf> {
        // SAFETY: plain Win32 calls; every handle is closed, `entry` and `buf` are sized as the calls expect.
        unsafe {
            let me = GetCurrentProcessId();
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == -1 || snap == 0 {
                return None;
            }
            let mut entry: ProcessEntry32W = std::mem::zeroed();
            entry.dwSize = std::mem::size_of::<ProcessEntry32W>() as u32;
            let mut parent = None;
            let mut ok = Process32FirstW(snap, &mut entry) != 0;
            while ok {
                if entry.th32ProcessID == me {
                    parent = Some(entry.th32ParentProcessID);
                    break;
                }
                ok = Process32NextW(snap, &mut entry) != 0;
            }
            CloseHandle(snap);
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, parent?);
            if process == 0 {
                return None;
            }
            let mut buf = vec![0u16; 1024];
            let mut size = buf.len() as u32;
            let got = QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut size) != 0;
            CloseHandle(process);
            let path = PathBuf::from(String::from_utf16_lossy(&buf[..size as usize]));
            // Only a browser: if something else started us, fall back to plain firefox.exe.
            let name = path.file_name()?.to_string_lossy().to_lowercase();
            (got && name.ends_with(".exe") && !matches!(name.as_str(), "cmd.exe" | "powershell.exe" | "pwsh.exe" | "explorer.exe")).then_some(path)
        }
    }
}

#[cfg(test)]
mod fit_tests {
    use super::fit_within;

    #[test]
    fn pictures_keep_their_shape_when_shrunk() {
        assert_eq!(fit_within(256, 144, 64), Some((64, 36))); // a 16:9 video thumbnail
        assert_eq!(fit_within(144, 256, 64), Some((36, 64))); // a phone video
        assert_eq!(fit_within(256, 256, 64), Some((64, 64)));
        assert_eq!(fit_within(2000, 10, 64), Some((64, 1))); // never 0 pixels
        assert_eq!(fit_within(48, 30, 64), None); // small enough already
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_known_values() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn answers_ping_and_rejects_unknown() {
        assert_eq!(handle(&json!({"type": "ping"}))["ok"], true);
        assert_eq!(handle(&json!({"type": "nope"}))["ok"], false);
        assert_eq!(handle(&json!({"type": "open", "path": "relative.txt"}))["ok"], false);
    }
}
