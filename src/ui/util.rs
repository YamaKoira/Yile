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

/// Shortens `text` to fit `max_w` by cutting the middle ("long na…me.png"), keeping the extension readable.
pub fn shorten_middle(p: &Painter, text: &str, max_w: f32, font: &FontId) -> String {
    use std::{collections::HashMap, sync::Mutex};
    static CACHE: Mutex<Option<HashMap<(String, u32, u32), String>>> = Mutex::new(None);
    // Cheap exit: even at a generous 0.62 em per character it fits.
    if text.chars().count() as f32 * font.size * 0.62 <= max_w || text_width(p, text, font) <= max_w {
        return text.to_owned();
    }
    let key = (text.to_owned(), max_w as u32, font.size.to_bits());
    if let Some(v) = CACHE.lock().unwrap().as_ref().and_then(|c| c.get(&key)) {
        return v.clone();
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
    let result: String = chars[..lo].iter().collect::<String>() + "…" + &tail;
    let mut g = CACHE.lock().unwrap();
    let map = g.get_or_insert_with(HashMap::new);
    if map.len() > 6000 {
        map.clear();
    }
    map.insert(key, result.clone());
    result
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

/// A row whose widgets all sit on the same centre line. egui starts a row (and the little row inside every combo box)
/// as tall as a checkbox, and a combo box is a few pixels taller: the rows grow mid-way, so widgets end up centred on
/// different lines. Making the standard widget height the combo box height for this row keeps everything level.
pub fn level_row<R>(ui: &mut eframe::egui::Ui, add: impl FnOnce(&mut eframe::egui::Ui) -> R) -> R {
    use eframe::egui::TextStyle;
    let text = ui.text_style_height(&TextStyle::Button).max(ui.text_style_height(&TextStyle::Body));
    let height = ui.spacing().interact_size.y.max(text + 2.0 * ui.spacing().button_padding.y);
    let old = ui.spacing().interact_size.y;
    ui.spacing_mut().interact_size.y = height;
    let inner = ui
        .horizontal(|ui| {
            ui.set_min_height(height);
            add(ui)
        })
        .inner;
    ui.spacing_mut().interact_size.y = old;
    inner
}
