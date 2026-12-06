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
