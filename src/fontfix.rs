//! egui centres a fallback font in the line instead of putting it on the same baseline, so a font shaped differently
//! from the main one (Yu Gothic next to Segoe UI) sits too high or too low: a fullwidth `：` floats above the text.
//! Each fallback font is moved by exactly the difference, worked out from the font files.

/// A font's ascent and line height, as egui 0.29 sizes fonts (by ascent minus descent, like ab_glyph).
fn shape(data: &[u8], index: u32) -> Option<(f32, f32)> {
    let face = ttf_parser::Face::parse(data, index).ok()?;
    let (ascent, descent, gap) = (face.ascender() as f32, face.descender() as f32, face.line_gap() as f32);
    let height = ascent - descent;
    (height > 0.0).then(|| (ascent / height, (height + gap) / height))
}

/// How far (in font sizes, down is positive) to move a fallback font so its baseline sits on the main font's: egui
/// puts a fallback glyph's baseline at its own ascent plus half the difference in line heights; this undoes that.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn baseline_shift(main: &[u8], main_index: u32, fallback: &[u8], index: u32) -> Option<f32> {
    let (main_ascent, main_height) = shape(main, main_index)?;
    let (ascent, height) = shape(fallback, index)?;
    Some((main_ascent - ascent) - 0.5 * (main_height - height))
}

#[cfg(test)]
mod tests {
    #[test]
    fn same_font_needs_no_shift() {
        let fonts = eframe::egui::FontDefinitions::default();
        let main = fonts.font_data.values().next().unwrap();
        let shift = super::baseline_shift(&main.font, main.index, &main.font, main.index).unwrap();
        assert!(shift.abs() < 1e-6);
    }
}
