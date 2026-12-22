use gpui::Hsla;

use crate::{Accent, Appearance, ThemeColors, accent::AccentPalette, contrast::readable_ink};

#[derive(Clone, Copy, Debug)]
pub(crate) struct AccentTokens {
    pub(crate) accent: Hsla,
    pub(crate) accent_hover: Hsla,
    pub(crate) accent_muted: Hsla,
    pub(crate) element_selected: Hsla,
    pub(crate) border_focused: Hsla,
    pub(crate) text_accent: Hsla,
    pub(crate) text_on_accent: Hsla,
    pub(crate) editor_cursor: Hsla,
    pub(crate) grid_row_selected: Hsla,
    pub(crate) selection: Hsla,
    pub(crate) selection_border: Hsla,
    pub(crate) resize_handle: Hsla,
}

struct AccentStrength {
    muted: f32,
    element_selected: f32,
    grid_row_selected: f32,
    selection: f32,
}

impl AccentStrength {
    fn for_appearance(appearance: Appearance) -> Self {
        match appearance {
            Appearance::Dark => Self {
                muted: 0.16,
                element_selected: 0.14,
                grid_row_selected: 0.12,
                selection: 0.20,
            },
            Appearance::Light => Self {
                muted: 0.12,
                element_selected: 0.10,
                grid_row_selected: 0.08,
                selection: 0.14,
            },
        }
    }
}

impl AccentTokens {
    pub(crate) fn derive(accent: Accent, appearance: Appearance) -> Self {
        Self::from_palette(accent.palette(appearance), appearance)
    }

    pub(crate) fn from_palette(palette: AccentPalette, appearance: Appearance) -> Self {
        let strength = AccentStrength::for_appearance(appearance);
        let editor_cursor = match appearance {
            Appearance::Dark => palette.hover,
            Appearance::Light => palette.base,
        };
        Self {
            accent: palette.base,
            accent_hover: palette.hover,
            accent_muted: palette.base.alpha(strength.muted),
            element_selected: palette.base.alpha(strength.element_selected),
            border_focused: palette.base,
            text_accent: palette.text,
            text_on_accent: readable_ink(palette.base),
            editor_cursor,
            grid_row_selected: palette.base.alpha(strength.grid_row_selected),
            selection: palette.base.alpha(strength.selection),
            selection_border: palette.base,
            resize_handle: palette.base,
        }
    }
}

impl ThemeColors {
    pub(crate) fn apply_accent(&mut self, accent: Accent, appearance: Appearance) {
        let tokens = AccentTokens::derive(accent, appearance);
        self.accent = tokens.accent;
        self.accent_hover = tokens.accent_hover;
        self.accent_muted = tokens.accent_muted;
        self.element_selected = tokens.element_selected;
        self.border_focused = tokens.border_focused;
        self.text_accent = tokens.text_accent;
        self.text_on_accent = tokens.text_on_accent;
        self.editor_cursor = tokens.editor_cursor;
        self.grid_row_selected = tokens.grid_row_selected;
        self.selection = tokens.selection;
        self.selection_border = tokens.selection_border;
        self.resize_handle = tokens.resize_handle;
    }
}
