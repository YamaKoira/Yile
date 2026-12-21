use crate::specialfolders::Special;
use eframe::egui::{pos2, vec2, Align2, Color32, CornerRadius, FontId, Painter, Rect, Shape, Stroke};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Folder,
    Image,
    Video,
    Audio,
    Archive,
    Document,
    Sheet,
    Slides,
    Pdf,
    Code,
    Text,
    Exe,
    Disk,
    Font,
    Other,
}

pub fn kind_of(ext: &str, is_dir: bool) -> Kind {
    if is_dir {
        return Kind::Folder;
    }
    match ext {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "ico" | "tif" | "tiff" | "avif" | "heic" | "raw" | "psd" => Kind::Image,
        "mp4" | "mkv" | "avi" | "mov" | "webm" | "wmv" | "flv" | "m4v" | "mpg" | "mpeg" => Kind::Video,
        "mp3" | "flac" | "wav" | "ogg" | "oga" | "opus" | "m4a" | "aac" | "wma" | "aiff" | "aif" | "ape" | "wv" | "mka" | "mid" => Kind::Audio,
        "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" | "zst" | "cab" => Kind::Archive,
        "doc" | "docx" | "odt" | "rtf" => Kind::Document,
        "xls" | "xlsx" | "ods" | "csv" => Kind::Sheet,
        "ppt" | "pptx" | "odp" => Kind::Slides,
        "pdf" => Kind::Pdf,
        "rs" | "py" | "js" | "ts" | "c" | "h" | "cpp" | "hpp" | "cs" | "java" | "go" | "html" | "css" | "json" | "toml" | "yaml"
        | "yml" | "xml" | "sh" | "php" | "lua" | "kt" | "sql" => Kind::Code,
        "txt" | "md" | "log" | "ini" | "cfg" | "conf" | "nfo" => Kind::Text,
        "exe" | "msi" | "bat" | "cmd" | "ps1" | "com" | "lnk" | "dll" | "sys" | "desktop" | "appimage" => Kind::Exe,
        "iso" | "img" | "vhd" | "vhdx" | "bin" => Kind::Disk,
        "ttf" | "otf" | "woff" | "woff2" => Kind::Font,
        _ => Kind::Other,
    }
}

fn color(kind: Kind) -> Color32 {
    let c = Color32::from_rgb;
    match kind {
        Kind::Folder => c(240, 184, 64),
        Kind::Image => c(70, 168, 120),
        Kind::Video => c(156, 90, 210),
        Kind::Audio => c(224, 96, 140),
        Kind::Archive => c(196, 140, 70),
        Kind::Document => c(60, 120, 220),
        Kind::Sheet => c(46, 150, 90),
        Kind::Slides => c(224, 110, 50),
        Kind::Pdf => c(214, 64, 64),
        Kind::Code => c(70, 150, 200),
        Kind::Text => c(120, 130, 145),
        Kind::Exe => c(90, 100, 120),
        Kind::Disk => c(130, 110, 170),
        Kind::Font => c(160, 120, 90),
        Kind::Other => c(130, 138, 150),
    }
}

static TINT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Settings > "Folder icons take the folder's color".
pub fn set_tint(on: bool) {
    TINT.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// The colour a folder's built-in icon is drawn in: its own name colour, else the first colour the rules give its
/// name (`name` as shown). None: the usual yellow.
pub fn folder_tint(own: Option<Color32>, path: &std::path::Path, name: &str) -> Option<Color32> {
    if !TINT.load(std::sync::atomic::Ordering::Relaxed) {
        return None;
    }
    own.or_else(|| crate::colorrules::style_for(path, name, true).and_then(|s| s.first_color()))
}

pub fn paint(p: &Painter, rect: Rect, kind: Kind, ext: &str, dim: bool) {
    paint_ex(p, rect, kind, ext, dim, false);
}

/// Like `paint`; a folder with `loose` files directly inside gets a sheet of paper sticking out of it.
pub fn paint_ex(p: &Painter, rect: Rect, kind: Kind, ext: &str, dim: bool, loose: bool) {
    let a = if dim { 0.45 } else { 1.0 };
    let m = |c: Color32| c.gamma_multiply(a);
    if kind == Kind::Folder {
        return paint_folder(p, rect, dim, loose, None, None);
    }
    let w = rect.width();
    let h = rect.height();
    let page = Rect::from_center_size(rect.center(), vec2(w * 0.72, h * 0.92));
    let fold = page.width() * 0.3;
    let fill = m(Color32::from_gray(238));
    p.add(Shape::convex_polygon(
        vec![page.left_top(), pos2(page.right() - fold, page.top()), pos2(page.right(), page.top() + fold), page.right_bottom(), page.left_bottom()],
        fill,
        Stroke::new(1.0_f32, m(Color32::from_gray(150))),
    ));
    p.add(Shape::convex_polygon(
        vec![pos2(page.right() - fold, page.top()), pos2(page.right() - fold, page.top() + fold), pos2(page.right(), page.top() + fold)],
        m(Color32::from_gray(200)),
        Stroke::NONE,
    ));
    let band = Rect::from_min_max(pos2(page.left(), page.bottom() - page.height() * 0.34), page.right_bottom());
    p.rect_filled(band, CornerRadius { sw: 2, se: 2, nw: 0, ne: 0 }, m(color(kind)));
    if w >= 36.0 && !ext.is_empty() {
        let label: String = ext.chars().take(4).collect::<String>().to_uppercase();
        p.text(band.center(), Align2::CENTER_CENTER, label, FontId::proportional((w * 0.17).clamp(8.0, 15.0)), m(Color32::WHITE));
    }
}

/// The built-in folder: in `tint` (a folder's name colour) instead of the usual yellow, and with a usual folder's
/// symbol on its front.
pub fn paint_folder(p: &Painter, rect: Rect, dim: bool, loose: bool, tint: Option<Color32>, special: Option<Special>) {
    let a = if dim { 0.45 } else { 1.0 };
    let m = |c: Color32| c.gamma_multiply(a);
    let w = rect.width();
    let h = rect.height();
    let base = tint.unwrap_or(color(Kind::Folder));
        let r = rect.shrink2(vec2(w * 0.04, h * 0.1));
        let round = CornerRadius::same((w * 0.09).round().clamp(0.0, 255.0) as u8);
        // The tab ends exactly where the back starts (they don't overlap), and the back's top-left corner is square,
        // so the left edge is one straight line and a dimmed (see-through) folder shows no lighter band.
        let back_top = r.top() + r.height() * 0.14;
        let tab = Rect::from_min_max(r.min, pos2(r.left() + r.width() * 0.42, back_top));
        // The darker back, fully opaque: tab and back overlap, and a see-through shade showed a lighter band there.
        let back_color = dark(base, 0.72);
        let tab_round = CornerRadius { nw: round.nw, ne: round.ne, sw: 0, se: 0 };
        p.rect_filled(tab, tab_round, m(back_color));
        let back = Rect::from_min_max(pos2(r.left(), back_top), r.max);
        p.rect_filled(back, CornerRadius { nw: 0, ..round }, m(back_color));
        if loose {
            // A sheet of paper between the back and the front, tilted a little and sticking out over the top.
            let (l, rr) = (r.left() + r.width() * 0.2, r.right() - r.width() * 0.16);
            let top = r.top() + r.height() * 0.02;
            let bottom = r.top() + r.height() * 0.55;
            let tilt = r.width() * 0.035;
            p.add(Shape::convex_polygon(
                vec![pos2(l, top + tilt), pos2(rr, top - tilt), pos2(rr, bottom), pos2(l, bottom)],
                m(Color32::from_gray(245)),
                Stroke::new((w * 0.025).clamp(0.6, 1.5), m(Color32::from_gray(140))),
            ));
            if w >= 30.0 {
                // Lines of "text" on the sheet.
                for i in 0..3 {
                    let y = top + r.height() * (0.1 + 0.08 * i as f32);
                    let x2 = if i == 2 { l + (rr - l) * 0.55 } else { rr - (rr - l) * 0.15 };
                    p.line_segment([pos2(l + (rr - l) * 0.15, y), pos2(x2, y - tilt * 0.4)], Stroke::new((w * 0.02).clamp(0.6, 1.4), m(Color32::from_gray(170))));
                }
            }
        }
        let front = Rect::from_min_max(pos2(r.left(), r.top() + r.height() * 0.3), r.max);
        p.rect_filled(front, round, m(base));
        if let Some(sym) = special.filter(|_| w >= 14.0) {
            paint_symbol(p, front, sym, m(dark(base, 0.5)), w);
        }
}

fn dark(c: Color32, f: f32) -> Color32 {
    Color32::from_rgb((c.r() as f32 * f) as u8, (c.g() as f32 * f) as u8, (c.b() as f32 * f) as u8)
}

/// A usual folder's symbol, drawn in `col` in the middle of the folder's front.
fn paint_symbol(p: &Painter, front: Rect, sym: Special, col: Color32, w: f32) {
    let s = front.height() * 0.62;
    let c = front.center() + vec2(0.0, front.height() * 0.04);
    let b = Rect::from_center_size(c, vec2(s, s));
    let st = Stroke::new((w * 0.06).clamp(1.0, 3.5), col);
    let at = |x: f32, y: f32| pos2(b.left() + b.width() * x, b.top() + b.height() * y);
    match sym {
        Special::Home => {
            p.add(Shape::convex_polygon(vec![at(0.5, 0.0), at(1.0, 0.45), at(0.85, 0.45), at(0.85, 1.0), at(0.15, 1.0), at(0.15, 0.45), at(0.0, 0.45)], col, Stroke::NONE));
        }
        Special::Desktop => {
            p.rect_stroke(Rect::from_min_max(at(0.0, 0.08), at(1.0, 0.72)), (w * 0.03).clamp(0.0, 3.0), st, eframe::egui::StrokeKind::Middle);
            p.line_segment([at(0.5, 0.72), at(0.5, 0.95)], st);
            p.line_segment([at(0.25, 0.95), at(0.75, 0.95)], st);
        }
        Special::Documents => {
            for (y, x2) in [(0.15, 1.0), (0.5, 1.0), (0.85, 0.6)] {
                p.line_segment([at(0.0, y), at(x2, y)], st);
            }
        }
        Special::Downloads => {
            p.line_segment([at(0.5, 0.0), at(0.5, 0.72)], st);
            p.add(Shape::convex_polygon(vec![at(0.15, 0.45), at(0.85, 0.45), at(0.5, 0.82)], col, Stroke::NONE));
            p.line_segment([at(0.05, 1.0), at(0.95, 1.0)], st);
        }
        Special::Pictures => {
            p.add(Shape::convex_polygon(vec![at(0.0, 1.0), at(0.38, 0.35), at(0.76, 1.0)], col, Stroke::NONE));
            p.add(Shape::convex_polygon(vec![at(0.45, 1.0), at(0.72, 0.58), at(1.0, 1.0)], col, Stroke::NONE));
            p.circle_filled(at(0.8, 0.18), b.width() * 0.14, col);
        }
        Special::Music => {
            p.circle_filled(at(0.3, 0.82), b.width() * 0.2, col);
            p.line_segment([at(0.48, 0.82), at(0.48, 0.0)], st);
            p.line_segment([at(0.48, 0.02), at(0.9, 0.25)], st);
        }
        Special::Videos => {
            p.add(Shape::convex_polygon(vec![at(0.15, 0.0), at(0.95, 0.5), at(0.15, 1.0)], col, Stroke::NONE));
        }
    }
}

/// A small sheet of paper in the lower right corner of `rect`: "has loose files" on a custom folder icon that only
/// has a Normal picture.
pub fn paint_paper_badge(p: &Painter, rect: Rect, dim: bool) {
    let a = if dim { 0.45 } else { 1.0 };
    let m = |c: Color32| c.gamma_multiply(a);
    let w = (rect.width() * 0.4).max(7.0);
    let h = w * 1.25;
    let page = Rect::from_min_size(pos2(rect.right() - w, rect.bottom() - h), vec2(w, h));
    let fold = w * 0.32;
    p.add(Shape::convex_polygon(
        vec![page.left_top(), pos2(page.right() - fold, page.top()), pos2(page.right(), page.top() + fold), page.right_bottom(), page.left_bottom()],
        m(Color32::from_gray(245)),
        Stroke::new((w * 0.06).clamp(0.7, 1.5), m(Color32::from_gray(110))),
    ));
    p.add(Shape::convex_polygon(
        vec![pos2(page.right() - fold, page.top()), pos2(page.right() - fold, page.top() + fold), pos2(page.right(), page.top() + fold)],
        m(Color32::from_gray(195)),
        Stroke::NONE,
    ));
    if w >= 12.0 {
        for i in 0..3 {
            let y = page.top() + h * (0.42 + 0.16 * i as f32);
            let x2 = if i == 2 { page.left() + w * 0.55 } else { page.right() - w * 0.2 };
            p.line_segment([pos2(page.left() + w * 0.2, y), pos2(x2, y)], Stroke::new((w * 0.05).clamp(0.6, 1.3), m(Color32::from_gray(160))));
        }
    }
}

/// A custom folder picture, fitted into `rect` (aspect kept), with the paper badge when asked.
pub fn paint_custom_folder(p: &Painter, rect: Rect, look: &crate::foldericons::Look, dim: bool) {
    let scale = (rect.width() / look.size.x).min(rect.height() / look.size.y);
    let img = Rect::from_center_size(rect.center(), look.size * scale);
    let tint = if dim { Color32::from_white_alpha(120) } else { Color32::WHITE };
    p.image(look.tex, img, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), tint);
    if look.badge {
        paint_paper_badge(p, rect, dim);
    }
}
