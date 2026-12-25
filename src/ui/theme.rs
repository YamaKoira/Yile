use crate::settings::Theme;
use eframe::egui::{self, vec2, Color32, Context, FontId, Margin, CornerRadius, Stroke, TextStyle, Visuals};

pub fn accent(dark: bool) -> Color32 {
    crate::ui::tint::accent(dark).unwrap_or_else(|| usual_accent(dark))
}

/// The blue, unless you chose another.
pub fn usual_accent(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(92, 154, 255)
    } else {
        Color32::from_rgb(28, 100, 220)
    }
}

pub fn select_fill(v: &Visuals) -> Color32 {
    let a = accent(v.dark_mode);
    Color32::from_rgba_unmultiplied(a.r(), a.g(), a.b(), if v.dark_mode { 70 } else { 50 })
}

/// The selection while a menu that isn't about it is open: a greyer accent.
pub fn select_fill_inactive(v: &Visuals) -> Color32 {
    if let Some(c) = crate::ui::tint::accent(v.dark_mode) {
        // Halfway to grey, as the blue one is.
        let one = |x: u8| (x as u16 + if v.dark_mode { 140 } else { 125 }) as f32 / 2.0;
        return Color32::from_rgba_unmultiplied(one(c.r()) as u8, one(c.g()) as u8, one(c.b()) as u8, if v.dark_mode { 60 } else { 45 });
    }
    if v.dark_mode { Color32::from_rgba_unmultiplied(120, 135, 160, 60) } else { Color32::from_rgba_unmultiplied(110, 125, 150, 45) }
}

pub fn hover_fill(v: &Visuals) -> Color32 {
    if v.dark_mode {
        Color32::from_rgba_unmultiplied(255, 255, 255, 12)
    } else {
        Color32::from_rgba_unmultiplied(0, 0, 0, 14)
    }
}

pub fn border(v: &Visuals) -> Color32 {
    v.widgets.noninteractive.bg_stroke.color
}

pub fn apply(ctx: &Context, theme: Theme) {
    let dark = theme == Theme::Dark;
    // egui follows Windows' light / dark setting by itself, and what's set below only counts for the theme that's on:
    // with Windows on light, Yile came up in egui's own light look whatever its settings said.
    ctx.set_theme(if dark { egui::Theme::Dark } else { egui::Theme::Light });
    let mut v = if dark { Visuals::dark() } else { Visuals::light() };
    let rgb = Color32::from_rgb;
    let (bg, panel, panel2, line) = if dark {
        (rgb(22, 24, 28), rgb(30, 32, 37), rgb(38, 41, 47), rgb(54, 57, 64))
    } else {
        (rgb(255, 255, 255), rgb(243, 244, 246), rgb(235, 237, 240), rgb(214, 217, 222))
    };
    v.panel_fill = panel;
    v.window_fill = panel;
    v.extreme_bg_color = bg;
    v.faint_bg_color = panel2;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, line);
    v.selection.bg_fill = select_fill(&v);
    v.selection.stroke = Stroke::new(1.0, accent(dark));
    v.hyperlink_color = accent(dark);
    v.window_corner_radius = CornerRadius::same(8);
    v.menu_corner_radius = CornerRadius::same(6);
    for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = CornerRadius::same(5);
    }
    ctx.set_visuals(v);
    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = vec2(8.0, 6.0);
        s.spacing.button_padding = vec2(10.0, 5.0);
        s.spacing.menu_margin = Margin::same(6);
        s.spacing.scroll.floating = true;
        s.text_styles = [
            (TextStyle::Heading, FontId::proportional(18.0)),
            (TextStyle::Body, FontId::proportional(14.0)),
            (TextStyle::Button, FontId::proportional(14.0)),
            (TextStyle::Small, FontId::proportional(12.0)),
            (TextStyle::Monospace, FontId::monospace(13.0)),
        ]
        .into_iter()
        .collect();
    });
    let _ = egui::Id::NULL;
}
