//! Thumbnails: generated on worker threads, cached on disk (in `.ycore\thumbs` at the root of the file's own drive,
//! except on the system drive), uploaded to the GPU a few at a time. The UI only ever asks "do you have one yet?".

use crate::{files::scan::Wake, model::FileEntry};
use eframe::egui::{ColorImage, Context, TextureHandle, TextureId, TextureOptions, Vec2};
use image::{DynamicImage, RgbaImage};
use std::{
    collections::{HashMap, HashSet},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        mpsc::{channel, Receiver},
        Arc, Condvar, Mutex, OnceLock,
    },
    time::{Duration, Instant, UNIX_EPOCH},
};

pub const THUMB_PX: u32 = 256;
const MAX_TEXTURES: usize = 700;
/// At most this many thumbnails are made at once from one spinning disk.
const HDD_AT_ONCE: usize = 2;

/// The drive `path` is on if that's a spinning disk (None: an SSD, or Windows/Linux won't say). Remembered per folder.
fn hdd_drive(cache: &mut HashMap<PathBuf, Option<String>>, path: &Path) -> Option<String> {
    let dir = path.parent()?;
    if let Some(known) = cache.get(dir) {
        return known.clone();
    }
    if cache.len() > 4096 {
        cache.clear();
    }
    let hdd = (crate::platform::is_ssd(dir) == Some(false)).then(|| crate::nav::drive_key(dir));
    cache.insert(dir.to_path_buf(), hdd.clone());
    hdd
}

/// Thumbnail threads: one per core (at least 3, at most 8).
fn workers() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(3, 8)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Source {
    Image,
    Video,
    /// What Windows itself shows (Explorer's thumbnail / icon): .exe icons, and shortcuts' targets with the arrow.
    Shell,
    /// A .desktop launcher's own icon (its Icon= line). On Windows only a picture given by its path can be found
    /// (icon names point into Linux icon themes), otherwise the launcher keeps its drawn icon.
    Desktop,
}

fn source_of(ext: &str) -> Option<Source> {
    match ext {
        "jpg" | "jpeg" | "jpe" | "png" | "webp" | "gif" | "bmp" | "ico" => Some(Source::Image),
        "webm" | "mp4" | "mkv" | "avi" | "mov" | "m4v" | "wmv" | "flv" | "mpg" | "mpeg" => Some(Source::Video),
        "exe" | "lnk" | "url" if cfg!(windows) => Some(Source::Shell),
        "desktop" => Some(Source::Desktop),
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
    /// What's wanted: the frame it was last asked for in, and the order it was drawn in that frame.
    pending: HashMap<PathBuf, (u64, u64, Req)>,
    /// Folders on spinning disks (with their drive), or None for SSDs and unknown: found once per folder.
    hdd: HashMap<PathBuf, Option<String>>,
    running: HashSet<PathBuf>,
    /// Files something else still had open for writing (a copy arriving): tried again after this.
    later: HashMap<PathBuf, Instant>,
    on_drive: bool,
}

// ---- hands off: files a file operation is about to move, copy or delete ----------------------------------------
//
// Reading a file for its thumbnail keeps it open for a moment (ffmpeg for videos: it opens files so they can't be
// moved or deleted meanwhile). A move started right then fails with "the file is in use" and leaves that one file
// behind. So Yile's own operations first mark what they touch: no thumbnail starts there, a running ffmpeg on it is
// stopped, and the operation waits for the rest to let go.

static BUSY: Mutex<Vec<(u64, Vec<PathBuf>)>> = Mutex::new(Vec::new());

fn is_busy(path: &Path) -> bool {
    BUSY.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|(_, ps)| ps.iter().any(|b| path.starts_with(b)))
}

/// Keeps thumbnails away from `paths` (and everything inside them) until dropped.
pub struct HandsOff(u64);

impl Drop for HandsOff {
    fn drop(&mut self) {
        BUSY.lock().unwrap_or_else(|e| e.into_inner()).retain(|(id, _)| *id != self.0);
    }
}

/// Marks `paths` hands-off and waits (a few seconds at most) for thumbnails already being made from anything in
/// them to let go. Keep the result alive for as long as the operation runs.
pub fn let_go(paths: Vec<PathBuf>) -> HandsOff {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let until = Instant::now() + Duration::from_secs(5);
    if let Some(shared) = SHARED.get() {
        BUSY.lock().unwrap_or_else(|e| e.into_inner()).push((id, paths.clone()));
        while Instant::now() < until {
            let busy = shared.0.lock().unwrap_or_else(|e| e.into_inner()).running.iter().any(|r| paths.iter().any(|p| r.starts_with(p)));
            if !busy {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    } else {
        BUSY.lock().unwrap_or_else(|e| e.into_inner()).push((id, paths));
    }
    HandsOff(id)
}

/// The workers' shared state, for let_go (one Thumbs per process).
static SHARED: OnceLock<Arc<(Mutex<Shared>, Condvar)>> = OnceLock::new();

struct Entry {
    tex: TextureHandle,
    stamp: (u64, u64),
    last_used: u64,
    /// When it arrived, for the fade-in.
    born: std::time::Instant,
}

/// Fresh thumbnails fade in over this long instead of popping in.
const FADE: f32 = 0.15;

pub struct Thumbs {
    shared: Arc<(Mutex<Shared>, Condvar)>,
    rx: Receiver<Done>,
    tex: HashMap<PathBuf, Entry>,
    failed: HashMap<PathBuf, (u64, u64)>,
    frame: u64,
    /// How many thumbnails were asked for so far this frame (their order on screen).
    seq: u64,
    /// A finished thumbnail received past this frame's upload budget, uploaded first next frame.
    carry: Option<Done>,
}

impl Thumbs {
    pub fn new(wake: Wake) -> Self {
        let shared = Arc::new((Mutex::new(Shared { on_drive: true, ..Default::default() }), Condvar::new()));
        let _ = SHARED.set(shared.clone());
        let (tx, rx) = channel();
        for i in 0..workers() {
            let (shared, tx, wake) = (shared.clone(), tx.clone(), wake.clone());
            let _ = std::thread::Builder::new().name(format!("yile-thumb-{i}")).spawn(move || loop {
                let (req, on_drive) = {
                    let (lock, cv) = &*shared;
                    let mut g = lock.lock().unwrap();
                    loop {
                        // Files a file operation is working on wait until it's done (they're asked for again).
                        g.pending.retain(|k, _| !is_busy(k));
                        // Newest request first (that's what is on screen right now), top to bottom as drawn. A spinning
                        // disk gets at most two at once: more only makes its head jump between files.
                        let mut on_hdd: HashMap<String, usize> = HashMap::new();
                        let running: Vec<PathBuf> = g.running.iter().cloned().collect();
                        for r in &running {
                            if let Some(d) = hdd_drive(&mut g.hdd, r) {
                                *on_hdd.entry(d).or_default() += 1;
                            }
                        }
                        let mut order: Vec<(u64, u64, PathBuf)> = g.pending.iter().map(|(k, (frame, seq, _))| (*frame, *seq, k.clone())).collect();
                        order.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
                        let pick = order.into_iter().map(|(.., k)| k).find(|k| hdd_drive(&mut g.hdd, k).is_none_or(|d| on_hdd.get(&d).copied().unwrap_or(0) < HDD_AT_ONCE));
                        if let Some(k) = pick {
                            let (.., req) = g.pending.remove(&k).unwrap();
                            g.running.insert(k);
                            break (req, g.on_drive);
                        }
                        g = cv.wait(g).unwrap();
                    }
                };
                // Still being written (a copy arriving): don't hold it open now, try again in a moment.
                if crate::platform::being_written(&req.path) {
                    let mut g = shared.0.lock().unwrap();
                    g.running.remove(&req.path);
                    shared.1.notify_all();
                    g.later.insert(req.path.clone(), Instant::now() + Duration::from_millis(1500));
                    continue;
                }
                // A picture that crashes its decoder costs that one thumbnail, not this worker (and the file would count
                // as "being read" for good, holding up every move of it).
                let img = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| make(&req, on_drive)))
                    .ok()
                    .flatten()
                    .map(|i| (i.width() as usize, i.height() as usize, i.into_raw()));
                shared.0.lock().unwrap().running.remove(&req.path);
                // A worker held back by the spinning-disk limit may go now.
                shared.1.notify_all();
                // Stopped because a file operation wanted it: not a failure, it's asked for again afterwards.
                if img.is_none() && is_busy(&req.path) {
                    continue;
                }
                if tx.send(Done { path: req.path, stamp: req.stamp, img }).is_err() {
                    return;
                }
                wake();
            });
        }
        Self { shared, rx, tex: HashMap::new(), failed: HashMap::new(), frame: 0, seq: 0, carry: None }
    }

    pub fn set_on_drive(&self, on_drive: bool) {
        self.shared.0.lock().unwrap().on_drive = on_drive;
    }

    pub fn begin_frame(&mut self) {
        self.frame += 1;
        let f = self.frame;
        self.seq = 0;
        self.shared.0.lock().unwrap().pending.retain(|_, (fr, ..)| *fr + 2 >= f);
    }

    /// Uploads finished thumbnails (a few per frame so scrolling never hitches).
    pub fn poll(&mut self, ctx: &Context) {
        for _ in 0..8 {
            let Some(d) = self.carry.take().or_else(|| self.rx.try_recv().ok()) else { break };
            match d.img {
                Some((w, h, rgba)) => {
                    let image = ColorImage::from_rgba_unmultiplied([w, h], &rgba);
                    let tex = ctx.load_texture(format!("thumb:{}", d.path.display()), image, TextureOptions::LINEAR);
                    self.tex.insert(d.path, Entry { tex, stamp: d.stamp, last_used: self.frame, born: std::time::Instant::now() });
                }
                None => {
                    self.failed.insert(d.path, d.stamp);
                }
            }
        }
        // Peeking with try_recv would drop a finished thumbnail on the floor; instead stash it for the next frame.
        let got_more = match self.rx.try_recv() {
            Ok(d) => {
                self.carry = Some(d);
                true
            }
            Err(_) => false,
        };
        if self.tex.len() > MAX_TEXTURES {
            // Never ones on screen right now, however many those are (tiny icons on a big screen): they'd be loaded
            // again at once, over and over.
            let mut order: Vec<(u64, PathBuf)> = self.tex.iter().filter(|(_, v)| v.last_used + 3 < self.frame).map(|(k, v)| (v.last_used, k.clone())).collect();
            order.sort();
            for (_, k) in order.into_iter().take(self.tex.len() - MAX_TEXTURES * 4 / 5) {
                self.tex.remove(&k);
            }
        }
        // Workers wake the UI themselves when a thumbnail is done, so only keep a timer while something here still
        // needs frames: a fade-in, uploads left over from this frame, or a "still being written" retry coming due.
        // (An unconditional timer kept Yile redrawing ~30 times a second while idle.)
        let fading = self.tex.values().any(|e| e.born.elapsed().as_secs_f32() < FADE);
        let backlog = got_more;
        let retry = {
            let g = self.shared.0.lock().unwrap();
            g.later.values().min().map(|t| t.saturating_duration_since(std::time::Instant::now()))
        };
        if fading || backlog {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        } else if let Some(d) = retry {
            ctx.request_repaint_after(d + std::time::Duration::from_millis(10));
        }
    }

    /// The thumbnail, its size and how opaque to draw it (fading in when it just arrived).
    pub fn get(&mut self, e: &FileEntry) -> Option<(TextureId, Vec2, f32)> {
        let source = source_of(&e.ext)?;
        let stamp = (e.modified.and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0), e.size);
        if let Some(ent) = self.tex.get_mut(&e.path) {
            if ent.stamp == stamp {
                ent.last_used = self.frame;
                let alpha = (ent.born.elapsed().as_secs_f32() / FADE).min(1.0);
                return Some((ent.tex.id(), ent.tex.size_vec2(), alpha));
            }
        }
        if self.failed.get(&e.path) == Some(&stamp) {
            return None;
        }
        if is_busy(&e.path) {
            return None;
        }
        let (lock, cv) = &*self.shared;
        let mut g = lock.lock().unwrap();
        if g.running.contains(&e.path) {
            return None;
        }
        if let Some(&t) = g.later.get(&e.path) {
            if Instant::now() < t {
                return None;
            }
            g.later.remove(&e.path);
        }
        let (frame, seq) = (self.frame, self.seq);
        self.seq += 1;
        let entry = g.pending.entry(e.path.clone()).or_insert_with(|| (frame, seq, Req { path: e.path.clone(), source, stamp }));
        (entry.0, entry.1) = (frame, seq);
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
    // Windows icons (Source::Shell) are keyed apart from pictures: bumping SHELL_ICONS redraws them all once (as for
    // shortcuts to folders in 0.7.40), without touching the picture thumbnails Yuva shares.
    const SHELL_ICONS: u64 = 1;
    let key = cache_key(&req.path, if req.source == Source::Shell { (req.stamp.0, req.stamp.1 ^ (0x5EED_0000 + SHELL_ICONS)) } else { req.stamp });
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
    // Linux: a thumbnail Dolphin (or another file manager) already made.
    #[cfg(target_os = "linux")]
    if req.source == Source::Image || req.source == Source::Video {
        if let Some(img) = freedesktop_thumbnail(&req.path) {
            for d in &dirs {
                if write_cache(d, &key, &img).is_ok() {
                    break;
                }
            }
            return Some(img);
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

/// Pictures bigger than this get no thumbnail at all (refused from the header, before anything is decoded).
const MAX_PIXELS: u64 = 500_000_000;
/// From this size up a picture counts as huge: only one is decoded at a time, so a folder full of them can't take
/// several GB at once. Normal thumbnails keep flowing on the other workers.
const HUGE_PIXELS: u64 = 60_000_000;
static HUGE: Mutex<()> = Mutex::new(());

fn open_picture(path: &Path) -> Option<image::ImageReader<std::io::BufReader<std::fs::File>>> {
    image::ImageReader::open(path).ok()?.with_guessed_format().ok()
}

/// The shared thumbnail cache (~/.cache/thumbnails/large or x-large, named by the MD5 of the file's URI), if its
/// thumbnail is newer than the file.
#[cfg(target_os = "linux")]
fn freedesktop_thumbnail(path: &Path) -> Option<RgbaImage> {
    use std::os::unix::ffi::OsStrExt;
    let mut uri = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            uri.push(b as char);
        } else {
            uri.push_str(&format!("%{b:02X}"));
        }
    }
    let name = format!("{:x}.png", md5::compute(uri.as_bytes()));
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?
        .join("thumbnails");
    let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
    for size in ["large", "x-large", "xx-large"] {
        let f = base.join(size).join(&name);
        let Ok(meta) = std::fs::metadata(&f) else { continue };
        if meta.modified().is_ok_and(|t| t >= modified) {
            if let Ok(img) = image::open(&f) {
                return Some(if img.width() > THUMB_PX || img.height() > THUMB_PX { img.thumbnail(THUMB_PX, THUMB_PX).to_rgba8() } else { img.to_rgba8() });
            }
        }
    }
    None
}

/// A JPEG decoded straight at 1/2, 1/4 or 1/8 size (whichever still covers THUMB_PX): many times faster than
/// decoding every pixel and shrinking afterwards.
fn scaled_jpeg(path: &Path) -> Option<RgbaImage> {
    let file = std::fs::File::open(path).ok()?;
    let mut dec = jpeg_decoder::Decoder::new(std::io::BufReader::new(file));
    let (w, h) = dec.scale(THUMB_PX as u16, THUMB_PX as u16).ok()?;
    let pixels = dec.decode().ok()?;
    let rgba: Vec<u8> = match dec.info()?.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => pixels.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        jpeg_decoder::PixelFormat::L8 => pixels.iter().flat_map(|&l| [l, l, l, 255]).collect(),
        // CMYK and 16-bit grey: the image crate's way handles those.
        _ => return None,
    };
    let img = RgbaImage::from_raw(w as u32, h as u32, rgba)?;
    Some(if img.width() > THUMB_PX || img.height() > THUMB_PX {
        DynamicImage::ImageRgba8(img).thumbnail(THUMB_PX, THUMB_PX).to_rgba8()
    } else {
        img
    })
}

fn picture_thumbnail(path: &Path) -> Option<RgbaImage> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if matches!(ext.as_str(), "jpg" | "jpeg" | "jpe") {
        if let Some(img) = scaled_jpeg(path) {
            return Some(img);
        }
    }
    let (w, h) = open_picture(path)?.into_dimensions().ok()?;
    let pixels = w as u64 * h as u64;
    if pixels > MAX_PIXELS {
        return None;
    }
    let huge = pixels >= HUGE_PIXELS;
    if huge {
        // Windows' own thumbnailer shrinks JPEGs while reading them: much faster and lighter than decoding it all.
        let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        if matches!(ext.as_str(), "jpg" | "jpeg" | "jpe") {
            if let Some(t) = crate::platform::shell_thumbnail(path, THUMB_PX) {
                return Some(if t.width() > THUMB_PX || t.height() > THUMB_PX {
                    DynamicImage::ImageRgba8(t).thumbnail(THUMB_PX, THUMB_PX).to_rgba8()
                } else {
                    t
                });
            }
        }
    }
    let _one_at_a_time = huge.then(|| HUGE.lock().unwrap_or_else(|e| e.into_inner()));
    let mut reader = open_picture(path)?;
    // The image crate refuses anything over 512 MB by default (a 20000x20000 picture is 1.2-1.6 GB): allow what the
    // cap above lets through, plus room for the decoder's own buffers.
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(pixels * 4 + (256 << 20));
    reader.limits(limits);
    Some(reader.decode().ok()?.thumbnail(THUMB_PX, THUMB_PX).to_rgba8())
}

fn generate(req: &Req) -> Option<RgbaImage> {
    match req.source {
        Source::Image => picture_thumbnail(&req.path),
        Source::Video => ffmpeg_frame(&req.path),
        Source::Shell => shell_picture(&req.path, 128),
        Source::Desktop => desktop_icon(&req.path).and_then(|icon| picture_thumbnail(&icon)),
    }
}

/// What Windows shows for a file (Explorer's thumbnail or icon), with one fix: a shortcut to a folder gets that
/// folder's own icon with a shortcut arrow on it. Windows sometimes hands those out as a blank box (its own Properties
/// dialog shows the same). Also used for the Properties window's picture.
pub fn shell_picture(path: &Path, px: u32) -> Option<RgbaImage> {
    if let Some(target) = crate::platform::shortcut_folder(path) {
        if let Some(mut img) = crate::platform::shell_thumbnail(&target, px) {
            add_shortcut_arrow(&mut img);
            return Some(img);
        }
    }
    crate::platform::shell_thumbnail(path, px)
}

/// Draws Windows' shortcut mark, a small white tile with a curved blue arrow, in the bottom-left corner.
fn add_shortcut_arrow(img: &mut RgbaImage) {
    let (w, h) = img.dimensions();
    let s = (w.min(h) as f32 * 0.42).max(10.0);
    let (x0, y0) = (0.0_f32, h as f32 - s);
    let blend = |img: &mut RgbaImage, x: f32, y: f32, c: [u8; 3], a: f32| {
        let (xi, yi) = (x as i64, y as i64);
        if xi < 0 || yi < 0 || xi >= w as i64 || yi >= h as i64 {
            return;
        }
        let p = img.get_pixel_mut(xi as u32, yi as u32);
        for k in 0..3 {
            p.0[k] = (p.0[k] as f32 * (1.0 - a) + c[k] as f32 * a) as u8;
        }
        p.0[3] = (p.0[3] as f32 + (255.0 - p.0[3] as f32) * a) as u8;
    };
    // The tile, with a thin grey edge.
    let r = s * 0.14;
    for yy in 0..s as u32 {
        for xx in 0..s as u32 {
            let (fx, fy) = (xx as f32 + 0.5, yy as f32 + 0.5);
            let dx = (r - fx).max(fx - (s - r)).max(0.0);
            let dy = (r - fy).max(fy - (s - r)).max(0.0);
            let d = (dx * dx + dy * dy).sqrt() - r; // signed distance to the rounded square
            let inside = (0.5 - d).clamp(0.0, 1.0);
            if inside <= 0.0 {
                continue;
            }
            let edge = (1.0 - (d + 1.2).abs()).clamp(0.0, 1.0);
            blend(img, x0 + xx as f32, y0 + yy as f32, [255, 255, 255], inside);
            blend(img, x0 + xx as f32, y0 + yy as f32, [120, 120, 130], edge * inside);
        }
    }
    // The arrow: a curve from the bottom left up to the right, and its head.
    let blue = [32, 96, 190];
    let thick = (s * 0.075).max(1.1);
    let dot = |img: &mut RgbaImage, cx: f32, cy: f32| {
        let rad = thick;
        let mut yy = cy - rad - 1.0;
        while yy <= cy + rad + 1.0 {
            let mut xx = cx - rad - 1.0;
            while xx <= cx + rad + 1.0 {
                let d = ((xx + 0.5 - cx).powi(2) + (yy + 0.5 - cy).powi(2)).sqrt();
                let a = (rad + 0.5 - d).clamp(0.0, 1.0);
                if a > 0.0 {
                    blend(img, xx, yy, blue, a);
                }
                xx += 1.0;
            }
            yy += 1.0;
        }
    };
    let at = |t: f32, u: f32| (x0 + s * t, y0 + s * u);
    let (ax, ay) = at(0.28, 0.80);
    let (bx, by) = at(0.30, 0.38);
    let (cx, cy) = at(0.74, 0.34);
    for i in 0..=48 {
        let t = i as f32 / 48.0;
        let (x, y) = ((1.0 - t).powi(2) * ax + 2.0 * (1.0 - t) * t * bx + t * t * cx, (1.0 - t).powi(2) * ay + 2.0 * (1.0 - t) * t * by + t * t * cy);
        dot(img, x, y);
    }
    // Head: two strokes back from the tip.
    let (tx, ty) = at(0.80, 0.34);
    for (ex, ey) in [at(0.58, 0.16), at(0.58, 0.52)] {
        for i in 0..=16 {
            let t = i as f32 / 16.0;
            dot(img, tx + (ex - tx) * t, ty + (ey - ty) * t);
        }
    }
}

/// The picture a .desktop launcher names in its Icon= line: a full path, or an icon name looked up the standard way
/// (the hicolor theme in the user's and the system's icon folders, then /usr/share/pixmaps). PNG and the other bitmap
/// formats only: an icon that only comes as SVG has no thumbnail here.
fn desktop_icon(path: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut in_entry = false;
    let mut icon = None;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
        } else if in_entry {
            if let Some(v) = line.strip_prefix("Icon=") {
                icon = Some(v.trim().to_owned());
                break;
            }
        }
    }
    let icon = icon.filter(|i| !i.is_empty())?;
    let as_path = Path::new(&icon);
    if as_path.is_absolute() {
        return as_path.is_file().then(|| as_path.to_path_buf());
    }
    // "Icon=icon.png" next to the launcher (portable apps, extracted AppImages).
    let is_picture = |p: &Path| p.extension().is_some_and(|e| matches!(e.to_string_lossy().to_lowercase().as_str(), "png" | "jpg" | "jpeg" | "bmp" | "ico" | "webp"));
    if is_picture(as_path) {
        if let Some(beside) = path.parent().map(|d| d.join(as_path)).filter(|p| p.is_file()) {
            return Some(beside);
        }
    }
    if cfg!(windows) {
        // Icon names refer to Linux icon themes, which aren't here.
        return None;
    }
    // A name given with its extension ("firefox.png") is looked up without it.
    let icon = if is_picture(as_path) { as_path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or(icon) } else { icon };
    let mut data_dirs: Vec<PathBuf> = Vec::new();
    if let Some(home) = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share"))) {
        data_dirs.push(home);
    }
    let system = std::env::var("XDG_DATA_DIRS").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    data_dirs.extend(system.split(':').filter(|d| !d.is_empty()).map(PathBuf::from));
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(home) = std::env::var_os("HOME") {
        candidates.push(PathBuf::from(home).join(".icons"));
    }
    candidates.extend(data_dirs.iter().map(|d| d.join("icons")));
    for size in ["256x256", "512x512", "128x128", "96x96", "64x64", "48x48", "32x32"] {
        for base in &candidates {
            let p = base.join("hicolor").join(size).join("apps").join(format!("{icon}.png"));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    for base in candidates.iter().chain(data_dirs.iter().map(|d| d.join("pixmaps")).collect::<Vec<_>>().iter()) {
        for ext in ["png", "jpg", "bmp", "ico"] {
            let p = base.join(format!("{icon}.{ext}"));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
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

/// The longest one video thumbnail may take: a file ffmpeg chokes on must not stay open (and unmovable) for good.
const FFMPEG_LIMIT: Duration = Duration::from_secs(15);

fn ffmpeg_frame(path: &Path) -> Option<RgbaImage> {
    let exe = ffmpeg()?;
    for seek in [Some("1"), None] {
        let mut cmd = std::process::Command::new(exe);
        cmd.args(["-v", "error", "-nostdin"]);
        if let Some(s) = seek {
            cmd.args(["-ss", s]);
        }
        cmd.arg("-i").arg(path).args(["-frames:v", "1", "-vf", "scale=192:192:force_original_aspect_ratio=decrease", "-f", "image2pipe", "-vcodec", "png", "-"]);
        cmd.stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).stdout(std::process::Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let Ok(mut child) = cmd.spawn() else { return None };
        // Read its output on the side (a full pipe would stall it), and stop it when a file operation wants the file
        // or it takes too long: while it runs, the video can't be moved or deleted.
        let mut out = child.stdout.take();
        let reader = std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(o) = out.as_mut() {
                let _ = std::io::Read::read_to_end(o, &mut buf);
            }
            buf
        });
        let start = Instant::now();
        let finished = loop {
            match child.try_wait() {
                Ok(Some(_)) => break true,
                Ok(None) if start.elapsed() < FFMPEG_LIMIT && !is_busy(path) => std::thread::sleep(Duration::from_millis(15)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break false;
                }
            }
        };
        let bytes = reader.join().unwrap_or_default();
        if !finished {
            return None;
        }
        if !bytes.is_empty() {
            if let Ok(img) = image::load_from_memory(&bytes) {
                return Some(img.to_rgba8());
            }
        }
    }
    None
}

fn local_cache_dir() -> PathBuf {
    directories::ProjectDirs::from("", "Yama", "Yile").map(|d| d.cache_dir().join("thumbs")).unwrap_or_else(|| std::env::temp_dir().join("yile-thumbs"))
}

/// Where thumbnails for `path` live: first entry is where new ones are written, the rest are also searched.
pub fn cache_dirs(path: &Path, on_drive: bool) -> Vec<PathBuf> {
    let local = local_cache_dir();
    if on_drive {
        if let Some(store) = crate::ycore::dir_for(path) {
            return vec![store.join("thumbs"), local];
        }
    }
    vec![local]
}

/// Stable (FNV-1a) key from the drive-relative path, size and modification time, so the cache survives a
/// reinstall or a changed drive letter.
pub fn cache_key(path: &Path, stamp: (u64, u64)) -> String {
    let rel = crate::ycore::key_parts(path);
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in rel.join("/").bytes().chain(stamp.0.to_le_bytes()).chain(stamp.1.to_le_bytes()) {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

fn write_cache(dir: &Path, key: &str, img: &RgbaImage) -> std::io::Result<()> {
    let shard = dir.join(&key[..2]);
    let fresh_yuva = dir.parent().filter(|p| p.file_name().is_some_and(|n| n == crate::ycore::NAME)).filter(|p| !p.exists()).map(Path::to_path_buf);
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
    #[test]
    fn hands_off_covers_folders_and_ends_when_dropped() {
        let dir = std::env::temp_dir().join("yile-handsoff");
        {
            let _h = let_go(vec![dir.clone()]);
            assert!(is_busy(&dir.join("sub/video.mp4")));
            assert!(!is_busy(&std::env::temp_dir().join("yile-handsoff-other")));
        }
        assert!(!is_busy(&dir.join("sub/video.mp4")));
    }

    #[cfg(not(windows))]
    #[test]
    fn desktop_launchers_find_their_icon() {
        let base = std::env::temp_dir().join(format!("yile-desktop-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let apps = base.join("share/icons/hicolor/48x48/apps");
        std::fs::create_dir_all(&apps).unwrap();
        image::RgbaImage::new(48, 48).save(apps.join("yile-test-app.png")).unwrap();
        // By name, from the hicolor theme under XDG_DATA_HOME (only this test reads that variable).
        std::env::set_var("XDG_DATA_HOME", base.join("share"));
        let by_name = base.join("byname.desktop");
        std::fs::write(&by_name, "[Desktop Entry]\nName=Test\nIcon=yile-test-app\n[Desktop Action x]\nIcon=wrong\n").unwrap();
        assert_eq!(desktop_icon(&by_name), Some(apps.join("yile-test-app.png")));
        assert!(picture_thumbnail(&desktop_icon(&by_name).unwrap()).is_some());
        // A full path.
        let by_path = base.join("bypath.desktop");
        std::fs::write(&by_path, format!("[Desktop Entry]\nIcon={}\n", apps.join("yile-test-app.png").display())).unwrap();
        assert_eq!(desktop_icon(&by_path), Some(apps.join("yile-test-app.png")));
        // Unknown name, or no icon at all.
        std::fs::write(&by_name, "[Desktop Entry]\nIcon=nothing-like-this\n").unwrap();
        assert_eq!(desktop_icon(&by_name), None);
        let _ = std::fs::remove_dir_all(&base);
    }

    use super::*;

    #[test]
    fn keys_are_stable_and_drive_independent() {
        let a = cache_key(Path::new("/pics/Cat.JPG"), (5, 10));
        assert_eq!(a, cache_key(Path::new("/pics/cat.jpg"), (5, 10)));
        assert_ne!(a, cache_key(Path::new("/pics/cat.jpg"), (6, 10)));
        assert_eq!(a.len(), 16);
    }

    #[test]
    fn huge_pictures_get_thumbnails_and_absurd_ones_are_refused() {
        let dir = std::env::temp_dir().join(format!("yile-huge-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // 12000x6000 = 72 MP: over the "huge" line, and over the image crate's default limit as RGBA.
        let big = dir.join("big.png");
        RgbaImage::from_pixel(12000, 6000, image::Rgba([200, 30, 30, 255])).save(&big).unwrap();
        let t = picture_thumbnail(&big).expect("huge picture gets a thumbnail");
        assert_eq!((t.width(), t.height()), (THUMB_PX, THUMB_PX / 2));
        // A PNG header claiming 30000x30000 (900 MP) is refused without reading any pixels.
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];
        png.extend_from_slice(&30000u32.to_be_bytes());
        png.extend_from_slice(&30000u32.to_be_bytes());
        png.extend_from_slice(&[8, 2, 0, 0, 0]);
        let crc = crc32(&png[12..]);
        png.extend_from_slice(&crc.to_be_bytes());
        // An empty image-data chunk and the end marker, so the reader gets as far as the size.
        for name in [b"IDAT", b"IEND"] {
            png.extend_from_slice(&0u32.to_be_bytes());
            png.extend_from_slice(name);
            png.extend_from_slice(&crc32(name).to_be_bytes());
        }
        let absurd = dir.join("absurd.png");
        std::fs::write(&absurd, &png).unwrap();
        assert_eq!(open_picture(&absurd).unwrap().into_dimensions().unwrap(), (30000, 30000));
        assert!(picture_thumbnail(&absurd).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in bytes {
            crc ^= b as u32;
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
            }
        }
        !crc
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

#[cfg(test)]
mod scaled_jpeg_tests {
    #[test]
    fn decodes_small_and_fast() {
        let dir = std::env::temp_dir().join("yile-jpeg-test");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("big.jpg");
        let img = image::RgbImage::from_fn(4000, 3000, |x, y| image::Rgb([(x % 256) as u8, (y % 256) as u8, 128]));
        img.save(&path).unwrap();
        let t = std::time::Instant::now();
        let fast = super::scaled_jpeg(&path).unwrap();
        let fast_time = t.elapsed();
        let t = std::time::Instant::now();
        let _ = image::open(&path).unwrap().thumbnail(256, 256);
        let full_time = t.elapsed();
        assert_eq!(fast.width(), 256);
        assert_eq!(fast.height(), 192);
        eprintln!("scaled {fast_time:?} vs full {full_time:?}");
    }
}
