//! Linux pieces of the platform layer (used by generic.rs): drives from lsblk and mounting with udisksctl, "Open with"
//! from the .desktop files, the terminal, and fonts for Chinese / Japanese / Korean names.

use super::{DriveInfo, OpenWithApp};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Mutex, OnceLock},
};

// ---- drives ------------------------------------------------------------------------------------------------------

/// Mount points that are part of the system, not drives of their own.
fn system_mount(point: &str) -> bool {
    // A drive of your own can be mounted below these ("/home/yama/Games"); only the places themselves are the system's.
    let home = std::env::var("HOME").unwrap_or_default();
    point == "[SWAP]"
        || ["/home", "/opt", "/srv"].contains(&point)
        || (!home.is_empty() && point == home.trim_end_matches('/'))
        || ["/boot", "/efi", "/usr", "/var", "/tmp", "/snap", "/root", "/nix", "/gnu"].iter().any(|s| point == *s || point.starts_with(&format!("{s}/")))
}

/// Partitions that are no one's files (EFI, Windows' reserved and recovery partitions...).
fn system_part(type_name: &str, fstype: &str) -> bool {
    let t = type_name.to_lowercase();
    ["efi system", "bios boot", "microsoft reserved", "windows recovery", "linux swap", "linux extended boot"].iter().any(|s| t.contains(s))
        || matches!(fstype, "swap" | "crypto_LUKS" | "LVM2_member" | "linux_raid_member" | "")
}

pub fn drives() -> Vec<DriveInfo> {
    let out = Command::new("lsblk")
        .args(["-J", "-b", "-o", "NAME,PATH,LABEL,PARTLABEL,SIZE,FSTYPE,MOUNTPOINTS,RM,HOTPLUG,TYPE,PARTTYPENAME"])
        .stderr(Stdio::null())
        .output();
    let Ok(out) = out else { return Vec::new() };
    let Ok(json) = serde_json::from_slice::<serde_json::Value>(&out.stdout) else { return Vec::new() };
    let mut list = Vec::new();
    for dev in json["blockdevices"].as_array().into_iter().flatten() {
        collect(dev, false, &mut list);
    }
    // One entry per mount point (btrfs shows the same one under several devices).
    let mut seen = std::collections::HashSet::new();
    list.retain(|d: &DriveInfo| !d.mounted || seen.insert(d.path.clone()));
    list
}

fn collect(dev: &serde_json::Value, parent_removable: bool, out: &mut Vec<DriveInfo>) {
    let s = |key: &str| dev[key].as_str().unwrap_or_default().to_owned();
    let b = |key: &str| dev[key].as_bool().unwrap_or(false) || dev[key].as_str() == Some("1");
    let removable = parent_removable || b("rm") || b("hotplug");
    let kind = s("type");
    let fstype = s("fstype");
    let children = dev["children"].as_array();
    if let Some(children) = children {
        for child in children {
            collect(child, removable, out);
        }
    }
    if !matches!(kind.as_str(), "part" | "disk" | "crypt" | "lvm" | "md") || kind == "loop" {
        return;
    }
    // A whole disk with partitions isn't a drive itself.
    if kind == "disk" && children.is_some_and(|c| !c.is_empty()) {
        return;
    }
    let mut points: Vec<String> = dev["mountpoints"]
        .as_array()
        .map(|a| a.iter().filter_map(|p| p.as_str().map(str::to_owned)).collect())
        .unwrap_or_default();
    if let Some(p) = dev["mountpoint"].as_str() {
        points.push(p.to_owned());
    }
    let size = dev["size"].as_u64().or_else(|| s("size").parse().ok()).unwrap_or(0);
    let label = [s("label"), s("partlabel")].into_iter().find(|l| !l.is_empty());
    let device = s("path");
    if points.iter().any(|p| p == "/") {
        out.push(DriveInfo { path: PathBuf::from("/"), label: "Root".into(), total: size, free: 0, removable: false, device, mounted: true });
        return;
    }
    if let Some(point) = points.iter().find(|p| !system_mount(p)) {
        let name = label.clone().unwrap_or_else(|| Path::new(point).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| point.clone()));
        out.push(DriveInfo { path: PathBuf::from(point), label: name, total: size, free: 0, removable, device, mounted: true });
        return;
    }
    if points.is_empty() && !system_part(&s("parttypename"), &fstype) && size > 0 {
        let name = label.unwrap_or_else(|| format!("{} volume", crate::ui::util::format_size(size)));
        out.push(DriveInfo { path: PathBuf::new(), label: name, total: size, free: 0, removable, device, mounted: false });
    }
}

/// (total, free for us) bytes of the filesystem `path` is on.
pub fn space(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    #[repr(C)]
    struct StatVfs {
        bsize: std::ffi::c_ulong,
        frsize: std::ffi::c_ulong,
        blocks: u64,
        bfree: u64,
        bavail: u64,
        files: u64,
        ffree: u64,
        favail: u64,
        fsid: std::ffi::c_ulong,
        flag: std::ffi::c_ulong,
        namemax: std::ffi::c_ulong,
        // glibc's struct has 6 spare ints; room to spare either way.
        spare: [std::ffi::c_int; 16],
    }
    unsafe extern "C" {
        fn statvfs(path: *const std::ffi::c_char, buf: *mut StatVfs) -> std::ffi::c_int;
    }
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: all-zero is a valid StatVfs, and the buffer is larger than the C struct.
    let mut st: StatVfs = unsafe { std::mem::zeroed() };
    // SAFETY: a valid path and a large enough buffer.
    if unsafe { statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    let unit = if st.frsize > 0 { st.frsize } else { st.bsize } as u64;
    Some((st.blocks * unit, st.bavail * unit))
}

static MOUNT_RESULT: Mutex<Option<Result<PathBuf, String>>> = Mutex::new(None);

pub fn mount(device: &str, mount: bool, wake: crate::files::scan::Wake) {
    let device = device.to_owned();
    std::thread::spawn(move || {
        let verb = if mount { "mount" } else { "unmount" };
        let result = match Command::new("udisksctl").args([verb, "-b", &device]).stdin(Stdio::null()).output() {
            // "Mounted /dev/sdb1 at /run/media/yama/Data"
            Ok(out) if out.status.success() => {
                let text = String::from_utf8_lossy(&out.stdout);
                let at = text.trim().rsplit_once(" at ").map(|(_, p)| PathBuf::from(p.trim_end_matches('.')));
                Ok(if mount { at.unwrap_or_default() } else { PathBuf::new() })
            }
            Ok(out) => Err(format!("Couldn't {verb} {device}: {}", String::from_utf8_lossy(&out.stderr).trim())),
            Err(e) => Err(format!("Couldn't run udisksctl ({e}). Install udisks2.")),
        };
        *MOUNT_RESULT.lock().unwrap() = Some(result);
        wake();
    });
}

pub fn take_mount_result() -> Option<Result<PathBuf, String>> {
    MOUNT_RESULT.lock().unwrap().take()
}

// ---- open with ---------------------------------------------------------------------------------------------------

struct DesktopApp {
    /// Runs in a terminal (vim, htop...).
    terminal: bool,
    /// Not in menus (it may still open files).
    no_display: bool,
    name: String,
    exec: String,
    icon: String,
    mimes: Vec<String>,
    path: PathBuf,
}

fn data_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let mut dirs = vec![std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".local/share"))];
    let system = std::env::var("XDG_DATA_DIRS").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    dirs.extend(system.split(':').map(PathBuf::from));
    for flatpak in [home.join(".local/share/flatpak/exports/share"), PathBuf::from("/var/lib/flatpak/exports/share")] {
        if !dirs.contains(&flatpak) {
            dirs.push(flatpak);
        }
    }
    dirs
}

/// Every .desktop file by id ("org.kde.gwenview.desktop"); the first one found wins, like the spec says.
fn apps() -> &'static HashMap<String, DesktopApp> {
    static APPS: OnceLock<HashMap<String, DesktopApp>> = OnceLock::new();
    APPS.get_or_init(|| {
        let mut map = HashMap::new();
        for dir in data_dirs() {
            let base = dir.join("applications");
            let mut stack = vec![base.clone()];
            while let Some(d) = stack.pop() {
                let Ok(rd) = std::fs::read_dir(&d) else { continue };
                for e in rd.flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        stack.push(p);
                    } else if p.extension().is_some_and(|x| x == "desktop") {
                        let id = p.strip_prefix(&base).map(|r| r.to_string_lossy().replace('/', "-")).unwrap_or_default();
                        if !map.contains_key(&id) {
                            if let Some(app) = parse_desktop(&p) {
                                map.insert(id, app);
                            }
                        }
                    }
                }
            }
        }
        map
    })
}

fn parse_desktop(path: &Path) -> Option<DesktopApp> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut in_entry = false;
    let (mut name, mut exec, mut icon, mut mimes, mut kind) = (None, None, String::new(), Vec::new(), String::new());
    let (mut hidden, mut no_display, mut terminal) = (false, false, false);
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        match k.trim() {
            "Name" => name = Some(v.trim().to_owned()),
            "Exec" => exec = Some(v.trim().to_owned()),
            "Icon" => icon = v.trim().to_owned(),
            "MimeType" => mimes = v.split(';').filter(|m| !m.is_empty()).map(str::to_owned).collect(),
            "Hidden" => hidden |= v.trim() == "true",
            "NoDisplay" => no_display |= v.trim() == "true",
            "Terminal" => terminal |= v.trim() == "true",
            "Type" => kind = v.trim().to_owned(),
            _ => {}
        }
    }
    // Hidden: deleted.
    (!hidden && kind == "Application").then_some(())?;
    Some(DesktopApp { terminal, no_display, name: name?, exec: exec?, icon, mimes, path: path.to_path_buf() })
}

/// The MIME type for a file extension, from the shared MIME database's globs.
fn mime_for_ext(ext: &str) -> Option<String> {
    static GLOBS: OnceLock<HashMap<String, String>> = OnceLock::new();
    let globs = GLOBS.get_or_init(|| {
        let mut map: HashMap<String, (u32, String)> = HashMap::new();
        for dir in data_dirs().into_iter().rev() {
            let Ok(text) = std::fs::read_to_string(dir.join("mime/globs2")) else { continue };
            for line in text.lines().filter(|l| !l.starts_with('#')) {
                let mut parts = line.split(':');
                let (Some(weight), Some(mime), Some(glob)) = (parts.next(), parts.next(), parts.next()) else { continue };
                let Some(ext) = glob.strip_prefix("*.") else { continue };
                if ext.contains(['*', '?', '[']) {
                    continue;
                }
                let weight: u32 = weight.parse().unwrap_or(50);
                let ext = ext.to_lowercase();
                if map.get(&ext).is_none_or(|(w, _)| weight > *w) {
                    map.insert(ext, (weight, mime.to_owned()));
                }
            }
        }
        map.into_iter().map(|(k, (_, m))| (k, m)).collect()
    });
    globs.get(&ext.to_lowercase()).cloned()
}

/// mimeapps.list: (defaults, added, removed) for `mime`, in the order the spec says to read them.
fn associations(mime: &str) -> (Vec<String>, Vec<String>, Vec<String>) {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".config"));
    let desktops: Vec<String> = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().split(':').map(|d| d.to_lowercase()).collect();
    let mut files = Vec::new();
    for dir in std::iter::once(config.clone()).chain(std::iter::once(PathBuf::from("/etc/xdg"))) {
        for d in &desktops {
            files.push(dir.join(format!("{d}-mimeapps.list")));
        }
        files.push(dir.join("mimeapps.list"));
    }
    for dir in data_dirs() {
        files.push(dir.join("applications/mimeapps.list"));
    }
    let (mut defaults, mut added, mut removed) = (Vec::new(), Vec::new(), Vec::new());
    for file in files {
        let Ok(text) = std::fs::read_to_string(&file) else { continue };
        let mut section = "";
        for line in text.lines().map(str::trim) {
            if line.starts_with('[') {
                section = match line {
                    "[Default Applications]" => "d",
                    "[Added Associations]" => "a",
                    "[Removed Associations]" => "r",
                    _ => "",
                };
                continue;
            }
            let Some((k, v)) = line.split_once('=') else { continue };
            if k.trim() != mime {
                continue;
            }
            let ids = v.split(';').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
            match section {
                "d" => defaults.extend(ids),
                "a" => added.extend(ids),
                "r" => removed.extend(ids),
                _ => {}
            }
        }
    }
    (defaults, added, removed)
}

/// Apps for files with this extension: the default first, then the rest by name.
pub fn apps_for_ext(ext: &str) -> Vec<OpenWithApp> {
    let Some(mime) = mime_for_ext(ext) else { return Vec::new() };
    let apps = apps();
    let (defaults, added, removed) = associations(&mime);
    let mut ids: Vec<String> = Vec::new();
    for id in defaults.iter().chain(added.iter()) {
        if apps.contains_key(id) && !ids.contains(id) && !removed.contains(id) {
            ids.push(id.clone());
        }
    }
    let first_rest = ids.len();
    let mut rest: Vec<&String> = apps.iter().filter(|(id, a)| a.mimes.iter().any(|m| *m == mime) && !ids.contains(id) && !removed.contains(id)).map(|(id, _)| id).collect();
    rest.sort_by_key(|id| apps[*id].name.to_lowercase());
    ids.extend(rest.into_iter().cloned());
    // The default stays first; the others by name.
    ids[1.min(first_rest)..].sort_by_key(|id| apps[id].name.to_lowercase());
    let mut names = std::collections::HashSet::new();
    ids.into_iter().filter(|id| names.insert(apps[id].name.clone())).map(|id| OpenWithApp { name: apps[&id].name.clone(), id }).collect()
}

/// Every app that can be handed a file, by name.
pub fn all_apps() -> Vec<OpenWithApp> {
    let mut v: Vec<OpenWithApp> = apps()
        .iter()
        .filter(|(_, a)| !a.no_display && ["%f", "%F", "%u", "%U"].iter().any(|c| a.exec.contains(c)))
        .map(|(id, a)| OpenWithApp { name: a.name.clone(), id: id.clone() })
        .collect();
    v.sort_by_key(|a| a.name.to_lowercase());
    v.dedup_by(|a, b| a.name == b.name);
    v
}

/// Splits an Exec line into arguments (double quotes, backslash escapes).
fn split_exec(exec: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let (mut quoted, mut any) = (false, false);
    let mut chars = exec.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            '\\' if quoted => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            ' ' | '\t' if !quoted => {
                if any || !cur.is_empty() {
                    args.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            _ => cur.push(c),
        }
    }
    if any || !cur.is_empty() {
        args.push(cur);
    }
    args
}

/// The Exec line of `app` with its field codes filled in for one file.
fn exec_args(app: &DesktopApp, file: &Path) -> Vec<String> {
    let uri = file_uri(file);
    let mut out = Vec::new();
    for arg in split_exec(&app.exec) {
        match arg.as_str() {
            "%f" | "%F" => out.push(file.to_string_lossy().into_owned()),
            "%u" | "%U" => out.push(uri.clone()),
            "%i" => {
                if !app.icon.is_empty() {
                    out.push("--icon".into());
                    out.push(app.icon.clone());
                }
            }
            "%c" => out.push(app.name.clone()),
            "%k" => out.push(app.path.to_string_lossy().into_owned()),
            "%d" | "%D" | "%n" | "%N" | "%v" | "%m" => {}
            _ => out.push(
                arg.replace("%%", "\u{0}")
                    .replace("%f", &file.to_string_lossy())
                    .replace("%u", &uri)
                    .replace("%c", &app.name)
                    .replace('\u{0}', "%"),
            ),
        }
    }
    out
}

/// `mimeapps.list` with `id` as the default for `mime` (everything else in it stays as it is).
fn with_default(list: &str, mime: &str, id: &str) -> String {
    const SECTION: &str = "[Default Applications]";
    let line = format!("{mime}={id};");
    let mut out: Vec<String> = Vec::new();
    let (mut inside, mut done) = (false, false);
    for l in list.lines() {
        let t = l.trim();
        if t.starts_with('[') {
            inside = t == SECTION;
            out.push(l.to_owned());
            if inside && !done {
                out.push(line.clone());
                done = true;
            }
            continue;
        }
        if inside && t.split_once('=').is_some_and(|(k, _)| k.trim() == mime) {
            continue;
        }
        out.push(l.to_owned());
    }
    if !done {
        if out.last().is_some_and(|l| !l.trim().is_empty()) {
            out.push(String::new());
        }
        out.extend([SECTION.to_owned(), line]);
    }
    out.join("\n") + "\n"
}

pub fn set_default_app(path: &Path, app: &OpenWithApp) -> Result<(), String> {
    let ext = path.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
    let mime = mime_for_ext(&ext).ok_or("This kind of file isn't in the system's list of file types, so nothing can be set for it.")?;
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".config"));
    // (Through a link, for dotfiles kept elsewhere: the link stays a link.)
    let file = config.join("mimeapps.list");
    let file = std::fs::canonicalize(&file).unwrap_or(file);
    let old = match std::fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        // Not readable: writing a new one over it would lose every other choice in there.
        Err(e) => return Err(format!("Couldn't read {}: {e}", file.display())),
    };
    let new = file.with_extension(format!("list.{}.tmp", std::process::id()));
    std::fs::create_dir_all(file.parent().unwrap_or(&config))
        .and_then(|()| std::fs::write(&new, with_default(&old, &mime, &app.id)))
        .and_then(|()| std::fs::rename(&new, &file))
        .map_err(|e| format!("Couldn't write {}: {e}", file.display()))?;
    // Plasma's own programs go by a cache of these.
    let _ = spawn_detached(&mut Command::new("kbuildsycoca6"));
    Ok(())
}

fn file_uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn launch_app(id: &str, file: &Path) -> Result<(), String> {
    let app = apps().get(id).ok_or_else(|| format!("{id} isn't installed any more."))?;
    let mut args = exec_args(app, file);
    if app.terminal {
        // Without a terminal around it, it would start, find no screen and quit again.
        let (terminal, run) = find_terminal().ok_or_else(|| format!("{} runs in a terminal, and none was found (install Konsole, or set $TERMINAL).", app.name))?;
        args.splice(0..0, std::iter::once(terminal).chain(run.map(str::to_owned)));
    }
    let (program, rest) = args.split_first().ok_or("The app's .desktop file has no command.")?;
    spawn_detached(Command::new(program).args(rest).current_dir(file.parent().unwrap_or(Path::new("/")))).map_err(|e| format!("Couldn't start {}: {e}", app.name))
}

/// Starts a program and reaps it when it ends (so it never lingers as a zombie).
pub fn spawn_detached(cmd: &mut Command) -> std::io::Result<()> {
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

// ---- terminal ----------------------------------------------------------------------------------------------------

/// $TERMINAL, else Konsole, else the first one found; and what it wants before a command to run (if anything).
fn find_terminal() -> Option<(String, Option<&'static str>)> {
    let on_path = |name: &str| std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()));
    let yours = std::env::var("TERMINAL").ok().filter(|t| !t.is_empty());
    let known = ["konsole", "xdg-terminal-exec", "kitty", "alacritty", "foot", "wezterm", "gnome-terminal", "xfce4-terminal", "xterm"];
    let program = yours.into_iter().chain(known.map(str::to_owned)).find(|t| on_path(t) || Path::new(t).is_file())?;
    let run = match Path::new(&program).file_name()?.to_str()? {
        "xdg-terminal-exec" | "kitty" | "foot" => None,
        "wezterm" => Some("start"),
        "gnome-terminal" => Some("--"),
        "xfce4-terminal" => Some("-x"),
        _ => Some("-e"),
    };
    Some((program, run))
}

pub fn terminal_here(dir: &Path) -> Result<(), String> {
    let (program, _) = find_terminal().ok_or("No terminal app was found (install Konsole, or set $TERMINAL).")?;
    let mut cmd = Command::new(&program);
    // Konsole hands new windows to one that's already running, which has a folder of its own.
    if Path::new(&program).file_name().is_some_and(|n| n == "konsole") {
        cmd.arg("--workdir").arg(dir);
    }
    spawn_detached(cmd.current_dir(dir)).map_err(|e| format!("Couldn't start {program}: {e}"))
}

// ---- fonts -------------------------------------------------------------------------------------------------------

/// System fonts with Chinese, Japanese and Korean (fontconfig's choice first), as (file, index in the collection).
fn cjk_fonts() -> Vec<(PathBuf, u32)> {
    let mut out: Vec<(PathBuf, u32)> = Vec::new();
    for lang in ["ja", "zh-cn", "ko"] {
        let Ok(o) = Command::new("fc-match").args(["-f", "%{file}|%{index}", &format!("sans-serif:lang={lang}")]).stderr(Stdio::null()).output() else { continue };
        let text = String::from_utf8_lossy(&o.stdout);
        if let Some((file, index)) = text.trim().split_once('|') {
            out.push((PathBuf::from(file), index.parse().unwrap_or(0)));
        }
    }
    for file in [
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJKjp-Regular.otf",
        "/usr/share/fonts/wenquanyi/wqy-microhei/wqy-microhei.ttc",
    ] {
        out.push((PathBuf::from(file), 0));
    }
    out
}

pub fn install_fonts(ctx: &eframe::egui::Context) {
    use eframe::egui::{FontData, FontDefinitions, FontFamily};
    let mut fonts = FontDefinitions::default();
    let main = fonts.families.get(&FontFamily::Proportional).and_then(|f| f.first()).and_then(|k| fonts.font_data.get(k)).map(|d| (d.font.to_vec(), d.index));
    // Which of 日 (Japanese / Chinese) and 한 (Korean) are still missing.
    let mut need = ['日', '한'].to_vec();
    let mut added = 0;
    for (file, index) in cjk_fonts() {
        if need.is_empty() {
            break;
        }
        let Ok(bytes) = std::fs::read(&file) else { continue };
        let Ok(face) = ttf_parser::Face::parse(&bytes, index) else { continue };
        let covers: Vec<char> = need.iter().copied().filter(|c| face.glyph_index(*c).is_some()).collect();
        if covers.is_empty() {
            continue;
        }
        need.retain(|c| !covers.contains(c));
        let shift = main.as_ref().and_then(|(m, mi)| crate::fontfix::baseline_shift(m, *mi, &bytes, index)).unwrap_or(0.0);
        let mut data = FontData::from_owned(bytes);
        data.index = index;
        data.tweak.y_offset_factor = shift;
        let key = format!("cjk-{added}");
        added += 1;
        fonts.font_data.insert(key.clone(), std::sync::Arc::new(data));
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            if let Some(list) = fonts.families.get_mut(&family) {
                list.push(key.clone());
            }
        }
    }
    ctx.set_fonts(fonts);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_lines_split() {
        assert_eq!(split_exec(r#"gwenview %U"#), vec!["gwenview", "%U"]);
        assert_eq!(split_exec(r#""/opt/My App/app" --x "a \"b\"" %f"#), vec!["/opt/My App/app", "--x", "a \"b\"", "%f"]);
    }

    #[test]
    fn defaults_are_set_without_touching_the_rest() {
        let old = "[Added Associations]\nimage/png=gimp.desktop;\n\n[Default Applications]\nimage/png=old.desktop\ninode/directory=yile.desktop;\n";
        assert_eq!(
            with_default(old, "image/png", "yuva.desktop"),
            "[Added Associations]\nimage/png=gimp.desktop;\n\n[Default Applications]\nimage/png=yuva.desktop;\ninode/directory=yile.desktop;\n"
        );
        assert_eq!(with_default("", "a/b", "c.desktop"), "[Default Applications]\na/b=c.desktop;\n");
        assert_eq!(with_default("[Added Associations]\nx=y;", "a/b", "c.desktop"), "[Added Associations]\nx=y;\n\n[Default Applications]\na/b=c.desktop;\n");
    }

    #[test]
    fn system_mounts() {
        assert!(system_mount("/boot/efi") && system_mount("[SWAP]") && system_mount("/home"));
        assert!(!system_mount("/run/media/yama/Data") && !system_mount("/mnt/games") && !system_mount("/home/yama/Games"));
    }
}
