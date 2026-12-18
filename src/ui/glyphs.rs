use eframe::egui::{pos2, vec2, Color32, Painter, Pos2, Rect, Shape, Stroke};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    Back,
    Forward,
    Up,
    Refresh,
    Details,
    List,
    Icons,
    Split,
    Gear,
    Plus,
    Close,
    ChevronRight,
    ChevronDown,
    Home,
    Drive,
    SortUp,
    SortDown,
    Trash,
    /// A little folder tree: "include subfolders".
    Subfolders,
    /// Magnifier: the filter.
    Search,
    /// Three dots: more (things that didn't fit).
    More,
    Pause,
    Play,
    /// Folder outline: "Open folder".
    Folder,
    /// A brush sweeping: "Clear finished".
    Brush,
}

pub fn paint(p: &Painter, rect: Rect, g: Glyph, color: Color32) {
    let c = rect.center();
    let s = rect.width().min(rect.height());
    let st = Stroke::new((s * 0.085).max(1.4), color);
    let v = |dx: f32, dy: f32| pos2(c.x + dx * s, c.y + dy * s);
    let line = |pts: Vec<Pos2>| p.add(Shape::line(pts, st));
    match g {
        Glyph::Back => {
            line(vec![v(0.32, 0.0), v(-0.32, 0.0)]);
            line(vec![v(-0.06, -0.26), v(-0.32, 0.0), v(-0.06, 0.26)]);
        }
        Glyph::Forward => {
            line(vec![v(-0.32, 0.0), v(0.32, 0.0)]);
            line(vec![v(0.06, -0.26), v(0.32, 0.0), v(0.06, 0.26)]);
        }
        Glyph::Up => {
            line(vec![v(0.0, 0.32), v(0.0, -0.32)]);
            line(vec![v(-0.26, -0.06), v(0.0, -0.32), v(0.26, -0.06)]);
        }
        Glyph::Refresh => {
            let pts: Vec<Pos2> = (0..=20)
                .map(|i| {
                    let a = (50.0 + i as f32 * 13.0).to_radians();
                    v(0.3 * a.cos(), 0.3 * a.sin())
                })
                .collect();
            let a = 310f32.to_radians();
            let e = v(0.3 * a.cos(), 0.3 * a.sin());
            let tangent = vec2(-a.sin(), a.cos());
            let normal = vec2(a.cos(), a.sin());
            line(pts);
            p.add(Shape::convex_polygon(
                vec![e + tangent * (0.16 * s), e + normal * (0.12 * s), e - normal * (0.12 * s)],
                color,
                Stroke::NONE,
            ));
        }
        Glyph::Details => {
            for i in 0..3 {
                let y = -0.25 + 0.25 * i as f32;
                p.circle_filled(v(-0.3, y), s * 0.045, color);
                line(vec![v(-0.15, y), v(0.32, y)]);
            }
        }
        Glyph::List => {
            for i in 0..3 {
                let y = -0.25 + 0.25 * i as f32;
                line(vec![v(-0.32, y), v(0.32, y)]);
            }
        }
        Glyph::Icons => {
            for (dx, dy) in [(-0.2, -0.2), (0.2, -0.2), (-0.2, 0.2), (0.2, 0.2)] {
                p.rect_stroke(Rect::from_center_size(v(dx, dy), vec2(0.28 * s, 0.28 * s)), 2.0, st, eframe::egui::StrokeKind::Middle);
            }
        }
        Glyph::Split => {
            p.rect_stroke(Rect::from_center_size(c, vec2(0.8 * s, 0.6 * s)), 2.0, st, eframe::egui::StrokeKind::Middle);
            line(vec![v(0.0, -0.3), v(0.0, 0.3)]);
        }
        Glyph::Gear => {
            p.circle_stroke(c, s * 0.17, st);
            for i in 0..8 {
                let a = (i as f32 * 45.0).to_radians();
                line(vec![v(0.27 * a.cos(), 0.27 * a.sin()), v(0.38 * a.cos(), 0.38 * a.sin())]);
            }
        }
        Glyph::Plus => {
            line(vec![v(-0.3, 0.0), v(0.3, 0.0)]);
            line(vec![v(0.0, -0.3), v(0.0, 0.3)]);
        }
        Glyph::Folder => {
            line(vec![v(-0.34, -0.22), v(-0.08, -0.22), v(0.0, -0.12), v(0.34, -0.12), v(0.34, 0.26), v(-0.34, 0.26), v(-0.34, -0.22)]);
            line(vec![v(-0.34, -0.04), v(0.34, -0.04)]);
        }
        Glyph::Brush => {
            // Handle going up to the right, bristles fanning out at the bottom left.
            line(vec![v(0.32, -0.34), v(0.02, -0.02)]);
            line(vec![v(0.08, -0.08), v(-0.06, -0.14), v(-0.2, 0.0), v(-0.14, 0.14), v(0.08, -0.08)]);
            line(vec![v(-0.2, 0.0), v(-0.34, 0.3), v(-0.14, 0.14)]);
            line(vec![v(-0.27, 0.07), v(-0.24, 0.26)]);
        }
        Glyph::Pause => {
            line(vec![v(-0.12, -0.24), v(-0.12, 0.24)]);
            line(vec![v(0.12, -0.24), v(0.12, 0.24)]);
        }
        Glyph::Play => {
            line(vec![v(-0.16, -0.26), v(0.24, 0.0), v(-0.16, 0.26), v(-0.16, -0.26)]);
        }
        Glyph::Close => {
            line(vec![v(-0.24, -0.24), v(0.24, 0.24)]);
            line(vec![v(-0.24, 0.24), v(0.24, -0.24)]);
        }
        Glyph::ChevronRight => {
            line(vec![v(-0.1, -0.22), v(0.12, 0.0), v(-0.1, 0.22)]);
        }
        Glyph::ChevronDown => {
            line(vec![v(-0.22, -0.1), v(0.0, 0.12), v(0.22, -0.1)]);
        }
        Glyph::Home => {
            line(vec![v(-0.36, 0.0), v(0.0, -0.34), v(0.36, 0.0)]);
            line(vec![v(-0.26, -0.04), v(-0.26, 0.32), v(0.26, 0.32), v(0.26, -0.04)]);
        }
        Glyph::Drive => {
            p.rect_stroke(Rect::from_center_size(c, vec2(0.8 * s, 0.4 * s)), 3.0, st, eframe::egui::StrokeKind::Middle);
            p.circle_filled(v(0.25, 0.0), s * 0.045, color);
        }
        Glyph::Trash => {
            line(vec![v(-0.3, -0.22), v(0.3, -0.22)]);
            line(vec![v(-0.1, -0.22), v(-0.1, -0.32), v(0.1, -0.32), v(0.1, -0.22)]);
            line(vec![v(-0.22, -0.14), v(-0.17, 0.34), v(0.17, 0.34), v(0.22, -0.14)]);
            line(vec![v(-0.06, -0.04), v(-0.05, 0.24)]);
            line(vec![v(0.06, -0.04), v(0.05, 0.24)]);
        }
        Glyph::SortUp => {
            line(vec![v(-0.18, 0.08), v(0.0, -0.1), v(0.18, 0.08)]);
        }
        Glyph::SortDown => {
            line(vec![v(-0.18, -0.08), v(0.0, 0.1), v(0.18, -0.08)]);
        }
        Glyph::Search => {
            let (cx, cy, r) = (-0.06, -0.06, 0.2);
            let ring: Vec<_> = (0..=20).map(|i| {
                let t = i as f32 / 20.0 * std::f32::consts::TAU;
                v(cx + r * t.cos(), cy + r * t.sin())
            }).collect();
            line(ring);
            line(vec![v(cx + r * 0.72, cy + r * 0.72), v(0.32, 0.32)]);
        }
        Glyph::More => {
            for x in [-0.24, 0.0, 0.24] {
                line(vec![v(x - 0.02, 0.0), v(x + 0.02, 0.0)]);
            }
        }
        Glyph::Subfolders => {
            // Parent box at the top left, a trunk going down, two branches to child boxes.
            let boxed = |x: f32, y: f32, w: f32, h: f32| line(vec![v(x, y), v(x + w, y), v(x + w, y + h), v(x, y + h), v(x, y)]);
            boxed(-0.34, -0.34, 0.3, 0.2);
            line(vec![v(-0.24, -0.14), v(-0.24, 0.24)]);
            line(vec![v(-0.24, 0.0), v(-0.02, 0.0)]);
            line(vec![v(-0.24, 0.24), v(-0.02, 0.24)]);
            boxed(-0.02, -0.08, 0.34, 0.16);
            boxed(-0.02, 0.16, 0.34, 0.16);
        }
    }
}
