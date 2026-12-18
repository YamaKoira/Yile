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
pub fn window(ctx: &egui::Context, jobs: &mut Jobs, mut thumbs: Option<&mut crate::thumbs::Thumbs>, cmds: &mut Vec<Cmd>) {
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
fn job_row(ui: &mut Ui, job: &Job, thumbs: &mut Option<&mut crate::thumbs::Thumbs>, cmds: &mut Vec<Cmd>) -> Option<u64> {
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
            ui.add(egui::Label::new(RichText::new(&name).strong()).truncate()).on_hover_text(c.dst.display().to_string());
            if n > 1 {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.label(RichText::new(format!("{} of {n}", i + 1)).small().weak()));
            }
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
