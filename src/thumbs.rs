//! Thumbnails: generated on worker threads, cached on disk (in `.yuva\thumbs` at the root of the file's own drive,
//! except on the system drive), uploaded to the GPU a few at a time. The UI only ever asks "do you have one yet?".

use crate::{files::scan::Wake, model::FileEntry};
use eframe::egui::{ColorImage, Context, TextureHandle, TextureId, TextureOptions, Vec2};
use image::{DynamicImage, RgbaImage};
use std::{
    collections::{HashMap, HashSet},
    io::Write,
    path::{Component, Path, PathBuf},
    sync::{
        mpsc::{channel, Receiver},
        Arc, Condvar, Mutex, OnceLock,
    },
    time::UNIX_EPOCH,
};

pub const THUMB_PX: u32 = 192;
const MAX_TEXTURES: usize = 700;
const WORKERS: usize = 3;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Source {
    Image,
    Video,
    Shell,
}

fn source_of(ext: &str) -> Option<Source> {
    match ext {
        "jpg" | "jpeg" | "jpe" | "png" | "webp" | "gif" | "bmp" | "ico" => Some(Source::Image),
        "webm" | "mp4" | "mkv" | "avi" | "mov" | "m4v" | "wmv" | "flv" | "mpg" | "mpeg" => Some(Source::Video),
        "exe" if cfg!(windows) => Some(Source::Shell),
        _ => None,
    }
}

#[derive(Clone)]
struct Req {
    path: PathBuf,
    source: Source,
    stamp: (u64, u64),
}

struct Done {
    path: PathBuf,
    stamp: (u64, u64),
    img: Option<(usize, usize, Vec<u8>)>,
}

#[derive(Default)]
struct Shared {
    pending: HashMap<PathBuf, (u64, Req)>,
    running: HashSet<PathBuf>,
    on_drive: bool,
}

struct Entry {
    tex: TextureHandle,
    stamp: (u64, u64),
    last_used: u64,
}

pub struct Thumbs {
    shared: Arc<(Mutex<Shared>, Condvar)>,
    rx: Receiver<Done>,
    tex: HashMap<PathBuf, Entry>,
    failed: HashMap<PathBuf, (u64, u64)>,
    frame: u64,
}

impl Thumbs {
    pub fn new(wake: Wake) -> Self {
        let shared = Arc::new((Mutex::new(Shared { on_drive: true, ..Default::default() }), Condvar::new()));
        let (tx, rx) = channel();
        for i in 0..WORKERS {
            let (shared, tx, wake) = (shared.clone(), tx.clone(), wake.clone());
            let _ = std::thread::Builder::new().name(format!("yile-thumb-{i}")).spawn(move || loop {
                let (req, on_drive) = {
                    let (lock, cv) = &*shared;
                    let mut g = lock.lock().unwrap();
                    loop {
                        // Newest request first: that's what is on screen right now.
                        let pick = g.pending.iter().max_by_key(|(_, (frame, _))| *frame).map(|(k, _)| k.clone());
                        if let Some(k) = pick {
                            let (_, req) = g.pending.remove(&k).unwrap();
                            g.running.insert(k);
                            break (req, g.on_drive);
                        }
                        g = cv.wait(g).unwrap();
                    }
                };
                let img = make(&req, on_drive).map(|i| (i.width() as usize, i.height() as usize, i.into_raw()));
                shared.0.lock().unwrap().running.remove(&req.path);
                if tx.send(Done { path: req.path, stamp: req.stamp, img }).is_err() {
                    return;
                }
                wake();
            });
        }
        Self { shared, rx, tex: HashMap::new(), failed: HashMap::new(), frame: 0 }
    }

    pub fn set_on_drive(&self, on_drive: bool) {
        self.shared.0.lock().unwrap().on_drive = on_drive;
    }

    pub fn begin_frame(&mut self) {
        self.frame += 1;
        let f = self.frame;
        self.shared.0.lock().unwrap().pending.retain(|_, (fr, _)| *fr + 2 >= f);
    }

    /// Uploads finished thumbnails (a few per frame so scrolling never hitches).
    pub fn poll(&mut self, ctx: &Context) {
        for _ in 0..8 {
            let Ok(d) = self.rx.try_recv() else { break };
            match d.img {
                Some((w, h, rgba)) => {
                    let image = ColorImage::from_rgba_unmultiplied([w, h], &rgba);
                    let tex = ctx.load_texture(format!("thumb:{}", d.path.display()), image, TextureOptions::LINEAR);
                    self.tex.insert(d.path, Entry { tex, stamp: d.stamp, last_used: self.frame });
                }
                None => {
                    self.failed.insert(d.path, d.stamp);
                }
            }
        }
        if self.rx.try_recv().is_ok() {
            // Can't un-receive; the loop above handles the usual case, so just ask for another frame.
        }
        if self.tex.len() > MAX_TEXTURES {
            let mut order: Vec<(u64, PathBuf)> = self.tex.iter().map(|(k, v)| (v.last_used, k.clone())).collect();
            order.sort();
            for (_, k) in order.into_iter().take(self.tex.len() - MAX_TEXTURES * 4 / 5) {
                self.tex.remove(&k);
            }
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(30));
    }

    pub fn get(&mut self, e: &FileEntry) -> Option<(TextureId, Vec2)> {
        let source = source_of(&e.ext)?;
        let stamp = (e.modified.and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0), e.size);
        if let Some(ent) = self.tex.get_mut(&e.path) {
            if ent.stamp == stamp {
                ent.last_used = self.frame;
                return Some((ent.tex.id(), ent.tex.size_vec2()));
            }
        }
        if self.failed.get(&e.path) == Some(&stamp) {
            return None;
        }
        let (lock, cv) = &*self.shared;
        let mut g = lock.lock().unwrap();
        if g.running.contains(&e.path) {
            return None;
        }
        let frame = self.frame;
        let entry = g.pending.entry(e.path.clone()).or_insert_with(|| (frame, Req { path: e.path.clone(), source, stamp }));
        entry.0 = frame;
        cv.notify_one();
        None
    }

    pub fn wants_thumb(ext: &str) -> bool {
        source_of(ext).is_some()
    }
}

// ---- worker side -------------------------------------------------------------------------------------------------

fn make(req: &Req, on_drive: bool) -> Option<RgbaImage> {
    let dirs = cache_dirs(&req.path, on_drive);
    let key = cache_key(&req.path, req.stamp);
    for d in &dirs {
        for ext in ["jpg", "png"] {
            let f = d.join(&key[..2]).join(format!("{key}.{ext}"));
            if f.is_file() {
                if let Ok(img) = image::open(&f) {
                    return Some(img.to_rgba8());
                }
            }
        }
    }
    let img = generate(req)?;
    for d in &dirs {
        if write_cache(d, &key, &img).is_ok() {
            break;
        }
    }
    Some(img)
}

fn generate(req: &Req) -> Option<RgbaImage> {
    match req.source {
        Source::Image => {
            let reader = image::ImageReader::open(&req.path).ok()?.with_guessed_format().ok()?;
            Some(reader.decode().ok()?.thumbnail(THUMB_PX, THUMB_PX).to_rgba8())
        }
        Source::Video => ffmpeg_frame(&req.path),
        Source::Shell => crate::platform::shell_thumbnail(&req.path, 128),
    }
}

fn ffmpeg() -> Option<&'static PathBuf> {
    static F: OnceLock<Option<PathBuf>> = OnceLock::new();
    F.get_or_init(|| {
        let name = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
        let mut dirs: Vec<PathBuf> = Vec::new();
        if let Some(d) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) {
            dirs.push(d);
        }
        if let Some(path) = std::env::var_os("PATH") {
            dirs.extend(std::env::split_paths(&path));
        }
        dirs.into_iter().map(|d| d.join(name)).find(|p| p.is_file())
    })
    .as_ref()
}

fn ffmpeg_frame(path: &Path) -> Option<RgbaImage> {
    let exe = ffmpeg()?;
    for seek in [Some("1"), None] {
        let mut cmd = std::process::Command::new(exe);
        cmd.args(["-v", "error", "-nostdin"]);
        if let Some(s) = seek {
            cmd.args(["-ss", s]);
        }
        cmd.arg("-i").arg(path).args(["-frames:v", "1", "-vf", "scale=192:192:force_original_aspect_ratio=decrease", "-f", "image2pipe", "-vcodec", "png", "-"]);
        cmd.stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        if let Ok(out) = cmd.output() {
            if !out.stdout.is_empty() {
                if let Ok(img) = image::load_from_memory(&out.stdout) {
                    return Some(img.to_rgba8());
                }
            }
        }
    }
    None
}

fn local_cache_dir() -> PathBuf {
    directories::ProjectDirs::from("", "Yama", "Yile").map(|d| d.cache_dir().join("thumbs")).unwrap_or_else(|| std::env::temp_dir().join("yile-thumbs"))
}

#[cfg(windows)]
pub(crate) fn drive_root(path: &Path) -> Option<PathBuf> {
    let mut it = path.components();
    match (it.next(), it.next()) {
        (Some(Component::Prefix(p)), Some(Component::RootDir)) => Some(PathBuf::from(format!("{}\\", p.as_os_str().to_string_lossy()))),
        _ => None,
    }
}

/// Where thumbnails for `path` live: first entry is where new ones are written, the rest are also searched.
pub fn cache_dirs(path: &Path, on_drive: bool) -> Vec<PathBuf> {
    let local = local_cache_dir();
    #[cfg(windows)]
    if on_drive {
        if let Some(root) = drive_root(path) {
            let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
            if !root.to_string_lossy().trim_end_matches('\\').eq_ignore_ascii_case(system.trim_end_matches('\\')) {
                return vec![root.join(".yuva").join("thumbs"), local];
            }
        }
    }
    let _ = (path, on_drive);
    vec![local]
}

/// Stable (FNV-1a) key from the drive-relative path, size and modification time, so the cache survives a
/// reinstall or a changed drive letter.
pub fn cache_key(path: &Path, stamp: (u64, u64)) -> String {
    let rel: Vec<String> = path.components().filter_map(|c| if let Component::Normal(n) = c { Some(n.to_string_lossy().to_lowercase()) } else { None }).collect();
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in rel.join("/").bytes().chain(stamp.0.to_le_bytes()).chain(stamp.1.to_le_bytes()) {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

fn write_cache(dir: &Path, key: &str, img: &RgbaImage) -> std::io::Result<()> {
    let shard = dir.join(&key[..2]);
    let fresh_yuva = dir.parent().filter(|p| p.file_name().is_some_and(|n| n == ".yuva")).filter(|p| !p.exists()).map(Path::to_path_buf);
    std::fs::create_dir_all(&shard)?;
    if let Some(y) = fresh_yuva {
        crate::platform::hide_path(&y);
    }
    let has_alpha = img.pixels().any(|p| p.0[3] < 250);
    let tmp = shard.join(format!("{key}.tmp"));
    if has_alpha {
        DynamicImage::ImageRgba8(img.clone()).save_with_format(&tmp, image::ImageFormat::Png).map_err(std::io::Error::other)?;
    } else {
        let rgb = DynamicImage::ImageRgba8(img.clone()).to_rgb8();
        let mut f = std::fs::File::create(&tmp)?;
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut f, 85).encode_image(&rgb).map_err(std::io::Error::other)?;
        f.flush()?;
    }
    std::fs::rename(&tmp, shard.join(format!("{key}.{}", if has_alpha { "png" } else { "jpg" })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_stable_and_drive_independent() {
        let a = cache_key(Path::new("/pics/Cat.JPG"), (5, 10));
        assert_eq!(a, cache_key(Path::new("/pics/cat.jpg"), (5, 10)));
        assert_ne!(a, cache_key(Path::new("/pics/cat.jpg"), (6, 10)));
        assert_eq!(a.len(), 16);
    }

    #[test]
    fn generates_and_caches_an_image_thumbnail() {
        let dir = std::env::temp_dir().join(format!("yile-thumb-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("t.png");
        RgbaImage::from_pixel(400, 300, image::Rgba([10, 200, 30, 255])).save(&file).unwrap();
        let req = Req { path: file.clone(), source: Source::Image, stamp: (1, 2) };
        let img = make(&req, false).unwrap();
        assert!(img.width() <= THUMB_PX && img.height() <= THUMB_PX && img.width() > 100);
        let key = cache_key(&file, (1, 2));
        assert!(local_cache_dir().join(&key[..2]).join(format!("{key}.jpg")).exists());
        assert!(make(&req, false).is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
