use crate::ui::{
    glyphs::{self, Glyph},
    theme,
};
use eframe::egui::{vec2, Response, Sense, Ui};

pub fn icon_button(ui: &mut Ui, g: Glyph, tip: &str, enabled: bool, selected: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(30.0, 28.0), if enabled { Sense::click() } else { Sense::hover() });
    let v = ui.visuals();
    if selected {
        ui.painter().rect_filled(rect, 5.0, theme::select_fill(v));
    } else if resp.hovered() && enabled {
        ui.painter().rect_filled(rect, 5.0, theme::hover_fill(v));
    }
    let mut color = if selected { theme::accent(v.dark_mode) } else { v.text_color() };
    if !enabled {
        color = v.weak_text_color().gamma_multiply(0.6);
    }
    glyphs::paint(ui.painter(), rect.shrink(5.0), g, color);
    if tip.is_empty() {
        resp
    } else {
        resp.on_hover_text(tip)
    }
}
