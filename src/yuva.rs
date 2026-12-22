//! Yuva's Music mode: "Play in Yuva" and "Add to queue" on sound files.
//!
//! Yile only starts yuva.exe with the songs (`--queue` to add them to the end);
//! Yuva itself hands them to the Yuva that's already playing music, if there is one.

use std::path::{Path, PathBuf};

/// The sound files Yuva plays (the same list as Yuva's).
pub const AUDIO_EXTENSIONS: &[&str] =
    &["mp3", "flac", "wav", "ogg", "oga", "opus", "m4a", "aac", "wma", "aiff", "aif", "ape", "wv", "mka"];

pub fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| AUDIO_EXTENSIONS.iter().any(|a| a.eq_ignore_ascii_case(e)))
}

/// Settings > Programs > Yuva (blank: where install.bat puts it, then PATH).
pub fn find(setting: &str) -> Option<PathBuf> {
    let setting = setting.trim().trim_matches('"');
    if !setting.is_empty() {
        let p = PathBuf::from(setting);
        // A folder is fine too: yuva.exe inside it.
        let exe = if p.is_dir() { p.join(if cfg!(windows) { "yuva.exe" } else { "yuva" }) } else { p };
        return exe.is_file().then_some(exe);
    }
    let mut candidates = Vec::new();
    if cfg!(windows) {
        if let Some(pf) = std::env::var_os("ProgramFiles") {
            candidates.push(PathBuf::from(pf).join("Yuva").join("yuva.exe"));
        }
        candidates.push(PathBuf::from(r"C:\Program Files\Yuva\yuva.exe"));
    } else if let Some(home) = std::env::var_os("HOME") {
        candidates.push(PathBuf::from(home).join(".local/bin/yuva"));
    }
    let name = if cfg!(windows) { "yuva.exe" } else { "yuva" };
    if let Some(path) = std::env::var_os("PATH") {
        candidates.extend(std::env::split_paths(&path).map(|dir| dir.join(name)));
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// Start Yuva with the songs (or folders of songs): play them now, or add them to the end of the queue.
pub fn send(setting: &str, paths: &[PathBuf], queue: bool) -> Result<(), String> {
    let Some(exe) = find(setting) else {
        return Err("Yuva wasn't found. Set where yuva.exe is in Settings > Programs.".into());
    };
    let mut command = std::process::Command::new(&exe);
    // Music mode whatever the paths are: folders mean the songs in them (Yuva looks inside).
    command.arg("--music");
    if queue {
        command.arg("--queue");
    }
    command.args(paths);
    let mut child = command.spawn().map_err(|e| format!("Couldn't start Yuva ({}): {e}", exe.display()))?;
    // Usually it hands the songs to the playing Yuva and quits at once; wait for it, so nothing is left behind.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

// ---- folders: do they have songs? ------------------------------------------------------------------------------

use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

/// How deep Yuva looks into a folder for songs (the same as Yuva's limit).
const DEPTH: usize = 10;
/// Looking stops after this many folders or this long ("no songs" then; a huge tree without any is unlikely).
const MAX_FOLDERS: usize = 20_000;
const MAX_TIME: Duration = Duration::from_secs(3);
/// A result is trusted this long, then looked up again (the folder may have changed).
const KEEP: Duration = Duration::from_secs(20);

#[derive(Clone, Copy)]
enum Look {
    Running,
    Done(bool, Instant),
}

static LOOKS: Mutex<Option<HashMap<PathBuf, Look>>> = Mutex::new(None);

/// Whether a folder has sound files somewhere inside (up to 10 levels down). Known: `Some`. Not yet: `None`,
/// and a background look starts (the window is repainted when it's done).
pub fn folder_has_audio(dir: &Path, ctx: &eframe::egui::Context) -> Option<bool> {
    let mut guard = LOOKS.lock().unwrap_or_else(|p| p.into_inner());
    let looks = guard.get_or_insert_with(HashMap::new);
    match looks.get(dir) {
        Some(Look::Running) => return None,
        Some(Look::Done(found, at)) if at.elapsed() < KEEP => return Some(*found),
        _ => {}
    }
    looks.insert(dir.to_path_buf(), Look::Running);
    drop(guard);

    let dir = dir.to_path_buf();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let found = has_audio(&dir);
        let mut guard = LOOKS.lock().unwrap_or_else(|p| p.into_inner());
        guard.get_or_insert_with(HashMap::new).insert(dir, Look::Done(found, Instant::now()));
        drop(guard);
        ctx.request_repaint();
    });
    None
}

/// Breadth first (songs near the top are found at once), stopping at the first sound file. Skips hidden folders,
/// `.ycore` and links / junctions, like Yuva does.
fn has_audio(dir: &Path) -> bool {
    let started = Instant::now();
    let mut level = vec![dir.to_path_buf()];
    let mut seen = 0usize;
    for _ in 0..DEPTH {
        let mut next = Vec::new();
        for folder in level {
            seen += 1;
            if seen > MAX_FOLDERS || started.elapsed() > MAX_TIME {
                return false;
            }
            let Ok(entries) = std::fs::read_dir(&folder) else { continue };
            for entry in entries.flatten() {
                if entry.file_name().to_string_lossy().starts_with('.') {
                    continue;
                }
                let Ok(kind) = entry.file_type() else { continue };
                if kind.is_file() && is_audio(&entry.path()) {
                    return true;
                }
                if kind.is_dir() {
                    next.push(entry.path());
                }
            }
        }
        if next.is_empty() {
            return false;
        }
        level = next;
    }
    false
}
