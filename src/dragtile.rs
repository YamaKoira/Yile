//! `yile --drag <path>...`: carries files from Yarn's download list (in Firefox) into any other program: a browser
//! tab (VirusTotal), Explorer, Yile, a chat app...
//!
//! A web page can't start a real file drag, so Yarn asks yarn-host to start this, while your button is still down
//! on the download. A small window opens under the mouse and follows it. As soon as it's on screen, the press is
//! handed over to it (`platform::take_over_held_button`): from then on it's Yile's ordinary drag-out, Windows'
//! own drag with the file name next to the cursor, and the window steps out of the way. Letting go drops the file.
//!
//! If the button was already up (or the drag is cancelled), the window stays as a tile to drag from. It closes after
//! a drop, with Esc, a right-click or ×, and by itself after a while unused.

use crate::platform::{self, DragOutcome};
use crate::ui::theme;
use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Rect, Sense, Stroke, StrokeKind, Vec2};
use std::path::PathBuf;

const SIZE: [f32; 2] = [320.0, 56.0];
/// Unused this long (seconds) as a tile: close.
const IDLE_CLOSE: f64 = 30.0;

/// The paths after `--drag`, when Yile was started that way.
pub fn paths_from_args() -> Option<Vec<PathBuf>> {
    let mut args = std::env::args_os().skip(1);
    if args.next()? != "--drag" {
        return None;
    }
    let paths: Vec<PathBuf> = args.map(PathBuf::from).filter(|p| p.is_absolute() && p.exists()).collect();
    Some(paths)
}

/// Where the window goes so the mouse is in its middle, in egui points.
fn under_mouse(scale: f32) -> Option<egui::Pos2> {
    let (x, y) = platform::cursor_px()?;
    Some(egui::pos2(x / scale - SIZE[0] / 2.0, y / scale - SIZE[1] / 2.0))
}

pub fn run(paths: Vec<PathBuf>) -> eframe::Result<()> {
    let mut vp = egui::ViewportBuilder::default()
        .with_title("Yile")
        .with_inner_size(SIZE)
        .with_decorations(false)
        .with_resizable(false)
        .with_always_on_top()
        .with_taskbar(false);
    // Born under the mouse (it follows the mouse from the first frame on anyway).
    if let Some(pos) = under_mouse(platform::cursor_scale()) {
        vp = vp.with_position(pos);
    }
    if let Ok(img) = image::load_from_memory(include_bytes!("../assets/yile.png")) {
        let rgba = img.to_rgba8();
        vp = vp.with_icon(egui::IconData { width: rgba.width(), height: rgba.height(), rgba: rgba.into_raw() });
    }
    let options = eframe::NativeOptions { viewport: vp, ..Default::default() };
    eframe::run_native("Yile drag", options, Box::new(move |_cc| Ok(Box::new(DragTile::new(paths)))))
}

#[derive(PartialEq)]
enum Phase {
    /// The button is still down from Yarn: follow the mouse until the window is surely on screen under it.
    Follow,
    /// The press was handed over (at this frame); waiting for it to arrive here.
    Taken(u32),
    /// The press is ours and the window has stepped aside: start Windows' drag.
    Armed,
    /// A tile to drag from.
    Tile(f64),
}

struct DragTile {
    paths: Vec<PathBuf>,
    /// What the drag carries, as Windows shows it next to the cursor.
    label: String,
    is_dir: bool,
    hwnd: isize,
    frames: u32,
    phase: Phase,
    error: Option<(String, f64)>,
}

impl DragTile {
    fn new(paths: Vec<PathBuf>) -> Self {
        let label = match paths.as_slice() {
            [one] => one.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| one.to_string_lossy().into_owned()),
            many => format!("{} items", many.len()),
        };
        let is_dir = paths.len() == 1 && paths[0].is_dir();
        DragTile { paths, label, is_dir, hwnd: 0, frames: 0, phase: Phase::Follow, error: None }
    }

    /// Windows' drag (blocks until it's dropped or cancelled).
    fn drag(&mut self, ctx: &egui::Context) {
        let accent = theme::accent(true);
        let accent = [accent.r(), accent.g(), accent.b()];
        let outcome = platform::native_drag(self.hwnd, &self.paths, &self.label, accent, false);
        // Windows' drag loop ate the button release: tell egui, or the next drag needs a click first.
        let ppp = ctx.pixels_per_point();
        platform::release_stuck_left_button(self.hwnd, (SIZE[0] / 2.0 * ppp) as i32, (SIZE[1] / 2.0 * ppp) as i32);
        let now = ctx.input(|i| i.time);
        match outcome {
            Ok(DragOutcome::Cancelled) => self.become_tile(ctx, now),
            Ok(_) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Err(e) => {
                self.error = Some((e, now));
                self.become_tile(ctx, now);
            }
        }
        ctx.request_repaint();
    }

    /// Back under the mouse, as a tile to drag from.
    fn become_tile(&mut self, ctx: &egui::Context, now: f64) {
        if let Some(pos) = under_mouse(ctx.pixels_per_point()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
        }
        self.phase = Phase::Tile(now);
    }

    fn follow_mouse(&self, ctx: &egui::Context) {
        if let Some(pos) = under_mouse(ctx.pixels_per_point()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
        }
    }
}

impl eframe::App for DragTile {
    fn ui(&mut self, root: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = root.ctx().clone();
        let now = ctx.input(|i| i.time);
        self.frames += 1;
        if self.frames == 1 {
            self.hwnd = platform::window_hwnd(frame);
            if self.paths.is_empty() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
            platform::raise_window();
        }

        match self.phase {
            Phase::Follow => {
                if !platform::left_button_down() {
                    // Let go before we were ready: stay here as a tile.
                    self.become_tile(&ctx, now);
                } else {
                    self.follow_mouse(&ctx);
                    // A few frames in, the window is drawn and sits under the mouse: hand the press over to it.
                    if self.frames >= 4 {
                        platform::raise_window();
                        platform::take_over_held_button();
                        self.phase = Phase::Taken(self.frames);
                    }
                }
                ctx.request_repaint();
            }
            Phase::Taken(at) => {
                if ctx.input(|i| i.pointer.primary_down()) {
                    // The press is ours. Step out of the way (off screen) for one frame, then start the drag:
                    // Windows shows the file name next to the cursor, like any drag from Explorer.
                    ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(-30000.0, -30000.0)));
                    self.phase = Phase::Armed;
                } else if !platform::left_button_down() || self.frames - at > 30 {
                    // Let go meanwhile, or the press never arrived: a tile to drag from.
                    self.become_tile(&ctx, now);
                } else {
                    self.follow_mouse(&ctx);
                }
                ctx.request_repaint();
            }
            Phase::Armed => self.drag(&ctx),
            Phase::Tile(_) => {}
        }

        let rect = root.max_rect();
        let resp = root.interact(rect, egui::Id::new("dragtile"), Sense::click_and_drag());
        let tile_since = match self.phase {
            Phase::Tile(t) => Some(t),
            _ => None,
        };
        if tile_since.is_some() && resp.drag_started() {
            self.drag(&ctx);
        }
        let close = ctx.input(|i| i.key_pressed(egui::Key::Escape)) || resp.secondary_clicked();
        let idle = tile_since.is_some_and(|t| now - t > IDLE_CLOSE && !resp.hovered());
        if close || idle {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if self.error.as_ref().is_some_and(|(_, t)| now - t > 6.0) {
            self.error = None;
        }

        // ---- drawing ----
        let p = root.painter().clone();
        let accent = theme::accent(true);
        p.rect_filled(rect, CornerRadius::same(6), Color32::from_rgb(32, 34, 40));
        let border = if resp.hovered() { accent } else { Color32::from_rgb(70, 74, 84) };
        p.rect_stroke(rect.shrink(0.5), CornerRadius::same(6), Stroke::new(1.0, border), StrokeKind::Inside);
        let icon = Rect::from_min_size(rect.min + Vec2::new(12.0, 12.0), Vec2::new(26.0, 32.0));
        draw_icon(&p, icon, self.is_dir, accent);
        let x = icon.right() + 12.0;
        let close_rect = Rect::from_center_size(egui::pos2(rect.right() - 16.0, rect.top() + 16.0), Vec2::splat(18.0));
        let text_w = close_rect.left() - 6.0 - x;
        let name_rect = Rect::from_min_size(egui::pos2(x, rect.top() + 9.0), Vec2::new(text_w, 20.0));
        put_left(root, name_rect, egui::Label::new(egui::RichText::new(&self.label).color(Color32::from_rgb(230, 232, 236)).size(14.0)).truncate().selectable(false));
        let (sub, color) = match &self.error {
            Some((e, _)) => (e.clone(), Color32::from_rgb(240, 120, 110)),
            None => ("Drag it where you want it  ·  Esc closes".to_string(), Color32::from_rgb(150, 154, 164)),
        };
        let sub_rect = Rect::from_min_size(egui::pos2(x, rect.top() + 30.0), Vec2::new(rect.right() - 10.0 - x, 18.0));
        put_left(root, sub_rect, egui::Label::new(egui::RichText::new(sub).color(color).size(12.0)).truncate().selectable(false));
        let close_hover = resp.hover_pos().is_some_and(|pos| close_rect.contains(pos));
        p.text(close_rect.center(), Align2::CENTER_CENTER, "×", FontId::proportional(16.0), if close_hover { Color32::WHITE } else { Color32::from_rgb(150, 154, 164) });
        if close_hover && resp.clicked() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
}

/// A label in `rect`, left-aligned (`Ui::put` centres it).
fn put_left(ui: &mut egui::Ui, rect: Rect, label: egui::Label) {
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect).layout(layout), |ui| ui.add(label));
}

/// A plain sheet with a folded corner for a file, a folder shape for a folder.
fn draw_icon(p: &egui::Painter, r: Rect, is_dir: bool, accent: Color32) {
    let stroke = Stroke::new(1.5, accent);
    let fill = accent.gamma_multiply(0.18);
    if is_dir {
        let body = Rect::from_min_max(egui::pos2(r.left(), r.top() + 8.0), egui::pos2(r.right() + 4.0, r.bottom() - 4.0));
        let tab = Rect::from_min_size(egui::pos2(r.left(), r.top() + 4.0), Vec2::new(12.0, 6.0));
        p.rect_filled(tab, CornerRadius::same(2), fill);
        p.rect_stroke(tab, CornerRadius::same(2), stroke, StrokeKind::Inside);
        p.rect_filled(body, CornerRadius::same(3), fill);
        p.rect_stroke(body, CornerRadius::same(3), stroke, StrokeKind::Inside);
    } else {
        let fold = 8.0;
        let pts = vec![
            r.left_top(),
            egui::pos2(r.right() - fold, r.top()),
            egui::pos2(r.right(), r.top() + fold),
            r.right_bottom(),
            r.left_bottom(),
        ];
        p.add(egui::Shape::convex_polygon(pts, fill, stroke));
        p.line_segment([egui::pos2(r.right() - fold, r.top()), egui::pos2(r.right() - fold, r.top() + fold)], stroke);
        p.line_segment([egui::pos2(r.right() - fold, r.top() + fold), egui::pos2(r.right(), r.top() + fold)], stroke);
    }
}
