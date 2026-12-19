//! Where a copy or move just went: the folder it landed in lights up for a moment in a colour of its own (not the
//! selection's blue, not the hover's grey), so the selection you dragged stays as it was and you still see where the
//! files went. Folder rows and sidebar entries both show it.

use eframe::egui::{Color32, Context, CornerRadius, Id, Painter, Rect, Stroke, StrokeKind};
use std::path::{Path, PathBuf};

const HOLD: f64 = 1.1;
const FADE: f64 = 0.7;

fn key() -> Id {
    Id::new("yile_landed")
}

/// A copy or move into `dest` was started.
pub fn mark(ctx: &Context, dest: &Path) {
    let now = ctx.input(|i| i.time);
    ctx.data_mut(|d| d.insert_temp(key(), (dest.to_path_buf(), now)));
    ctx.request_repaint();
}

/// How strongly `path` shows as landed-in right now (0 = not at all).
pub fn strength(ctx: &Context, path: &Path) -> f32 {
    let Some((p, at)) = ctx.data(|d| d.get_temp::<(PathBuf, f64)>(key())) else {
        return 0.0;
    };
    if p != path {
        return 0.0;
    }
    let age = ctx.input(|i| i.time) - at;
    if age >= HOLD + FADE {
        ctx.data_mut(|d| d.remove::<(PathBuf, f64)>(key()));
        return 0.0;
    }
    ctx.request_repaint();
    if age <= HOLD { 1.0 } else { (1.0 - (age - HOLD) / FADE) as f32 }
}

fn colour(dark: bool) -> Color32 {
    if dark { Color32::from_rgb(88, 204, 140) } else { Color32::from_rgb(30, 150, 85) }
}

/// Paints the landed highlight over `r` (under the row's text).
pub fn paint(p: &Painter, r: Rect, rounding: impl Into<CornerRadius> + Copy, t: f32, dark: bool) {
    if t <= 0.0 {
        return;
    }
    let c = colour(dark);
    p.rect_filled(r, rounding, Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), ((if dark { 52.0 } else { 40.0 }) * t) as u8));
    p.rect_stroke(r, rounding, Stroke::new(1.5_f32, c.gamma_multiply(t)), StrokeKind::Middle);
}
