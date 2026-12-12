//! Shift+F2 / Batch rename…: the rename window, opening in Advanced (rules applied in order) for one or more items, with
//! a live old -> new list. "Simple" gives them all one name ("name (1).ext", "name (2).ext"...). Clashes are marked
//! before anything happens. (Plain F2 on several items renames in place: see `begin_rename`.)

use crate::{
    files::batch::{self, Case, Finder, Item, NumberAt, Problem, Row, Rules},
    ui::dialogs::detached_min,
};
use eframe::egui::{self, Color32, Context, RichText};
use std::path::PathBuf;

pub struct BatchRename {
    items: Vec<Item>,
    name: String,
    pub advanced: bool,
    rules: Rules,
    fresh: bool,
    /// What `rows` were worked out from (simple name or None, the rules).
    worked_out: Option<(Option<String>, Rules)>,
    rows: Vec<Row>,
    regex_error: Option<String>,
}

pub enum Outcome {
    Cancel,
    /// The renames to do (from -> to), in order.
    Apply(Vec<(PathBuf, PathBuf)>),
}

const RED: Color32 = Color32::from_rgb(235, 95, 95);

impl BatchRename {
    pub fn new(items: Vec<Item>, advanced: bool) -> Self {
        let name = items.first().map(|i| batch::split_name(&i.name, i.is_dir).0.to_owned()).unwrap_or_default();
        BatchRename { items, name, advanced, rules: Rules::default(), fresh: true, worked_out: None, rows: Vec::new(), regex_error: None }
    }

    fn refresh(&mut self) {
        let simple = (!self.advanced).then(|| self.name.clone());
        let now = (simple.clone(), self.rules.clone());
        if self.worked_out.as_ref() == Some(&now) {
            return;
        }
        let finder = if self.advanced {
            match Finder::new(&self.rules) {
                Ok(f) => {
                    self.regex_error = None;
                    f
                }
                Err(e) => {
                    self.regex_error = Some(e);
                    Finder::None
                }
            }
        } else {
            self.regex_error = None;
            Finder::None
        };
        let exists = |p: &std::path::Path| std::fs::symlink_metadata(p).is_ok();
        self.rows = batch::plan(&self.items, simple.as_deref(), &self.rules, &finder, &exists);
        self.worked_out = Some(now);
    }

    fn pairs(&self) -> Vec<(PathBuf, PathBuf)> {
        self.items
            .iter()
            .zip(&self.rows)
            .filter(|(it, row)| row.changes(it))
            .map(|(it, row)| (it.path.clone(), it.path.parent().map(|d| d.join(&row.new_name)).unwrap_or_else(|| PathBuf::from(&row.new_name))))
            .collect()
    }
}

fn rules_ui(ui: &mut egui::Ui, r: &mut Rules, regex_error: &Option<String>) {
    let field = |ui: &mut egui::Ui, text: &mut String, hint: &str| {
        ui.add(egui::TextEdit::singleline(text).desired_width(150.0).hint_text(hint));
    };
    egui::Grid::new("yile_batch_rules").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
        ui.label("Remove");
        ui.horizontal(|ui| {
            ui.label("first");
            ui.add(egui::DragValue::new(&mut r.remove_first).range(0..=255));
            ui.label("last");
            ui.add(egui::DragValue::new(&mut r.remove_last).range(0..=255));
            ui.label("characters");
        });
        ui.end_row();

        ui.label("Remove");
        ui.horizontal(|ui| {
            field(ui, &mut r.remove_prefix, "prefix");
            field(ui, &mut r.remove_suffix, "suffix");
        });
        ui.end_row();

        ui.label("Add");
        ui.horizontal(|ui| {
            field(ui, &mut r.add_prefix, "prefix");
            field(ui, &mut r.add_suffix, "suffix");
        });
        ui.end_row();

        ui.label("Find");
        ui.horizontal(|ui| {
            field(ui, &mut r.find, "find");
            field(ui, &mut r.replace, "replace with");
        });
        ui.end_row();

        ui.label("");
        ui.horizontal(|ui| {
            ui.checkbox(&mut r.match_case, "Match case");
            ui.checkbox(&mut r.regex, "Regular expression").on_hover_text(
                "Patterns instead of plain text. Examples:\n\\d+  any run of digits\n^IMG_  IMG_ at the start only\n(\\d+)-(\\d+) with $2-$1  swaps two numbers",
            );
        });
        ui.end_row();
        if let Some(e) = regex_error {
            ui.label("");
            ui.label(RichText::new(e).color(RED).small());
            ui.end_row();
        }

        ui.label("Case");
        egui::ComboBox::from_id_salt("yile_batch_case")
            .selected_text(match r.case {
                Case::Keep => "Keep as is",
                Case::Lower => "lower case",
                Case::Upper => "UPPER CASE",
                Case::Title => "Title Case",
                Case::Sentence => "Sentence case",
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut r.case, Case::Keep, "Keep as is");
                ui.selectable_value(&mut r.case, Case::Lower, "lower case");
                ui.selectable_value(&mut r.case, Case::Upper, "UPPER CASE");
                ui.selectable_value(&mut r.case, Case::Title, "Title Case");
                ui.selectable_value(&mut r.case, Case::Sentence, "Sentence case");
            });
        ui.end_row();

        ui.checkbox(&mut r.numbering, "Number");
        ui.add_enabled_ui(r.numbering, |ui| {
            ui.horizontal(|ui| {
                ui.label("from");
                ui.add(egui::DragValue::new(&mut r.number_start).range(0..=999_999));
                ui.label("digits");
                ui.add(egui::DragValue::new(&mut r.number_digits).range(1..=9));
                ui.label("between");
                ui.add(egui::TextEdit::singleline(&mut r.number_sep).desired_width(36.0));
                egui::ComboBox::from_id_salt("yile_batch_numat")
                    .selected_text(match r.number_at {
                        NumberAt::End => "at the end",
                        NumberAt::Start => "at the start",
                        NumberAt::Replace => "instead of the name",
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut r.number_at, NumberAt::End, "at the end");
                        ui.selectable_value(&mut r.number_at, NumberAt::Start, "at the start");
                        ui.selectable_value(&mut r.number_at, NumberAt::Replace, "instead of the name");
                    });
            });
        });
        ui.end_row();
    });
    ui.label(RichText::new("Rules work top to bottom on the name without its extension.").weak().small());
}

fn preview_ui(ui: &mut egui::Ui, items: &[Item], rows: &[Row], height: f32) {
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        egui::ScrollArea::vertical().max_height(height).auto_shrink([false, false]).show_rows(
            ui,
            ui.text_style_height(&egui::TextStyle::Body) + 4.0,
            rows.len(),
            |ui, range| {
                let half = ((ui.available_width() - 32.0) / 2.0).max(60.0);
                for i in range {
                    let (it, row) = (&items[i], &rows[i]);
                    ui.horizontal(|ui| {
                        let weak = !row.changes(it);
                        let cell = |ui: &mut egui::Ui, text: RichText, tip: &str| {
                            ui.allocate_ui_with_layout(egui::vec2(half, 18.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                ui.set_min_width(half);
                                ui.add(egui::Label::new(text).truncate()).on_hover_text(tip);
                            });
                        };
                        cell(ui, RichText::new(&it.name).weak(), &it.name);
                        // An arrow drawn by hand (fonts don't all have one).
                        let (r, _) = ui.allocate_exact_size(egui::vec2(16.0, 18.0), egui::Sense::hover());
                        let c = ui.visuals().weak_text_color();
                        let (a, b) = (egui::pos2(r.left() + 2.0, r.center().y), egui::pos2(r.right() - 3.0, r.center().y));
                        let stroke = egui::Stroke::new(1.2, c);
                        ui.painter().line_segment([a, b], stroke);
                        ui.painter().line_segment([b, b + egui::vec2(-4.0, -4.0)], stroke);
                        ui.painter().line_segment([b, b + egui::vec2(-4.0, 4.0)], stroke);
                        let mut text = RichText::new(&row.new_name);
                        if weak {
                            text = text.weak();
                        }
                        let tip = match &row.problem {
                            Some(p) => {
                                text = text.color(RED);
                                match p {
                                    Problem::Invalid(e) => e.clone(),
                                    Problem::Twice => "Another item in this batch gets the same name.".into(),
                                    Problem::Taken => "Something else here already has this name.".into(),
                                }
                            }
                            None => row.new_name.clone(),
                        };
                        cell(ui, text, &tip);
                    });
                }
            },
        );
    });
}

/// Draws the dialog. `Some` when it's done.
pub fn show(ctx: &Context, d: &mut BatchRename) -> Option<Outcome> {
    d.refresh();
    let mut result = None;
    let title = if d.items.len() == 1 { "Rename".to_owned() } else { format!("Rename {} items", d.items.len()) };
    // The smallest size still shows every rule, the buttons and a few rows of the list.
    let (size, min) = if d.advanced { ([700.0, 640.0], [600.0, 520.0]) } else { ([520.0, 440.0], [420.0, 300.0]) };
    let closed = detached_min(ctx, "yile_batch_rename", &title, size, min, |ui| {
        if d.advanced {
            rules_ui(ui, &mut d.rules, &d.regex_error);
        } else {
            ui.label("New name for all of them:");
            let r = ui.add(egui::TextEdit::singleline(&mut d.name).desired_width(f32::INFINITY));
            if d.fresh {
                r.request_focus();
                if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), r.id) {
                    let all = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(d.name.chars().count()));
                    state.cursor.set_char_range(Some(all));
                    state.store(ui.ctx(), r.id);
                }
                d.fresh = false;
            }
            ui.label(RichText::new("Each keeps its extension and gets a number: name (1), name (2)…").weak().small());
        }
        ui.add_space(6.0);
        d.refresh();
        let changing = d.items.iter().zip(&d.rows).filter(|(it, row)| row.changes(it)).count();
        let problems = d.rows.iter().filter(|r| r.problem.is_some()).count();
        let ok = changing > 0 && problems == 0 && d.regex_error.is_none();

        // Buttons and the summary are laid out from the bottom up first, so they always fit (the window's height
        // differs between systems); the list takes what's left.
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            // Room under the buttons, so they don't sit on the window's edge.
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(ok, egui::Button::new("Rename")).clicked() {
                    result = Some(Outcome::Apply(d.pairs()));
                }
                if ui.button("Cancel").clicked() {
                    result = Some(Outcome::Cancel);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(4.0);
                    let label = if d.advanced { "Simple" } else { "Advanced…" };
                    if ui.button(label).clicked() {
                        d.advanced = !d.advanced;
                        d.fresh = true;
                    }
                });
            });
            ui.add_space(4.0);
            let summary = if d.regex_error.is_some() {
                RichText::new("The pattern isn't valid.").color(RED)
            } else if problems > 0 {
                RichText::new(format!("{problems} name(s) can't be used (red; hover for why).")).color(RED)
            } else if changing == 0 {
                RichText::new("Nothing changes.").weak()
            } else {
                RichText::new(format!("{changing} of {} will be renamed. One Undo puts them all back.", d.items.len())).weak()
            };
            ui.label(summary);
            ui.add_space(4.0);
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                let list_h = (ui.available_height() - 14.0).max(40.0);
                preview_ui(ui, &d.items, &d.rows, list_h);
            });
        });

        let (enter, esc) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
        if esc {
            result = Some(Outcome::Cancel);
        } else if enter && ok && result.is_none() {
            result = Some(Outcome::Apply(d.pairs()));
        }
    });
    if closed {
        result = Some(Outcome::Cancel);
    }
    result
}
