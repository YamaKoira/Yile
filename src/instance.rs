//! `yile --tab <path>`: open the path in a new tab of the Yile that's already running, instead of a new window.
//!
//! Reynard and Niffler start Yile this way. Plain `yile`, `yile <path>` (Explorer's "Open in Yile", the folder
//! handler) and Yile's own "move tab to a new window" still open a new window.
//!
//! One running Yile listens (the first one; when it closes, another open Yile takes over within a couple of
//! seconds). Windows: a named mutex says who listens, a named pipe carries the path. Linux: a Unix socket does both.
//! The message is the path as UTF-8 text.

use std::{
    io::{Read, Write},
    path::PathBuf,
    sync::{
        mpsc::{self, Receiver, Sender},
        Arc, Mutex, OnceLock,
    },
    time::Duration,
};

type Wake = Arc<dyn Fn() + Send + Sync>;

static INCOMING: OnceLock<Mutex<Receiver<PathBuf>>> = OnceLock::new();
static WAKE: OnceLock<Wake> = OnceLock::new();

/// `--tab <path>` given: try to hand the path to a running Yile. `true` = handed over, quit now.
pub fn hand_over(path: &std::path::Path) -> bool {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    // Lets the running Yile come to the front (Windows only lets the foreground program, or one it allows, do that).
    platform::allow_foreground();
    platform::send(path.to_string_lossy().as_bytes()).is_ok()
}

/// Starts listening (now, or as soon as the Yile that listens closes). Paths arrive through `incoming`.
pub fn serve(wake: Wake) {
    let _ = WAKE.set(wake);
    let (tx, rx) = mpsc::channel();
    let _ = INCOMING.set(Mutex::new(rx));
    let _ = std::thread::Builder::new().name("yile-instance".into()).spawn(move || loop {
        match platform::claim() {
            Ok(listener) => {
                platform::listen(listener, tx);
                return;
            }
            Err(()) => std::thread::sleep(Duration::from_secs(2)),
        }
    });
}

/// Paths handed over since the last call.
pub fn incoming() -> Vec<PathBuf> {
    INCOMING.get().and_then(|m| m.lock().ok().map(|rx| rx.try_iter().collect())).unwrap_or_default()
}

/// This Yile has no window any more (finishing copies in the background): paths handed to it open in a new window.
static BACKGROUND: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn go_background() {
    BACKGROUND.store(true, std::sync::atomic::Ordering::Relaxed);
}

pub fn in_background() -> bool {
    BACKGROUND.load(std::sync::atomic::Ordering::Relaxed)
}

fn deliver(bytes: &[u8], tx: &Sender<PathBuf>) -> bool {
    let text = String::from_utf8_lossy(bytes);
    let text = text.trim();
    if text.is_empty() {
        return true;
    }
    if BACKGROUND.load(std::sync::atomic::Ordering::Relaxed) {
        // `yile <path>` opens a window of its own (and selects the file, if it is one).
        return std::env::current_exe().and_then(|exe| std::process::Command::new(exe).arg(text).spawn()).is_ok();
    }
    let ok = tx.send(PathBuf::from(text)).is_ok();
    if let Some(w) = WAKE.get() {
        w();
    }
    ok
}

// ---------------------------------------------------------------------------
// Windows: named mutex + named pipe
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod platform {
    use super::*;
    use std::os::windows::io::FromRawHandle;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateMutexW(attributes: *const core::ffi::c_void, initial_owner: i32, name: *const u16) -> isize;
        fn CloseHandle(handle: isize) -> i32;
        fn CreateNamedPipeW(
            name: *const u16,
            open_mode: u32,
            pipe_mode: u32,
            max_instances: u32,
            out_buffer: u32,
            in_buffer: u32,
            default_timeout: u32,
            attributes: *const core::ffi::c_void,
        ) -> isize;
        fn ConnectNamedPipe(pipe: isize, overlapped: *mut core::ffi::c_void) -> i32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn AllowSetForegroundWindow(process_id: u32) -> i32;
    }

    const ERROR_ALREADY_EXISTS: i32 = 183;
    const ERROR_PIPE_CONNECTED: i32 = 535;
    const INVALID_HANDLE_VALUE: isize = -1;
    const PIPE_ACCESS_INBOUND: u32 = 0x0000_0001;
    const PIPE_TYPE_BYTE_WAIT_REJECT_REMOTE: u32 = 0x0000_0008;
    const PIPE_UNLIMITED_INSTANCES: u32 = 255;
    const ASFW_ANY: u32 = u32::MAX;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn user() -> String {
        std::env::var("USERNAME").unwrap_or_default().chars().filter(|c| c.is_ascii_alphanumeric()).collect()
    }

    fn pipe_name() -> String {
        format!(r"\\.\pipe\Yile-Tabs-{}", user())
    }

    pub(super) fn allow_foreground() {
        // SAFETY: plain Win32 call.
        unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    }

    /// Holds the mutex for as long as this Yile runs (the handle is never closed).
    pub(super) struct Listener;

    pub(super) fn claim() -> Result<Listener, ()> {
        let name = wide(&format!("Local\\Yile-Tabs-{}", user()));
        // SAFETY: plain Win32 call with a NUL-terminated name.
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        let error = std::io::Error::last_os_error().raw_os_error();
        if handle == 0 {
            return Err(());
        }
        if error == Some(ERROR_ALREADY_EXISTS) {
            // SAFETY: the handle came from CreateMutexW above.
            unsafe { CloseHandle(handle) };
            return Err(());
        }
        Ok(Listener)
    }

    pub(super) fn listen(_listener: Listener, tx: Sender<PathBuf>) {
        let name = wide(&pipe_name());
        loop {
            // SAFETY: plain Win32 call with a NUL-terminated name.
            let pipe = unsafe {
                CreateNamedPipeW(name.as_ptr(), PIPE_ACCESS_INBOUND, PIPE_TYPE_BYTE_WAIT_REJECT_REMOTE, PIPE_UNLIMITED_INSTANCES, 0, 64 * 1024, 0, std::ptr::null())
            };
            if pipe == INVALID_HANDLE_VALUE {
                return;
            }
            // SAFETY: `pipe` is a valid pipe handle; blocks until a yile.exe connects.
            let connected = unsafe { ConnectNamedPipe(pipe, std::ptr::null_mut()) } != 0 || std::io::Error::last_os_error().raw_os_error() == Some(ERROR_PIPE_CONNECTED);
            // SAFETY: we own `pipe`; the File closes it when dropped.
            let mut file = unsafe { std::fs::File::from_raw_handle(pipe as _) };
            if !connected {
                continue;
            }
            let mut bytes = Vec::new();
            let _ = file.read_to_end(&mut bytes);
            // Come to the front right away, even while minimized (the UI may not run a frame until it's shown).
            if !bytes.is_empty() {
                crate::platform::raise_window();
            }
            if !deliver(&bytes, &tx) {
                return;
            }
        }
    }

    pub(super) fn send(bytes: &[u8]) -> std::io::Result<()> {
        // For a moment after each path the listening Yile has no free pipe (two folders opened right after each other):
        // looked for a few times, or the second one would open a window of its own. No Yile at all: found out in 60 ms.
        const ERROR_PIPE_BUSY: i32 = 231;
        let mut tries = 0;
        let mut pipe = loop {
            tries += 1;
            match std::fs::OpenOptions::new().write(true).open(pipe_name()) {
                Ok(p) => break p,
                Err(e) if tries < 15 && e.raw_os_error() == Some(ERROR_PIPE_BUSY) => {}
                Err(e) if tries < 4 && e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        pipe.write_all(bytes)?;
        pipe.flush()
    }
}

// ---------------------------------------------------------------------------
// Linux and others: a Unix socket
// ---------------------------------------------------------------------------

#[cfg(unix)]
mod platform {
    use super::*;
    use std::os::unix::net::{UnixListener, UnixStream};

    fn socket_path() -> PathBuf {
        let folder = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let user = std::env::var("USER").unwrap_or_default();
        folder.join(format!("yile-tabs-{user}.sock"))
    }

    pub(super) fn allow_foreground() {}

    pub(super) type Listener = UnixListener;

    pub(super) fn claim() -> Result<Listener, ()> {
        let path = socket_path();
        match UnixListener::bind(&path) {
            Ok(listener) => Ok(listener),
            Err(_) => {
                // A socket file left by a Yile that crashed: nobody answers it.
                if UnixStream::connect(&path).is_err() {
                    let _ = std::fs::remove_file(&path);
                    return UnixListener::bind(&path).map_err(|_| ());
                }
                Err(())
            }
        }
    }

    pub(super) fn listen(listener: Listener, tx: Sender<PathBuf>) {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut bytes = Vec::new();
            let _ = stream.read_to_end(&mut bytes);
            if !deliver(&bytes, &tx) {
                return;
            }
        }
    }

    pub(super) fn send(bytes: &[u8]) -> std::io::Result<()> {
        let mut stream = UnixStream::connect(socket_path())?;
        stream.write_all(bytes)?;
        stream.shutdown(std::net::Shutdown::Write)
    }
}
