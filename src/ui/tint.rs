//! The colours you can choose: Yile's accent, and the one that says "this is an archive".

use eframe::egui::{self, pos2, vec2, Color32, Rect, Sense, Stroke, StrokeKind, Ui};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

pub type Rgb = [u8; 3];

const CHOSEN: u32 = 1 << 24;
static ACCENT: AtomicU32 = AtomicU32::new(0);
static ARCHIVE: AtomicU32 = AtomicU32::new(0);

/// Amber: easy to notice, easier on the eyes than plain yellow.
pub const AMBER: Rgb = [245, 180, 60];

pub const ACCENTS: &[(&str, Rgb)] = &[
    ("Purple", [165, 125, 255]),
    ("Pink", [242, 125, 190]),
    ("Red", [238, 105, 105]),
    ("Orange", [245, 145, 70]),
    ("Yellow", [250, 212, 60]),
    ("Green", [95, 202, 125]),
    ("Teal", [60, 198, 200]),
    ("Gray", [172, 178, 190]),
];

pub const ARCHIVES: &[(&str, Rgb)] =
    &[("Yellow", [255, 226, 40]), ("Orange", [245, 145, 70]), ("Purple", [165, 125, 255]), ("Pink", [242, 125, 190]), ("Green", [95, 202, 125]), ("Teal", [60, 198, 200])];

fn pack(c: Option<Rgb>) -> u32 {
    c.map_or(0, |[r, g, b]| CHOSEN | (r as u32) << 16 | (g as u32) << 8 | b as u32)
}

fn unpack(n: u32) -> Option<Color32> {
    (n & CHOSEN != 0).then(|| Color32::from_rgb((n >> 16) as u8, (n >> 8) as u8, n as u8))
}

pub fn set(accent: Option<Rgb>, archive: Option<Rgb>) {
    ACCENT.store(pack(accent), Relaxed);
    ARCHIVE.store(pack(archive), Relaxed);
}

/// Yours, if you chose one.
pub fn accent(dark: bool) -> Option<Color32> {
    unpack(ACCENT.load(Relaxed)).map(|c| readable(c, dark))
}

pub fn archive(dark: bool) -> Color32 {
    let [r, g, b] = AMBER;
    readable(unpack(ARCHIVE.load(Relaxed)).unwrap_or(Color32::from_rgb(r, g, b)), dark)
}

/// How bright it looks, 0 to 1.
fn bright(c: Color32) -> f32 {
    let one = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * one(c.r()) + 0.7152 * one(c.g()) + 0.0722 * one(c.b())
}

/// The colour itself, or a lighter (on dark) or darker (on light) one if it would hardly show. 3.5 to 1 is what lines
/// and bigger text need.
fn readable(c: Color32, dark: bool) -> Color32 {
    let (back, to) = if dark { (bright(Color32::from_rgb(30, 32, 37)), 255.0) } else { (bright(Color32::from_rgb(243, 244, 246)), 0.0) };
    let enough = |c: Color32| {
        let b = bright(c);
        (b.max(back) + 0.05) / (b.min(back) + 0.05) >= 3.5
    };
    let mix = |c: Color32, to: [f32; 3], t: f32| {
        let one = |v: u8, to: f32| (v as f32 + (to - v as f32) * t).round() as u8;
        Color32::from_rgb(one(c.r(), to[0]), one(c.g(), to[1]), one(c.b(), to[2]))
    };
    // First the same colour, only stronger: straight to white would make a dark purple grey.
    let most = c.r().max(c.g()).max(c.b()).max(1) as f32;
    let strong = if dark { [c.r(), c.g(), c.b()].map(|v| v as f32 * 255.0 / most) } else { [0.0; 3] };
    let end = mix(c, strong, 1.0);
    let steps = (0..=20).map(|i| i as f32 / 20.0);
    steps.clone().map(|t| mix(c, strong, t)).chain(steps.map(|t| mix(end, [to; 3], t))).find(|c| enough(*c)).unwrap_or(c)
}

pub fn hex([r, g, b]: Rgb) -> String {
    format!("#{r:02X}{g:02X}{b:02X}")
}

/// "#A57DFF", "a57dff" or the short "#a7f".
pub fn from_hex(text: &str) -> Option<Rgb> {
    let t = text.trim().trim_start_matches('#');
    if !t.is_ascii() || !t.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let full: String = match t.len() {
        6 => t.into(),
        3 => t.chars().flat_map(|c| [c, c]).collect(),
        _ => return None,
    };
    let n = u32::from_str_radix(&full, 16).ok()?;
    Some([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}

fn dot(ui: &mut Ui, color: Color32, chosen: bool, name: &str) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::click());
    ui.painter().circle_filled(r.center(), 7.0, color);
    if chosen || resp.hovered() {
        let line = if chosen { ui.visuals().text_color() } else { ui.visuals().weak_text_color() };
        ui.painter().circle_stroke(r.center(), 9.0, Stroke::new(1.5, line));
    }
    resp.on_hover_text(name).on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// A row of dots, the usual one first, and a hex code for any other.
pub fn choose(ui: &mut Ui, id: &str, value: &mut Option<Rgb>, usual: (&str, Color32), some: &[(&str, Rgb)]) {
    ui.spacing_mut().item_spacing.x = 3.0;
    if dot(ui, usual.1, value.is_none(), &format!("{} (the usual)", usual.0)) {
        *value = None;
    }
    for (name, rgb) in some {
        if dot(ui, Color32::from_rgb(rgb[0], rgb[1], rgb[2]), *value == Some(*rgb), name) {
            *value = Some(*rgb);
        }
    }
    ui.add_space(5.0);
    // What's being typed isn't a colour yet most of the time, so it has a place of its own.
    let key = ui.id().with((id, "hex"));
    let mut text = ui.data(|d| d.get_temp::<String>(key)).unwrap_or_else(|| value.map(hex).unwrap_or_default());
    let resp = ui.add(egui::TextEdit::singleline(&mut text).desired_width(66.0).char_limit(7).hint_text("#A57DFF"));
    if resp.changed() {
        if let Some(rgb) = from_hex(&text) {
            *value = Some(rgb);
        }
    }
    if resp.has_focus() {
        let bad = !text.trim().is_empty() && from_hex(&text).is_none();
        if bad && text.trim_start_matches('#').len() >= 6 {
            ui.painter().rect_stroke(resp.rect, 3.0, Stroke::new(1.0, Color32::LIGHT_RED), StrokeKind::Outside);
        }
        ui.data_mut(|d| d.insert_temp(key, text));
    } else {
        ui.data_mut(|d| d.remove::<String>(key));
    }
}

/// Around the files of an archive.
pub fn frame(ui: &Ui, rect: Rect, active: bool) {
    let c = archive(ui.visuals().dark_mode).gamma_multiply(if active { 1.0 } else { 0.55 });
    ui.painter().rect_stroke(rect, 0.0, Stroke::new(2.0, c), StrokeKind::Inside);
}

/// "Archive · read-only" at the right end of the path bar, or less if there's no room. Gives how wide it is.
pub fn badge(ui: &Ui, bar: Rect) -> f32 {
    let c = archive(ui.visuals().dark_mode);
    let text = if bar.width() >= 330.0 { "Archive \u{b7} read-only" } else if bar.width() >= 190.0 { "Archive" } else { return 0.0 };
    let galley = ui.painter().layout_no_wrap(text.into(), egui::FontId::proportional(12.0), c);
    let size = galley.size() + vec2(14.0, 6.0);
    let r = Rect::from_min_size(pos2(bar.right() - size.x - 5.0, bar.center().y - size.y / 2.0), size);
    ui.painter().rect_filled(r, 4.0, c.gamma_multiply(0.16));
    ui.painter().galley(r.min + vec2(7.0, 3.0), galley, c);
    size.x + 8.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn always_visible() {
        let [r, g, b] = AMBER;
        // Fine as it is: not touched.
        assert_eq!(readable(Color32::from_rgb(r, g, b), true), Color32::from_rgb(r, g, b));
        // Still purple.
        let p = readable(Color32::from_rgb(32, 16, 64), true);
        assert!(p.b() > p.g() + 60 && p.r() > p.g(), "{p:?}");
        for dark in [true, false] {
            for c in [Color32::BLACK, Color32::WHITE, Color32::from_rgb(20, 20, 90), Color32::from_rgb(255, 226, 40), Color32::from_rgb(30, 32, 37)] {
                let (a, back) = (bright(readable(c, dark)), bright(if dark { Color32::from_rgb(30, 32, 37) } else { Color32::from_rgb(243, 244, 246) }));
                assert!((a.max(back) + 0.05) / (a.min(back) + 0.05) >= 3.5, "{c:?} {dark}");
            }
        }
    }

    #[test]
    fn codes() {
        assert_eq!((from_hex("#A57DFF"), from_hex(" a7f "), from_hex("f5b43c")), (Some([165, 125, 255]), Some([170, 119, 255]), Some(AMBER)));
        assert!(["", "#12", "12345g", "#1234567", "äöå", "-12345"].iter().all(|t| from_hex(t).is_none()));
        assert_eq!(from_hex(&hex([1, 2, 250])), Some([1, 2, 250]));
        assert_eq!((unpack(pack(None)), unpack(pack(Some([0, 0, 0])))), (None, Some(Color32::from_rgb(0, 0, 0))));
    }
}
