//! The jobs button (toolbar, between the filter and the view button) and the jobs window that drops down from it.

use crate::{
    cmd::Cmd,
    jobs::{format_secs, ButtonState, Job, Jobs},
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

/// The toolbar button. Draws nothing when `state` is Hidden.
pub fn button(ui: &mut Ui, state: ButtonState, open: bool, cmds: &mut Vec<Cmd>) {
    if state == ButtonState::Hidden {
        return;
    }
    let (rect, _) = ui.allocate_exact_size(vec2(30.0, 28.0), Sense::hover());
    let resp = ui.interact(rect, egui::Id::new("yile_tb_jobs"), Sense::click());
    ui.ctx().data_mut(|d| d.insert_temp(rect_id(), rect));
    let v = ui.visuals().clone();
    if open {
        ui.painter().rect_filled(rect, 5.0, theme::select_fill(&v));
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, 5.0, theme::hover_fill(&v));
    }
    let c = rect.center();
    let r = 8.0;
    let accent = theme::accent(v.dark_mode);
    let track = v.weak_text_color().gamma_multiply(0.45);
    let time = ui.input(|i| i.time) as f32;
    let p = ui.painter();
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
            p.circle_stroke(c, r, Stroke::new(2.0, accent));
            p.add(Shape::line(vec![pos2(c.x - 4.0, c.y + 0.5), pos2(c.x - 1.0, c.y + 3.5), pos2(c.x + 4.5, c.y - 3.0)], Stroke::new(2.0, accent)));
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
    if resp.on_hover_text(tip).clicked() {
        cmds.push(Cmd::ToggleJobs);
    }
}

fn arc(p: &egui::Painter, c: egui::Pos2, r: f32, a0: f32, a1: f32, stroke: Stroke) {
    let n = ((a1 - a0).abs() / TAU * 48.0).ceil().max(2.0) as usize;
    let pts: Vec<egui::Pos2> = (0..=n).map(|i| a0 + (a1 - a0) * i as f32 / n as f32).map(|a| pos2(c.x + r * a.cos(), c.y + r * a.sin())).collect();
    p.add(Shape::line(pts, stroke));
}

/// The jobs window under the button: running jobs, then the last few finished ones.
pub fn window(ctx: &egui::Context, jobs: &mut Jobs, cmds: &mut Vec<Cmd>) {
    if !jobs.open {
        return;
    }
    let Some(anchor) = ctx.data(|d| d.get_temp::<Rect>(rect_id())) else {
        jobs.open = false;
        return;
    };
    const W: f32 = 400.0;
    let screen = ctx.content_rect();
    let x = (anchor.right() - W).clamp(screen.left() + 8.0, (screen.right() - W - 8.0).max(screen.left() + 8.0));
    let mut remove = None;
    let mut clear = false;
    let area = egui::Area::new(egui::Id::new("yile_jobs_window")).order(Order::Foreground).fixed_pos(pos2(x, anchor.bottom() + 6.0)).show(ctx, |ui| {
        Frame::popup(ui.style()).inner_margin(10.0).show(ui, |ui| {
            ui.set_width(W - 20.0);
            ui.set_max_height((screen.height() - anchor.bottom() - 40.0).max(200.0));
            if jobs.list.is_empty() {
                ui.label(RichText::new("No file operations in this window yet.").weak());
                return;
            }
            egui::ScrollArea::vertical().max_height((screen.height() - anchor.bottom() - 90.0).max(160.0)).show(ui, |ui| {
                let n = jobs.list.len();
                // Newest first.
                for (i, job) in jobs.list.iter().rev().enumerate() {
                    ui.push_id(job.id, |ui| {
                        if let Some(id) = job_row(ui, job, cmds) {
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
                ui.allocate_ui_with_layout(vec2(ui.available_width(), 20.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("Clear finished").clicked() {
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
    if outside || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        jobs.open = false;
    }
    if jobs.any_running() {
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }
}

/// One job. Returns its id when its ✕ (remove from the list) was clicked.
fn job_row(ui: &mut Ui, job: &Job, cmds: &mut Vec<Cmd>) -> Option<u64> {
    let p = &job.progress;
    let mut removed = None;
    ui.horizontal(|ui| {
        let title = job.title();
        ui.add(egui::Label::new(RichText::new(title).strong()).truncate()).on_hover_text(job.dest.as_deref().map(|d| d.display().to_string()).unwrap_or_default());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if job.running() {
                if icon_button_id(ui, egui::Id::new(("job_cancel", job.id)), Glyph::Close, "Cancel (what's already done stays)", !p.cancelled(), false).clicked() {
                    p.cancel.store(true, Ordering::Relaxed);
                    p.paused.store(false, Ordering::Relaxed);
                }
                let paused = p.paused.load(Ordering::Relaxed);
                if p.phase() == phase::RUNNING && !p.cancelled() {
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
                    if ui.small_button("Open folder").clicked() {
                        cmds.push(Cmd::Navigate(d.clone()));
                        cmds.push(Cmd::ToggleJobs);
                    }
                }
            }
        });
    });
    if job.running() {
        let (done, total) = (p.done.load(Ordering::Relaxed), p.total.load(Ordering::Relaxed));
        let f = p.fraction();
        let paused = p.paused.load(Ordering::Relaxed);
        let (line, bar) = match p.phase() {
            phase::PLANNING => ("Looking at the files…".to_owned(), None),
            phase::QUEUED => ("Waiting for another copy to the same drive to finish".to_owned(), None),
            phase::CONFLICTS => ("Waiting for you: some names already exist".to_owned(), None),
            _ if p.cancelled() => ("Cancelling…".to_owned(), Some(f)),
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
        let current = p.current.lock().map(|c| c.clone()).unwrap_or_default();
        if !current.is_empty() && p.phase() == phase::RUNNING {
            ui.add(egui::Label::new(RichText::new(current).small().weak()).truncate());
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
        if end.errors.is_empty() && !end.cancelled && took >= 1.0 {
            line = format!("Done in {}", format_secs(took));
        }
        ui.label(RichText::new(line).small().color(col));
        if !end.errors.is_empty() {
            egui::CollapsingHeader::new(RichText::new(format!("{} problem(s)", end.errors.len())).small()).id_salt("errors").show(ui, |ui| {
                for (path, why) in end.errors.iter().take(200) {
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string());
                    ui.label(RichText::new(format!("{name}: {why}")).small()).on_hover_text(path.display().to_string());
                }
                if end.errors.len() > 200 {
                    ui.label(RichText::new(format!("…and {} more", end.errors.len() - 200)).small().weak());
                }
            });
        }
    }
    removed
}
