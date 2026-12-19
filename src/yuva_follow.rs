//! Yuva's "Follow Yile" preview: a Yuva window switched to it (its right-click menu) shows whatever you last
//! selected in Yile. Yile only tells it; Yuva never takes focus.
//!
//! Followers register in a shared folder (see [`dir`]): on Windows a file named by Yuva's process id, with a named
//! pipe `\\.\pipe\Yuva-Follow-<user>-<pid>` to write the path to; on Linux a Unix socket `<pid>.sock`. Yile only
//! looks there when the selection changes (one folder listing, on its own thread), so it costs nothing without a
//! follower. The message is the path as UTF-8 and nothing else. Keep in step with Yuva's src/follow.rs.

use std::{
    path::{Path, PathBuf},
    sync::{mpsc, OnceLock},
};

static SENDER: OnceLock<mpsc::Sender<PathBuf>> = OnceLock::new();

fn user() -> String {
    let var = if cfg!(windows) { "USERNAME" } else { "USER" };
    std::env::var(var).unwrap_or_default().chars().filter(|c| c.is_ascii_alphanumeric()).collect()
}

/// Where following Yuvas register.
fn dir() -> PathBuf {
    if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("Yama").join("Yuva").join("follow")
    } else {
        std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join(format!("yuva-follow-{}", user()))
    }
}

/// The last selected item changed (in the window you're using): any following Yuva shows it.
pub fn selected(path: &Path) {
    let tx = SENDER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<PathBuf>();
        let _ = std::thread::Builder::new().name("yuva-follow".into()).spawn(move || {
            while let Ok(mut path) = rx.recv() {
                // Arrowing through a folder quickly: only the newest counts.
                while let Ok(newer) = rx.try_recv() {
                    path = newer;
                }
                tell_followers(&path);
            }
        });
        tx
    });
    let _ = tx.send(path.to_path_buf());
}

fn tell_followers(path: &Path) {
    let Ok(entries) = std::fs::read_dir(dir()) else {
        return;
    };
    let bytes = path.to_string_lossy().into_owned().into_bytes();
    for entry in entries.flatten() {
        let file = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(pid) = name.strip_suffix(".sock").unwrap_or(&name).parse::<u32>().ok() else {
            continue;
        };
        match send(&file, pid, &bytes) {
            Ok(()) => {}
            // Nobody there any more (that Yuva crashed): forget it.
            Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused) => {
                let _ = std::fs::remove_file(&file);
            }
            Err(_) => {}
        }
    }
}

#[cfg(windows)]
fn send(_file: &Path, pid: u32, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let pipe = format!(r"\\.\pipe\Yuva-Follow-{}-{pid}", user());
    let mut f = std::fs::OpenOptions::new().write(true).open(pipe)?;
    f.write_all(bytes)?;
    f.flush()
}

#[cfg(unix)]
fn send(file: &Path, _pid: u32, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut s = std::os::unix::net::UnixStream::connect(file)?;
    s.write_all(bytes)?;
    s.shutdown(std::net::Shutdown::Write)
}
