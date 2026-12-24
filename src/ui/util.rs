use crate::settings::Ellipsis;
use chrono::Local;
use eframe::egui::{text::LayoutJob, Align2, Color32, FontId, Painter, Pos2};
use std::time::SystemTime;

pub fn format_size(size: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = size as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{size} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

pub fn format_time(t: Option<SystemTime>) -> String {
    match t {
        Some(t) => chrono::DateTime::<Local>::from(t).format("%Y-%m-%d %H:%M").to_string(),
        None => String::new(),
    }
}

/// Single-line text, left-aligned at `left_center`, cut with an ellipsis at `max_w`.
pub fn text_elided(p: &Painter, left_center: Pos2, max_w: f32, text: &str, font: FontId, color: Color32) {
    if max_w < 8.0 {
        return;
    }
    let mut job = LayoutJob::simple(text.to_owned(), font, color, max_w);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = p.layout_job(job);
    let pos = Pos2::new(left_center.x, left_center.y - galley.size().y / 2.0);
    p.galley(pos, galley, color);
}

/// Single-line text centred horizontally on `top_center`, cut with an ellipsis at `max_w`.
pub fn text_elided_centered(p: &Painter, top_center: Pos2, max_w: f32, text: &str, font: FontId, color: Color32) {
    let mut job = LayoutJob::simple(text.to_owned(), font, color, max_w);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = p.layout_job(job);
    let rect = Align2::CENTER_TOP.anchor_size(top_center, galley.size());
    p.galley(rect.min, galley, color);
}

static MIDDLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn middle_ellipsis() -> bool {
    MIDDLE.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn set_ellipsis(style: Ellipsis) {
    MIDDLE.store(style == Ellipsis::Middle, std::sync::atomic::Ordering::Relaxed);
}

fn text_width(p: &Painter, text: &str, font: &FontId) -> f32 {
    p.layout_no_wrap(text.to_owned(), font.clone(), Color32::WHITE).size().x
}

/// How the middle ellipsis cuts `text` to fit `max_w`: (characters kept at the start, characters kept at the end),
/// with "…" between. None: it fits as it is.
fn middle_split(p: &Painter, text: &str, max_w: f32, font: &FontId) -> Option<(usize, usize)> {
    use std::{collections::HashMap, sync::Mutex};
    static CACHE: Mutex<Option<HashMap<(String, u32, u32), (usize, usize)>>> = Mutex::new(None);
    // Cheap exit: even at a generous 0.62 em per character it fits.
    if text.chars().count() as f32 * font.size * 0.62 <= max_w || text_width(p, text, font) <= max_w {
        return None;
    }
    let key = (text.to_owned(), max_w as u32, font.size.to_bits());
    if let Some(v) = CACHE.lock().unwrap().as_ref().and_then(|c| c.get(&key)) {
        return Some(*v);
    }
    let chars: Vec<char> = text.chars().collect();
    let ext_len = text.rfind('.').map(|i| text[i..].chars().count()).filter(|n| *n <= 8).unwrap_or(0);
    // The extension plus the 5 characters before it stay: "a very long na…ame (2).png", not "…2).png".
    let tail_len = (ext_len + 5).clamp(3, chars.len() / 2);
    let tail: String = chars[chars.len() - tail_len..].iter().collect();
    let (mut lo, mut hi) = (0usize, chars.len().saturating_sub(tail_len));
    while lo < hi {
        let mid = (lo + hi + 1) / 2;
        let cand: String = chars[..mid].iter().collect::<String>() + "…" + &tail;
        if text_width(p, &cand, font) <= max_w {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let mut g = CACHE.lock().unwrap();
    let map = g.get_or_insert_with(HashMap::new);
    if map.len() > 6000 {
        map.clear();
    }
    map.insert(key, (lo, tail_len));
    Some((lo, tail_len))
}

/// Shortens `text` to fit `max_w` by cutting the middle ("long na…me.png"), keeping the extension readable.
pub fn shorten_middle(p: &Painter, text: &str, max_w: f32, font: &FontId) -> String {
    match middle_split(p, text, max_w, font) {
        None => text.to_owned(),
        Some((head, tail)) => {
            let chars: Vec<char> = text.chars().collect();
            chars[..head].iter().chain(std::iter::once(&'…')).chain(&chars[chars.len() - tail..]).collect()
        }
    }
}

/// File names: elided at the end or in the middle, as chosen in Settings.
pub fn name_elided(p: &Painter, left_center: Pos2, max_w: f32, text: &str, font: FontId, color: Color32) {
    if MIDDLE.load(std::sync::atomic::Ordering::Relaxed) {
        let s = shorten_middle(p, text, max_w, &font);
        text_elided(p, left_center, max_w + 40.0, &s, font, color);
    } else {
        text_elided(p, left_center, max_w, text, font, color);
    }
}

pub fn name_elided_centered(p: &Painter, top_center: Pos2, max_w: f32, text: &str, font: FontId, color: Color32) {
    if MIDDLE.load(std::sync::atomic::Ordering::Relaxed) {
        let s = shorten_middle(p, text, max_w, &font);
        text_elided_centered(p, top_center, max_w + 40.0, &s, font, color);
    } else {
        text_elided_centered(p, top_center, max_w, text, font, color);
    }
}

/// How a name is drawn: its base color (the folder's color, or the normal one), the normal text color the rules'
/// "gray" stands for, how faded (1 = not; hidden and cut items are drawn fainter), and the rules' look, if any.
#[derive(Clone)]
pub struct NameLook {
    pub base: Color32,
    pub plain: Color32,
    pub fade: f32,
    pub style: Option<std::sync::Arc<crate::colorrules::NameStyle>>,
}

impl NameLook {
    pub fn new(base: Color32, plain: Color32, style: Option<std::sync::Arc<crate::colorrules::NameStyle>>) -> Self {
        NameLook { base, plain, fade: 1.0, style }
    }

    pub fn faded(mut self, fade: f32) -> Self {
        self.fade = fade;
        self
    }

    fn color(&self, cell: Option<&crate::colorrules::Cell>) -> Color32 {
        use crate::colorrules::Paint;
        let c = match cell.and_then(|c| c.paint) {
            None => self.base,
            Some(Paint::Plain) => self.plain,
            Some(Paint::Color(c)) => c,
        };
        if self.fade < 1.0 { c.gamma_multiply(self.fade) } else { c }
    }
}

/// `text` as a single line in its look, cut with "…" at `max_w`. `middle`: cut the middle instead of the end.
fn look_job(p: &Painter, text: &str, font: FontId, look: &NameLook, max_w: f32, middle: bool) -> LayoutJob {
    use crate::colorrules::Cell;
    use eframe::egui::{text::TextFormat, Stroke};
    let cells: &[Cell] = look.style.as_ref().map(|s| s.cells.as_slice()).unwrap_or(&[]);
    // The look's cells belong to the text as given; a middle cut keeps its start and end cells.
    let (shown, shown_cells): (std::borrow::Cow<str>, Vec<Option<Cell>>) = match middle.then(|| middle_split(p, text, max_w, &font)).flatten() {
        Some((head, tail)) => {
            let chars: Vec<char> = text.chars().collect();
            let n = chars.len();
            let s: String = chars[..head].iter().chain(std::iter::once(&'…')).chain(&chars[n - tail..]).collect();
            let c = (0..head).map(|i| cells.get(i).copied()).chain(std::iter::once(None)).chain((n - tail..n).map(|i| cells.get(i).copied())).collect();
            (s.into(), c)
        }
        None => (text.into(), (0..text.chars().count()).map(|i| cells.get(i).copied()).collect()),
    };
    let mut job = LayoutJob::default();
    job.wrap.max_width = if middle { max_w + 40.0 } else { max_w };
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    // Runs of letters drawn alike go in one section.
    let mut run_start = 0;
    let mut run: Option<(Color32, bool)> = None;
    let flush = |job: &mut LayoutJob, from: usize, to: usize, (color, strike): (Color32, bool)| {
        if from < to {
            let format = TextFormat {
                font_id: font.clone(),
                color,
                strikethrough: if strike { Stroke::new(1.0, color) } else { Stroke::NONE },
                ..Default::default()
            };
            job.append(&shown[from..to], 0.0, format);
        }
    };
    for ((at, _), cell) in shown.char_indices().zip(&shown_cells) {
        let this = (look.color(cell.as_ref()), cell.is_some_and(|c| c.strike));
        if run != Some(this) {
            if let Some(r) = run {
                flush(&mut job, run_start, at, r);
            }
            run = Some(this);
            run_start = at;
        }
    }
    if let Some(r) = run {
        flush(&mut job, run_start, shown.len(), r);
    }
    job
}

/// A name in its look, left-aligned at `left_center`; elided at the end or in the middle, as chosen in Settings
/// (`as_name`), or always at the end (labels such as tab titles).
pub fn look_elided(p: &Painter, left_center: Pos2, max_w: f32, text: &str, font: FontId, look: &NameLook, as_name: bool) {
    if max_w < 8.0 {
        return;
    }
    if look.style.is_none() {
        let color = look.color(None);
        return if as_name { name_elided(p, left_center, max_w, text, font, color) } else { text_elided(p, left_center, max_w, text, font, color) };
    }
    let galley = p.layout_job(look_job(p, text, font, look, max_w, as_name && middle_ellipsis()));
    let pos = Pos2::new(left_center.x, left_center.y - galley.size().y / 2.0);
    p.galley(pos, galley, look.base);
}

/// A label in its look as one line, cut with "…" at the end past `max_w`.
pub fn look_galley(p: &Painter, text: &str, font: FontId, look: &NameLook, max_w: f32) -> std::sync::Arc<eframe::egui::Galley> {
    p.layout_job(look_job(p, text, font, look, max_w, false))
}

/// A name in its look over up to `rows` lines, centred (paint it at the middle of its top edge). It breaks after spaces,
/// dashes and dots where it can; what still doesn't fit is cut as chosen in Settings.
pub fn look_lines(p: &Painter, text: &str, font: FontId, look: &NameLook, max_w: f32, rows: usize) -> std::sync::Arc<eframe::egui::Galley> {
    let lay = |mut job: LayoutJob| {
        job.wrap.max_width = max_w;
        job.wrap.max_rows = rows;
        // One line is filled to its edge; more of them break between words.
        job.wrap.break_anywhere = rows == 1;
        job.halign = eframe::egui::Align::Center;
        p.layout_job(job)
    };
    let whole = lay(look_job(p, text, font.clone(), look, max_w, false));
    if !whole.elided || !middle_ellipsis() {
        return whole;
    }
    // Cut the middle: as little as lets the rest fit (breaking between words leaves some of each line empty).
    for share in [1.0, 0.92, 0.84, 0.76, 0.68] {
        let galley = lay(look_job(p, text, font.clone(), look, max_w * rows as f32 * share, true));
        if !galley.elided {
            return galley;
        }
    }
    whole
}

/// A name in its look, centred on `top_center`, elided as chosen in Settings.
pub fn look_elided_centered(p: &Painter, top_center: Pos2, max_w: f32, text: &str, font: FontId, look: &NameLook) {
    if look.style.is_none() {
        return name_elided_centered(p, top_center, max_w, text, font, look.color(None));
    }
    let galley = p.layout_job(look_job(p, text, font, look, max_w, middle_ellipsis()));
    let rect = Align2::CENTER_TOP.anchor_size(top_center, galley.size());
    p.galley(rect.min, galley, look.base);
}
