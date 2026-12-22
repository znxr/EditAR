use gpui::{Pixels, SharedString, px};

pub const DEFAULT_UI_FONT: &str = "Geist";
pub const DEFAULT_MONO_FONT: &str = "Geist Mono";
pub const DEFAULT_FONT_SIZE: Pixels = px(13.);
pub const BASE_REM_SIZE: Pixels = px(16.);

pub const MONO_LINE_HEIGHT_RATIO: f32 = 20. / 13.;

pub fn font_scale(size: Pixels) -> f32 {
    size / DEFAULT_FONT_SIZE
}

pub fn rem_size_for(ui_size: Pixels) -> Pixels {
    BASE_REM_SIZE * font_scale(ui_size)
}

#[derive(Clone, Debug)]
pub struct ThemeFonts {
    pub ui: SharedString,
    pub mono: SharedString,
    pub ui_size: Pixels,
    pub mono_size: Pixels,
    pub mono_line_ratio: f32,
}

impl ThemeFonts {
    pub fn ui_scale(&self) -> f32 {
        font_scale(self.ui_size)
    }

    pub fn rem_size(&self) -> Pixels {
        rem_size_for(self.ui_size)
    }

    pub fn mono_line_height(&self) -> Pixels {
        px((f32::from(self.mono_size) * self.mono_line_ratio).round())
    }
}

impl Default for ThemeFonts {
    fn default() -> Self {
        Self {
            ui: SharedString::new_static(DEFAULT_UI_FONT),
            mono: SharedString::new_static(DEFAULT_MONO_FONT),
            ui_size: DEFAULT_FONT_SIZE,
            mono_size: DEFAULT_FONT_SIZE,
            mono_line_ratio: MONO_LINE_HEIGHT_RATIO,
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::px;

    use super::{BASE_REM_SIZE, DEFAULT_FONT_SIZE, ThemeFonts, rem_size_for};

    #[test]
    fn default_font_keeps_base_rem() {
        assert_eq!(rem_size_for(DEFAULT_FONT_SIZE), BASE_REM_SIZE);
    }

    #[test]
    fn rem_size_scales_with_ui_font() {
        assert_eq!(rem_size_for(px(26.)), px(32.));
        assert_eq!(rem_size_for(px(6.5)), px(8.));
    }

    #[test]
    fn mono_metrics_follow_mono_size() {
        let mut fonts = ThemeFonts::default();
        assert_eq!(fonts.mono_line_height(), px(20.));
        fonts.mono_size = px(26.);
        assert_eq!(fonts.mono_line_height(), px(40.));
    }
}
