use crate::ui::{
    glyphs::{self, Glyph},
    theme,
};
use eframe::egui::{self, vec2, Response, Sense, Ui};

pub fn icon_button(ui: &mut Ui, g: Glyph, tip: &str, enabled: bool, selected: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(30.0, 28.0), if enabled { Sense::click() } else { Sense::hover() });
    paint_icon_button(ui, rect, resp, g, tip, enabled, selected)
}

/// Like `icon_button`, with a fixed id: for buttons whose neighbours come and go (an automatic id would shift
/// between the press and the release, and the click would land on another button).
pub fn icon_button_id(ui: &mut Ui, id: egui::Id, g: Glyph, tip: &str, enabled: bool, selected: bool) -> Response {
    let (rect, _) = ui.allocate_exact_size(vec2(30.0, 28.0), Sense::hover());
    let resp = ui.interact(rect, id, if enabled { Sense::click() } else { Sense::hover() });
    paint_icon_button(ui, rect, resp, g, tip, enabled, selected)
}

fn paint_icon_button(ui: &mut Ui, rect: eframe::egui::Rect, resp: Response, g: Glyph, tip: &str, enabled: bool, selected: bool) -> Response {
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

/// A right-click menu that reopens where you right-click again. egui closes a menu on any click if the menu was
/// showing the frame before, so a second right-click on the same widget (a row, the empty area) opened it and closed
/// it again at once. Instead: close it on that click, and open it again on the next frame (the pointer is still at
/// the click), when it no longer counts as "was showing".
pub fn context_menu(resp: &Response, add: impl FnOnce(&mut Ui)) -> Option<egui::InnerResponse<()>> {
    let ctx = resp.ctx.clone();
    let id = egui::Popup::default_response_id(resp);
    let reopen = id.with("yile_reopen");
    if resp.secondary_clicked() && egui::Popup::is_id_open(&ctx, id) {
        egui::Popup::close_id(&ctx, id);
        ctx.data_mut(|d| d.insert_temp(reopen, true));
        ctx.request_repaint();
        return None;
    }
    if ctx.data_mut(|d| d.remove_temp::<bool>(reopen)).unwrap_or(false) {
        return egui::Popup::context_menu(resp).open_memory(Some(egui::SetOpenCommand::Bool(true))).show(add);
    }
    resp.context_menu(add)
}
