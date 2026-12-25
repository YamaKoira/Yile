use crate::{cmd::Cmd, nav::drive_key, platform::DriveInfo, selsize::Count, ui::util::format_size, workspace::pane::Pane};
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

/// "1 folder", "1 203 files"
fn amount(n: usize, word: &str) -> String {
    format!("{} {word}{}", grouped(n), if n == 1 { "" } else { "s" })
}

/// "12 folders, 340 files (2.1 GiB)": the size is the files' only, so it stands with them.
fn contents(dirs: usize, files: usize, bytes: u64) -> String {
    let mut parts = Vec::new();
    if dirs > 0 {
        parts.push(amount(dirs, "folder"));
    }
    if files > 0 {
        parts.push(if bytes > 0 { format!("{} ({})", amount(files, "file"), format_size(bytes)) } else { amount(files, "file") });
    }
    if parts.is_empty() { "0 items".into() } else { parts.join(", ") }
}

/// What is selected. `folders`: what the selected folders hold, with the selected files (true: counted to the end).
fn selection(count: usize, dirs: usize, bytes: u64, folders: Option<(Count, bool)>) -> String {
    let files = count - dirs;
    if dirs == 0 {
        let size = if bytes > 0 { format!(" ({})", format_size(bytes)) } else { String::new() };
        return format!("{} selected{size}", grouped(count));
    }
    match folders {
        None => format!("{} selected", contents(dirs, files, bytes)),
        Some((Count { files: 0, unread: 0, .. }, true)) => format!("{} selected (empty)", contents(dirs, files, 0)),
        Some((c, done)) => {
            let more = if done { "" } else { "…" };
            format!("{} selected ({}, {}{more})", contents(dirs, files, 0), format_size(c.bytes), amount(c.files as usize, "file"))
        }
    }
}

/// `folders`: the size of the selected folders, when it's counted. `jobs`: the "minimal" file-operations readout, left of the free space (None: the toolbar button has them).
pub fn show(ui: &mut Ui, pane: &Pane, folders: Option<(Count, bool)>, drives: &[DriveInfo], ops_running: usize, shreds: &[std::sync::Arc<crate::progress::Progress>], jobs: Option<crate::ui::jobs_view::BarReadout>, cmds: &mut Vec<Cmd>) {
    ui.horizontal_centered(|ui| {
        ui.add_space(10.0);
        let l = &pane.listing;
        // With something selected, the folder's own numbers step back to make room.
        let mut text = if pane.sel_count > 0 { amount(l.visible_count, "item") } else { contents(l.dir_count, l.file_count, l.file_bytes) };
        if !pane.filter.trim().is_empty() {
            text.push_str(" matching");
        }
        if l.hidden_count > 0 {
            text.push_str(&format!("  ·  {} hidden", l.hidden_count));
        }
        if pane.sel_count > 0 {
            text.push_str("  ·  ");
            text.push_str(&selection(pane.sel_count, pane.sel_dirs, pane.sel_bytes, folders));
        }
        let label = ui.label(RichText::new(text).small());
        if let Some((c, _)) = folders.filter(|(c, _)| pane.sel_dirs > 0 && c.unread > 0) {
            label.on_hover_text(format!("{} couldn't be read, so it's more than this", amount(c.unread as usize, "folder")));
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_size_stands_with_what_it_is_of() {
        assert_eq!(contents(0, 0, 0), "0 items");
        assert_eq!(contents(1, 0, 0), "1 folder");
        assert_eq!(contents(12, 1, 2048), "12 folders, 1 file (2.0 KiB)");
        assert_eq!(selection(3, 0, 2048, None), "3 selected (2.0 KiB)");
        assert_eq!(selection(1, 1, 0, None), "1 folder selected");
        let c = Count { bytes: 4096, files: 1203, unread: 0 };
        assert_eq!(selection(3, 1, 2048, Some((c, true))), "1 folder, 2 files selected (4.0 KiB, 1\u{202F}203 files)");
        assert_eq!(selection(1, 1, 0, Some((Count::default(), true))), "1 folder selected (empty)");
        assert_eq!(selection(1, 1, 0, Some((c, false))), "1 folder selected (4.0 KiB, 1\u{202F}203 files…)");
    }
}
