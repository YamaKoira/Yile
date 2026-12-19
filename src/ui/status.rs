use crate::{cmd::Cmd, nav::drive_key, platform::DriveInfo, ui::util::format_size, workspace::pane::Pane};
use eframe::egui::{Align, Layout, RichText, Ui};
use std::sync::atomic::Ordering;

/// 12345 -> "12 345" (thin groups read better in a status line).
fn grouped(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push('\u{202F}');
        }
        out.push(c);
    }
    out
}

/// `jobs`: the "minimal" file-operations readout, left of the free space (None: the toolbar button has them).
pub fn show(ui: &mut Ui, pane: &Pane, drives: &[DriveInfo], ops_running: usize, shreds: &[std::sync::Arc<crate::progress::Progress>], jobs: Option<crate::ui::jobs_view::BarReadout>, cmds: &mut Vec<Cmd>) {
    ui.horizontal_centered(|ui| {
        ui.add_space(10.0);
        let l = &pane.listing;
        let mut text = if pane.filter.trim().is_empty() {
            format!("{} items", l.visible_count)
        } else {
            format!("{} matching", l.visible_count)
        };
        if l.hidden_count > 0 {
            text.push_str(&format!("  ·  {} hidden", l.hidden_count));
        }
        if pane.sel_count > 0 {
            text.push_str(&format!("  ·  {} selected", pane.sel_count));
            if pane.sel_bytes > 0 {
                text.push_str(&format!(" ({})", format_size(pane.sel_bytes)));
            }
        }
        ui.label(RichText::new(text).small());
        if let Some(search) = &pane.search {
            let folders = grouped(search.progress.folders.load(Ordering::Relaxed));
            let word = |n: &str| if n == "1" { "folder" } else { "folders" };
            if pane.is_searching() {
                ui.spinner();
                ui.label(RichText::new(format!("Searching… {folders} {}", word(&folders))).small().weak());
                if ui.small_button("Stop").on_hover_text("Stop searching (keeps what was found)").clicked() {
                    cmds.push(Cmd::StopSearch);
                }
            } else {
                let mut done = format!("Searched {folders} {}", word(&folders));
                if search.progress.capped.load(Ordering::Relaxed) {
                    done.push_str(&format!(" (stopped at {} results)", grouped(crate::files::scan::SEARCH_CAP)));
                } else if search.stopped {
                    done.push_str(" (stopped)");
                }
                ui.label(RichText::new(done).small().weak());
            }
        } else if pane.loading {
            ui.label(RichText::new("Loading…").small().weak());
        }
        if let Some((label, fraction)) = crate::progress::combined(shreds) {
            ui.add(eframe::egui::ProgressBar::new(fraction).desired_width(200.0).text(format!("{label} {:.0}%", fraction * 100.0)));
            let tip = if shreds.len() > 1 { "Cancel all of them" } else { "Cancel" };
            if ui.small_button("Cancel").on_hover_text(tip).clicked() {
                for p in shreds {
                    p.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            }
        } else if ops_running > 0 {
            ui.label(RichText::new("Working…").small().weak());
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(10.0);
            if let Some(d) = drives.iter().find(|d| drive_key(&d.path) == drive_key(&pane.dir)) {
                if d.total > 0 {
                    ui.label(RichText::new(format!("{} free of {}", format_size(d.free), format_size(d.total))).small().weak());
                }
            }
            if let Some(r) = jobs {
                ui.add_space(12.0);
                crate::ui::jobs_view::bar_readout(ui, r, cmds);
            }
        });
    });
}
