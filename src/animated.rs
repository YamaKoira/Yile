//! Which GIF / PNG / WebP files are animated, for "Group by media type" (animated images get their own group).
//!
//! Answering means reading the start of each file, which the UI thread must not wait for in a folder of thousands
//! of pictures. So the first ask returns "not animated" and queues the file; a worker reads a few KB of each queued
//! file, remembers the answer, and wakes the UI, which then groups the listing again.

use crate::files::scan::Wake;
use std::{
    collections::{HashMap, VecDeque},
    io::Read,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex, OnceLock,
    },
    time::SystemTime,
};

type Stamp = (u64, Option<SystemTime>);

#[derive(Default)]
struct State {
    known: HashMap<PathBuf, (Stamp, bool)>,
    queue: VecDeque<(PathBuf, Stamp)>,
    queued: std::collections::HashSet<PathBuf>,
    worker: bool,
}

static STATE: OnceLock<Mutex<State>> = OnceLock::new();
static WAKE: OnceLock<Wake> = OnceLock::new();
/// New answers arrived since the UI last asked.
static CHANGED: AtomicBool = AtomicBool::new(false);

fn state() -> &'static Mutex<State> {
    STATE.get_or_init(|| Mutex::new(State::default()))
}

pub fn set_wake(wake: Wake) {
    let _ = WAKE.set(wake);
}

/// Can files with this extension be animated at all?
pub fn may_animate(ext: &str) -> bool {
    matches!(ext, "gif" | "png" | "apng" | "webp")
}

/// Is this picture animated? Unknown files answer false for now and are looked at in the background.
pub fn is_animated(path: &Path, ext: &str, size: u64, modified: Option<SystemTime>) -> bool {
    if !may_animate(ext) {
        return false;
    }
    if ext == "apng" {
        return true;
    }
    let stamp = (size, modified);
    let mut st = state().lock().unwrap_or_else(|e| e.into_inner());
    if let Some((s, animated)) = st.known.get(path) {
        if *s == stamp {
            return *animated;
        }
    }
    if st.queued.insert(path.to_path_buf()) {
        st.queue.push_back((path.to_path_buf(), stamp));
    }
    if !st.worker {
        st.worker = true;
        let _ = std::thread::Builder::new().name("yile-animated".into()).spawn(work);
    }
    false
}

/// True once after new answers came in: time to group again.
pub fn take_changed() -> bool {
    CHANGED.swap(false, Ordering::AcqRel)
}

fn work() {
    let mut since_wake = 0usize;
    loop {
        let next = {
            let mut st = state().lock().unwrap_or_else(|e| e.into_inner());
            match st.queue.pop_front() {
                Some(item) => Some(item),
                None => {
                    st.worker = false;
                    None
                }
            }
        };
        let Some((path, stamp)) = next else { break };
        let animated = detect(&path);
        {
            let mut st = state().lock().unwrap_or_else(|e| e.into_inner());
            st.queued.remove(&path);
            // A huge folder must not grow this forever.
            if st.known.len() > 200_000 {
                st.known.clear();
            }
            st.known.insert(path, (stamp, animated));
        }
        if animated {
            CHANGED.store(true, Ordering::Release);
            since_wake += 1;
            // Regroup now and then while a big folder is being read, not after every file.
            if since_wake >= 200 {
                since_wake = 0;
                if let Some(w) = WAKE.get() {
                    w();
                }
            }
        }
    }
    if CHANGED.load(Ordering::Acquire) {
        if let Some(w) = WAKE.get() {
            w();
        }
    }
}

/// Reads the start of the file only.
fn detect(path: &Path) -> bool {
    let mut head = vec![0u8; 8192];
    let Ok(mut f) = std::fs::File::open(path) else { return false };
    let mut n = 0;
    while n < head.len() {
        match f.read(&mut head[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(_) => return false,
        }
    }
    head.truncate(n);
    detect_bytes(&head)
}

fn detect_bytes(head: &[u8]) -> bool {
    if head.starts_with(b"GIF8") {
        // Animated GIFs carry the NETSCAPE2.0 (or ANIMEXTS1.0) looping block before the first frame.
        return find(head, b"NETSCAPE2.0") || find(head, b"ANIMEXTS1.0");
    }
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        // APNG: an acTL chunk before the first IDAT.
        let mut at = 8;
        while at + 8 <= head.len() {
            let len = u32::from_be_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]) as usize;
            let kind = &head[at + 4..at + 8];
            if kind == b"acTL" {
                return true;
            }
            if kind == b"IDAT" {
                return false;
            }
            at = at.saturating_add(12).saturating_add(len);
        }
        return false;
    }
    if head.len() >= 21 && &head[..4] == b"RIFF" && &head[8..12] == b"WEBP" && &head[12..16] == b"VP8X" {
        // The extended header's flags: bit 1 = animation.
        return head[20] & 0x02 != 0;
    }
    false
}

fn find(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::detect_bytes;

    #[test]
    fn recognises_animation_headers() {
        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&[0; 20]);
        assert!(!detect_bytes(&gif));
        gif.extend_from_slice(b"\x21\xFF\x0BNETSCAPE2.0");
        assert!(detect_bytes(&gif));

        let png = |chunk: &[u8; 4]| {
            let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
            v.extend_from_slice(&13u32.to_be_bytes());
            v.extend_from_slice(b"IHDR");
            v.extend_from_slice(&[0; 13 + 4]);
            v.extend_from_slice(&8u32.to_be_bytes());
            v.extend_from_slice(chunk);
            v.extend_from_slice(&[0; 8 + 4]);
            v
        };
        assert!(detect_bytes(&png(b"acTL")));
        assert!(!detect_bytes(&png(b"IDAT")));

        let mut webp = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0".to_vec();
        webp.push(0x02);
        webp.extend_from_slice(&[0; 9]);
        assert!(detect_bytes(&webp));
        webp[20] = 0;
        assert!(!detect_bytes(&webp));
    }
}
