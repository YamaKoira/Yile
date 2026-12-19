//! The jobs button (toolbar, between the filter and the view button) and the jobs window that drops down from it.

use crate::{
    cmd::Cmd,
    files::engine::Resolution,
    jobs::{format_secs, ButtonState, Job, JobKind, Jobs},
    progress::phase,
    ui::{glyphs::Glyph, theme, util::format_size, widgets::icon_button_id},
};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Frame, Order, Rect, RichText, Sense, Shape, Stroke, Ui};
use std::{f32::consts::TAU, sync::atomic::Ordering};

/// Where the button was drawn this frame, for the window to hang under.
fn rect_id() -> egui::Id {
    egui::Id::new("yile_jobs_button_rect")
}

/// Colour of a job waiting for you (conflicts).
pub fn attention_color() -> Color32 {
    Color32::from_rgb(232, 170, 60)
}

fn fail_color() -> Color32 {
    Color32::from_rgb(226, 96, 96)
}

/// How far the button is in (0 = gone, 1 = fully there): it slides and fades in and out. Also remembers the last
/// state it showed, so it can fade out looking like itself.
pub fn reveal(ctx: &egui::Context, state: ButtonState) -> f32 {
    let id = egui::Id::new("yile_jobs_reveal");
    if state != ButtonState::Hidden {
        ctx.data_mut(|d| d.insert_temp(id, state));
    }
    ctx.animate_bool_with_time(id, state != ButtonState::Hidden, 0.18)
}

/// The toolbar button, `t` of the way in (see [`reveal`]). `done_for`: seconds since the last job ended, for the
/// check mark drawing itself.
pub fn button(ui: &mut Ui, state: ButtonState, t: f32, done_for: f32, open: bool, cmds: &mut Vec<Cmd>) {
    if t <= 0.0 {
        return;
    }
    let state = if state == ButtonState::Hidden { ui.ctx().data(|d| d.get_temp::<ButtonState>(egui::Id::new("yile_jobs_reveal"))).unwrap_or(state) } else { state };
    if state == ButtonState::Hidden {
        return;
    }
    // Slides in from the right while it grows to full width (the filter to its left moves over smoothly).
    let (slot, _) = ui.allocate_exact_size(vec2(30.0 * t, 28.0), Sense::hover());
    let rect = Rect::from_min_size(pos2(slot.left() + (1.0 - t) * 10.0, slot.top()), vec2(30.0, 28.0));
    let resp = ui.interact(slot, egui::Id::new("yile_tb_jobs"), if t >= 1.0 { Sense::click() } else { Sense::hover() });
    ui.ctx().data_mut(|d| d.insert_temp(rect_id(), rect));
    let mut painter = ui.painter().clone();
    painter.set_opacity(t);
    let v = ui.visuals().clone();
    if open {
        painter.rect_filled(rect, 5.0, theme::select_fill(&v));
    } else if resp.hovered() {
        painter.rect_filled(rect, 5.0, theme::hover_fill(&v));
    }
    let c = rect.center();
    let r = 8.0;
    let accent = theme::accent(v.dark_mode);
    let track = v.weak_text_color().gamma_multiply(0.45);
    let time = ui.input(|i| i.time) as f32;
    let p = &painter;
    let tip = match state {
        ButtonState::Running(f) => {
            p.circle_stroke(c, r, Stroke::new(2.5, track));
            arc(p, c, r, -TAU / 4.0, -TAU / 4.0 + TAU * f.max(0.02), Stroke::new(2.5, accent));
            format!("File operations: {:.0}%", f * 100.0)
        }
        ButtonState::Attention => {
            // Pulses: a job is waiting for you.
            let k = 0.55 + 0.45 * (time * 4.0).sin().abs();
            let col = attention_color().gamma_multiply(k);
            p.circle_stroke(c, r, Stroke::new(2.5, col));
            p.text(c, Align2::CENTER_CENTER, "!", FontId::proportional(13.0), col);
            ui.ctx().request_repaint();
            "A file operation is waiting for you".to_owned()
        }
        ButtonState::Done => {
            // The ring closes, then the check mark draws itself.
            let k = (done_for / 0.45).clamp(0.0, 1.0);
            let ring = (k / 0.5).min(1.0);
            arc(p, c, r, -TAU / 4.0, -TAU / 4.0 + TAU * ring.max(0.001), Stroke::new(2.0, accent));
            let tick = ((k - 0.5) / 0.5).clamp(0.0, 1.0);
            if tick > 0.0 {
                let pts = [pos2(c.x - 4.0, c.y + 0.5), pos2(c.x - 1.0, c.y + 3.5), pos2(c.x + 4.5, c.y - 3.0)];
                p.add(Shape::line(partial(&pts, tick), Stroke::new(2.0, accent)));
            }
            if k < 1.0 {
                ui.ctx().request_repaint();
            }
            "File operations: done".to_owned()
        }
        ButtonState::Idle { failed } => {
            let col = if failed { fail_color() } else { v.weak_text_color() };
            p.circle_stroke(c, r, Stroke::new(1.6, col));
            if failed {
                p.text(c, Align2::CENTER_CENTER, "!", FontId::proportional(13.0), col);
            } else {
                // Down arrow into a tray: "transfers".
                p.add(Shape::line(vec![pos2(c.x, c.y - 4.0), pos2(c.x, c.y + 3.0)], Stroke::new(1.6, col)));
                p.add(Shape::line(vec![pos2(c.x - 3.0, c.y), pos2(c.x, c.y + 3.0), pos2(c.x + 3.0, c.y)], Stroke::new(1.6, col)));
            }
            if failed { "Some files couldn't be copied or moved" } else { "File operations" }.to_owned()
        }
        ButtonState::Hidden => unreachable!(),
    };
    if t < 1.0 {
        ui.ctx().request_repaint();
    }
    if resp.on_hover_text(tip).clicked() {
        cmds.push(Cmd::ToggleJobs);
    }
}

/// What the bottom bar needs for its file-operations readout ("minimal" jobs, Settings → Experimental).
pub struct BarReadout<'a> {
    pub jobs: &'a Jobs,
    pub state: ButtonState,
    /// How far in it is (see [`reveal`]).
    pub t: f32,
    pub done_for: f32,
    pub open: bool,
    /// A finished copy / move noted here instead of as a notification, and how old it is (seconds).
    pub note: Option<(&'a str, f32)>,
}

/// How long a note stays in the bottom bar, and how long it takes to fade.
const NOTE_FOR: f32 = 5.0;
const NOTE_FADE: f32 = 0.6;

/// The bottom bar's file-operations readout: one line of text with a thin progress line under it. Drawn in a
/// right-to-left layout (it sits left of the free space). Clicking it opens the jobs window, upwards.
pub fn bar_readout(ui: &mut Ui, r: BarReadout, cmds: &mut Vec<Cmd>) {
    let v = ui.visuals().clone();
    let accent = theme::accent(v.dark_mode);
    let font = FontId::proportional(12.0);
    let time = ui.input(|i| i.time) as f32;
    // What to say, in what colour, with what progress line (None = no line), and whether it opens the window.
    let state = if r.t > 0.0 && r.state == ButtonState::Hidden { ui.ctx().data(|d| d.get_temp::<ButtonState>(egui::Id::new("yile_jobs_reveal"))).unwrap_or(r.state) } else { r.state };
    let (text, color, line, clickable, alpha) = match state {
        _ if r.t <= 0.0 => match r.note {
            Some((note, age)) if age < NOTE_FOR + NOTE_FADE => {
                if age >= NOTE_FOR {
                    ui.ctx().request_repaint();
                } else {
                    ui.ctx().request_repaint_after(std::time::Duration::from_secs_f32(NOTE_FOR - age));
                }
                (note.to_owned(), v.weak_text_color(), None, false, (1.0 - (age - NOTE_FOR).max(0.0) / NOTE_FADE).clamp(0.0, 1.0))
            }
            _ => return,
        },
        ButtonState::Hidden => return,
        ButtonState::Running(f) => (format!("{}  ·  {:.0}%", r.jobs.running_summary(), f * 100.0), v.text_color(), Some((f, accent)), true, r.t),
        ButtonState::Attention => {
            let k = 0.55 + 0.45 * (time * 4.0).sin().abs();
            ui.ctx().request_repaint();
            ("Names already exist: click to choose".to_owned(), attention_color().gamma_multiply(k), Some((1.0, attention_color().gamma_multiply(k))), true, r.t)
        }
        ButtonState::Done => {
            // The line fills up and then fades away while "✔" shows.
            let k = (r.done_for / 0.6).clamp(0.0, 1.0);
            if k < 1.0 {
                ui.ctx().request_repaint();
            }
            (format!("✔  {}", r.jobs.last_finished_title().unwrap_or_else(|| "Done".into())), v.text_color(), Some((1.0, accent.gamma_multiply(1.0 - k))), true, r.t)
        }
        ButtonState::Idle { failed: true } => ("!  Some files couldn't be copied or moved".to_owned(), fail_color(), None, true, r.t),
        ButtonState::Idle { failed: false } => (r.jobs.last_finished_title().unwrap_or_else(|| "File operations".into()), v.weak_text_color(), None, true, r.t),
    };
    let max_w = 340.0;
    let painter = ui.painter().clone();
    let shown = fit_name(&painter, &text, max_w, &font);
    let text_w = painter.layout_no_wrap(shown.clone(), font.clone(), color).size().x;
    let w = text_w + 12.0;
    let (rect, _) = ui.allocate_exact_size(vec2(w, ui.available_height().min(22.0)), Sense::hover());
    let resp = ui.interact(rect, egui::Id::new("yile_status_jobs"), if clickable { Sense::click() } else { Sense::hover() });
    if clickable {
        ui.ctx().data_mut(|d| d.insert_temp(rect_id(), rect));
    }
    let mut p = painter.clone();
    p.set_opacity(alpha);
    if r.open && clickable {
        p.rect_filled(rect, 4.0, theme::select_fill(&v));
    } else if clickable && resp.hovered() {
        p.rect_filled(rect, 4.0, theme::hover_fill(&v));
    }
    let text_rect = Rect::from_center_size(pos2(rect.center().x, rect.center().y - 1.0), vec2(text_w, 14.0));
    p.text(pos2(text_rect.left(), text_rect.center().y), Align2::LEFT_CENTER, &shown, font, color);
    if let Some((f, col)) = line {
        let track = Rect::from_min_size(pos2(text_rect.left(), text_rect.bottom() + 2.0), vec2(text_w, 2.0));
        if state != ButtonState::Done {
            p.rect_filled(track, 1.0, v.weak_text_color().gamma_multiply(0.3));
        }
        p.rect_filled(Rect::from_min_size(track.min, vec2(text_w * f.clamp(0.0, 1.0), 2.0)), 1.0, col);
    }
    if r.t < 1.0 && r.t > 0.0 {
        ui.ctx().request_repaint();
    }
    if clickable {
        let tip = if text != shown { text.clone() } else { "File operations".to_owned() };
        if resp.on_hover_text(tip).clicked() {
            cmds.push(Cmd::ToggleJobs);
        }
    }
}

/// The first `k` (0..1) of a polyline, by length.
fn partial(pts: &[egui::Pos2], k: f32) -> Vec<egui::Pos2> {
    let lens: Vec<f32> = pts.windows(2).map(|w| w[0].distance(w[1])).collect();
    let mut left = lens.iter().sum::<f32>() * k;
    let mut out = vec![pts[0]];
    for (w, len) in pts.windows(2).zip(&lens) {
        if left >= *len {
            out.push(w[1]);
            left -= len;
        } else {
            out.push(w[0] + (w[1] - w[0]) * (left / len.max(0.001)));
            break;
        }
    }
    out
}

fn arc(p: &egui::Painter, c: egui::Pos2, r: f32, a0: f32, a1: f32, stroke: Stroke) {
    let n = ((a1 - a0).abs() / TAU * 48.0).ceil().max(2.0) as usize;
    let pts: Vec<egui::Pos2> = (0..=n).map(|i| a0 + (a1 - a0) * i as f32 / n as f32).map(|a| pos2(c.x + r * a.cos(), c.y + r * a.sin())).collect();
    p.add(Shape::line(pts, stroke));
}

/// The jobs window under the button: running jobs, then the last few finished ones.
pub fn window(ctx: &egui::Context, jobs: &mut Jobs, mut thumbs: Option<&mut crate::thumbs::Thumbs>, cmds: &mut Vec<Cmd>) {
    // Drops down and fades in when it opens; fades back up when it closes.
    let t = ctx.animate_bool_with_time(egui::Id::new("yile_jobs_window_anim"), jobs.open, 0.16);
    if t <= 0.0 {
        return;
    }
    if t < 1.0 {
        ctx.request_repaint();
    }
    let Some(anchor) = ctx.data(|d| d.get_temp::<Rect>(rect_id())) else {
        jobs.open = false;
        return;
    };
    let eased = 1.0 - (1.0 - t).powi(3);
    const W: f32 = 400.0;
    let screen = ctx.content_rect();
    let x = (anchor.right() - W).clamp(screen.left() + 8.0, (screen.right() - W - 8.0).max(screen.left() + 8.0));
    // From the bottom bar ("minimal" jobs) it comes up from below instead of dropping down.
    let up = anchor.center().y > screen.center().y;
    let room = if up { anchor.top() - screen.top() } else { screen.bottom() - anchor.bottom() };
    let (pivot, y) = if up { (Align2::LEFT_BOTTOM, anchor.top() - 6.0 + (1.0 - eased) * 12.0) } else { (Align2::LEFT_TOP, anchor.bottom() + 6.0 - (1.0 - eased) * 12.0) };
    let mut remove = None;
    let mut clear = false;
    let area = egui::Area::new(egui::Id::new("yile_jobs_window"))
        .order(Order::Foreground)
        .pivot(pivot)
        .fixed_pos(pos2(x, y))
        .interactable(jobs.open)
        .show(ctx, |ui| {
        ui.multiply_opacity(eased);
        Frame::popup(ui.style()).inner_margin(10.0).show(ui, |ui| {
            ui.set_width(W - 20.0);
            ui.set_max_height((room - 40.0).max(200.0));
            if jobs.list.is_empty() {
                ui.label(RichText::new("No file operations in this window yet.").weak());
                return;
            }
            egui::ScrollArea::vertical().max_height((room - 90.0).max(160.0)).show(ui, |ui| {
                let n = jobs.list.len();
                // Newest first.
                for (i, job) in jobs.list.iter().rev().enumerate() {
                    ui.push_id(job.id, |ui| {
                        if let Some(id) = job_row(ui, job, &mut thumbs, cmds) {
                            remove = Some(id);
                        }
                    });
                    if i + 1 < n {
                        ui.separator();
                    }
                }
            });
            if jobs.list.iter().any(|j| !j.running()) {
                ui.add_space(4.0);
                ui.allocate_ui_with_layout(vec2(ui.available_width(), 28.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if icon_button_id(ui, egui::Id::new("jobs_clear"), Glyph::Brush, "Clear finished", true, false).clicked() {
                        clear = true;
                    }
                });
            }
        });
    });
    if let Some(id) = remove {
        jobs.remove(id);
    }
    if clear {
        jobs.clear_finished();
    }
    // Closes on Escape or a click anywhere else (the button itself toggles it).
    let outside = ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !area.response.rect.contains(p) && !anchor.contains(p)));
    if jobs.open && (outside || ctx.input(|i| i.key_pressed(egui::Key::Escape))) {
        jobs.close();
    }
    if jobs.any_running() {
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }
}

/// One job. Returns its id when its ✕ (remove from the list) was clicked.
fn job_row(ui: &mut Ui, job: &Job, thumbs: &mut Option<&mut crate::thumbs::Thumbs>, cmds: &mut Vec<Cmd>) -> Option<u64> {
    let p = &job.progress;
    let mut removed = None;
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if job.running() {
                if icon_button_id(ui, egui::Id::new(("job_cancel", job.id)), Glyph::Close, "Cancel (what's already done stays)", !p.cancelled(), false).clicked() {
                    p.cancel.store(true, Ordering::Relaxed);
                    p.paused.store(false, Ordering::Relaxed);
                }
                let paused = p.paused.load(Ordering::Relaxed);
                if p.phase() == phase::RUNNING && !p.cancelled() && job.kind.pausable() {
                    let (g, tip) = if paused { (Glyph::Play, "Resume") } else { (Glyph::Pause, "Pause") };
                    if icon_button_id(ui, egui::Id::new(("job_pause", job.id)), g, tip, true, false).clicked() {
                        p.paused.store(!paused, Ordering::Relaxed);
                    }
                }
            } else {
                if icon_button_id(ui, egui::Id::new(("job_remove", job.id)), Glyph::Close, "Remove from the list", true, false).clicked() {
                    removed = Some(job.id);
                }
                if let Some(d) = &job.dest {
                    if icon_button_id(ui, egui::Id::new(("job_open", job.id)), Glyph::Folder, "Open folder", true, false).clicked() {
                        cmds.push(Cmd::Navigate(d.clone()));
                        cmds.push(Cmd::ToggleJobs);
                    }
                }
            }
            // The title gets what's left of the row (the buttons come first, so a long name never runs under them).
            let (verb, name, tail) = job.title_parts();
            let w = ui.available_width();
            let (rect, resp) = ui.allocate_exact_size(vec2(w, 20.0), Sense::hover());
            title_text(ui, rect, &verb, &name, &tail);
            resp.on_hover_text(format!("{verb}{name}{tail}\n{}", job.dest.as_deref().map(|d| d.display().to_string()).unwrap_or_default()));
        });
    });
    if job.remote.is_some() {
        let text = if job.running() { "From a closed Yile window, finishing in the background" } else { "From a closed Yile window" };
        ui.label(RichText::new(text).small().weak());
    }
    if job.running() {
        let (done, total) = (p.done.load(Ordering::Relaxed), p.total.load(Ordering::Relaxed));
        let f = p.fraction();
        let paused = p.paused.load(Ordering::Relaxed);
        let (line, bar) = match p.phase() {
            phase::PLANNING => {
                let n = p.items_total.load(Ordering::Relaxed);
                (if n == 0 { "Looking at the files…".to_owned() } else { format!("Looking at the files… {n} so far ({})", format_size(total)) }, None)
            }
            phase::COMPARING => (format!("Checking files that are already there: {:.0}%", f * 100.0), Some(f)),
            phase::QUEUED => ("Waiting for another copy to the same drive to finish".to_owned(), None),
            phase::CONFLICTS => {
                let n = job.ask.inner.lock().map(|g| g.conflicts.len()).unwrap_or(0);
                (if n == 1 { "Waiting for you: 1 name already exists".to_owned() } else { format!("Waiting for you: {n} names already exist") }, None)
            }
            _ if p.cancelled() => ("Cancelling…".to_owned(), Some(f)),
            _ if job.kind == JobKind::Download => {
                // The size isn't known beforehand: bytes so far and the speed.
                let mut line = format!("{} so far", format_size(done));
                if let Some(sp) = job.speed() {
                    line.push_str(&format!("  ·  {}/s", format_size(sp as u64)));
                }
                (line, None)
            }
            _ if job.kind == JobKind::Shred => {
                let mut line = format!("{:.0}%", f * 100.0);
                if let Some(left) = job.seconds_left() {
                    line.push_str(&format!("  ·  {} left", format_secs(left)));
                }
                (line, Some(f))
            }
            _ => {
                let items = format!("{} of {} files", p.items_done.load(Ordering::Relaxed), p.items_total.load(Ordering::Relaxed));
                let mut line = format!("{} of {}  ·  {items}", format_size(done), format_size(total));
                if paused {
                    line.push_str("  ·  Paused");
                } else if let Some(sp) = job.speed() {
                    line.push_str(&format!("  ·  {}/s", format_size(sp as u64)));
                    if let Some(left) = job.seconds_left() {
                        line.push_str(&format!("  ·  {} left", format_secs(left)));
                    }
                }
                (line, Some(f))
            }
        };
        match bar {
            Some(f) => {
                let mut pb = egui::ProgressBar::new(f).desired_height(6.0);
                if paused {
                    pb = pb.fill(ui.visuals().weak_text_color());
                }
                ui.add(pb);
            }
            None => {
                ui.add(egui::ProgressBar::new(0.0).desired_height(6.0).animate(p.phase() != phase::CONFLICTS));
            }
        }
        let col = if p.phase() == phase::CONFLICTS { attention_color() } else { ui.visuals().weak_text_color() };
        ui.label(RichText::new(line).small().color(col));
        if p.phase() == phase::CONFLICTS {
            conflict_card(ui, job, thumbs);
        }
        let current = p.current.lock().map(|c| c.clone()).unwrap_or_default();
        if !current.is_empty() && p.phase() == phase::RUNNING && job.kind.pausable() {
            let weak = ui.visuals().weak_text_color();
            name_line(ui, &current, FontId::proportional(11.5), weak);
        }
    } else if let Some(end) = &job.end {
        let col = if !end.errors.is_empty() {
            fail_color()
        } else if end.cancelled {
            attention_color()
        } else {
            ui.visuals().weak_text_color()
        };
        let took = job.ended.map(|e| e.duration_since(job.started).as_secs_f64()).unwrap_or(0.0);
        let mut line = end.text.clone();
        if end.errors.is_empty() && !end.cancelled {
            // "Copied 3 item(s)  ·  1 skipped" -> "Done in 12 s  ·  1 skipped" (the title already says what).
            let rest = line.split_once("  ·  ").map(|(_, r)| format!("  ·  {r}")).unwrap_or_default();
            line = if took >= 1.0 { format!("Done in {}{rest}", format_secs(took)) } else { format!("Done{rest}") };
        }
        ui.label(RichText::new(line).small().color(col));
        if !end.errors.is_empty() {
            egui::CollapsingHeader::new(RichText::new(format!("{} problem(s)", end.errors.len())).small()).id_salt("errors").show(ui, |ui| {
                for (path, why) in end.errors.iter().take(200) {
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string());
                    let line = if name.is_empty() { why.clone() } else { format!("{name}: {why}") };
                    ui.label(RichText::new(line).small()).on_hover_text(path.display().to_string());
                }
                if end.errors.len() > 200 {
                    ui.label(RichText::new(format!("…and {} more", end.errors.len() - 200)).small().weak());
                }
            });
        }
    }
    removed
}

/// The conflict being decided: both files side by side, then Keep both / Replace / Skip.
fn conflict_card(ui: &mut Ui, job: &Job, thumbs: &mut Option<&mut crate::thumbs::Thumbs>) {
    let Ok(mut g) = job.ask.inner.lock() else { return };
    if g.done || g.current >= g.conflicts.len() {
        return;
    }
    let (i, n) = (g.current, g.conflicts.len());
    let c = g.conflicts[i].clone();
    let v = ui.visuals().clone();
    Frame::group(ui.style()).fill(v.faint_bg_color).stroke(Stroke::new(1.0, attention_color().gamma_multiply(0.6))).inner_margin(8.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let name = c.dst.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if n > 1 {
                    ui.label(RichText::new(format!("{} of {n}", i + 1)).small().weak());
                }
                let strong = ui.visuals().strong_text_color();
                name_line(ui, &name, FontId::proportional(14.0), strong).on_hover_text(c.dst.display().to_string());
            });
        });
        let newer = match (c.src_time, c.dst_time) {
            (Some(a), Some(b)) if a > b => Some(true),
            (Some(a), Some(b)) if a < b => Some(false),
            _ => None,
        };
        ui.columns(2, |cols| {
            side(&mut cols[0], "Already there", &c.dst, c.dst_dir, c.dst_size, c.dst_time, newer == Some(false), thumbs);
            side(&mut cols[1], "Incoming", &c.src, c.src_dir, c.src_size, c.src_time, newer == Some(true), thumbs);
        });
        ui.add_space(4.0);
        let mut pick = None;
        ui.horizontal(|ui| {
            if ui.button("Keep both").on_hover_text("The incoming one gets a free name: \"name (2)\"").clicked() {
                pick = Some(Resolution::KeepBoth);
            }
            if ui.button("Replace").on_hover_text("The one already there goes to Yile's trash (Settings can make it delete instead)").clicked() {
                pick = Some(Resolution::Replace);
            }
            if ui.button("Skip").on_hover_text("Leave the one already there; don't copy this one").clicked() {
                pick = Some(Resolution::Skip);
            }
        });
        if n - i > 1 {
            let rest = n - i - 1;
            let label = if rest == 1 { "Do the same for the other one".to_owned() } else { format!("Do the same for the other {rest}") };
            ui.checkbox(&mut g.same_for_rest, label);
        }
        if let Some(r) = pick {
            g.answer(r);
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn side(ui: &mut Ui, label: &str, path: &std::path::Path, is_dir: bool, size: u64, time: Option<std::time::SystemTime>, newer: bool, thumbs: &mut Option<&mut crate::thumbs::Thumbs>) {
    ui.label(RichText::new(label).small().weak());
    let (rect, _) = ui.allocate_exact_size(vec2(64.0, 64.0), Sense::hover());
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = if is_dir { String::new() } else { crate::model::entry::ext_of(&name) };
    let entry = crate::model::entry::FileEntry {
        id: name.clone(),
        key: name.to_lowercase(),
        name,
        path: path.to_path_buf(),
        is_dir,
        is_link: false,
        hidden: false,
        size,
        modified: time,
        ext: ext.clone(),
        origin: None,
        folder: None,
    };
    let thumb = if is_dir { None } else { thumbs.as_deref_mut().and_then(|t| t.get(&entry)) };
    match thumb {
        Some((tex, sz, alpha)) => {
            let scale = (rect.width() / sz.x).min(rect.height() / sz.y);
            let r = Rect::from_center_size(rect.center(), sz * scale);
            ui.painter().image(tex, r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE.gamma_multiply(alpha));
        }
        None => crate::ui::fileicon::paint(ui.painter(), rect.shrink(8.0), crate::ui::fileicon::kind_of(&ext, is_dir), &ext, false),
    }
    if is_dir {
        ui.label(RichText::new("Folder").small());
    } else {
        ui.label(RichText::new(format_size(size)).small());
    }
    let t = crate::ui::util::format_time(time);
    if newer {
        ui.label(RichText::new(format!("{t}  (newer)")).small().color(theme::accent(ui.visuals().dark_mode)));
    } else {
        ui.label(RichText::new(t).small().weak());
    }
}

/// "Copying " + name + " to dst" in `rect`: the name is cut (at the end or in the middle, as in Settings) so the
/// rest stays readable.
fn title_text(ui: &Ui, rect: Rect, verb: &str, name: &str, tail: &str) {
    let font = FontId::proportional(14.0);
    let col = ui.visuals().strong_text_color();
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let width = |t: &str| p.layout_no_wrap(t.to_owned(), font.clone(), col).size().x;
    let (vw, tw) = (width(verb), width(tail));
    let name_w = (rect.width() - vw - tw).max(60.0);
    let y = rect.center().y;
    p.text(pos2(rect.left(), y), Align2::LEFT_CENTER, verb, font.clone(), col);
    let shown = fit_name(&p, name, name_w, &font);
    let nw = width(&shown);
    p.text(pos2(rect.left() + vw, y), Align2::LEFT_CENTER, &shown, font.clone(), col);
    crate::ui::util::text_elided(&p, pos2(rect.left() + vw + nw, y), (rect.width() - vw - nw).max(0.0), tail, font, col);
}

/// A file name cut to `max_w` the way Settings says (end or middle).
fn fit_name(p: &egui::Painter, name: &str, max_w: f32, font: &FontId) -> String {
    let w = |t: &str| p.layout_no_wrap(t.to_owned(), font.clone(), Color32::WHITE).size().x;
    if w(name) <= max_w {
        return name.to_owned();
    }
    if crate::ui::util::middle_ellipsis() {
        return crate::ui::util::shorten_middle(p, name, max_w, font);
    }
    let chars: Vec<char> = name.chars().collect();
    let (mut lo, mut hi) = (0, chars.len());
    while lo < hi {
        let mid = (lo + hi + 1) / 2;
        if w(&(chars[..mid].iter().collect::<String>() + "…")) <= max_w {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    chars[..lo].iter().collect::<String>() + "…"
}

/// A single-line label for a file name (or a line with one in it), cut to the width it gets.
fn name_line(ui: &mut Ui, text: &str, font: FontId, color: Color32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), font.size + 4.0), Sense::hover());
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let shown = fit_name(&p, text, rect.width(), &font);
    p.text(pos2(rect.left(), rect.center().y), Align2::LEFT_CENTER, shown, font, color);
    resp
}
