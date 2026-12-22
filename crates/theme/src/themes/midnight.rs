use crate::{
    Accent, Appearance, DEFAULT_THEME, Density, SyntaxColors, Theme, ThemeColors, ThemeFonts,
    accent_tokens::AccentTokens, hex, hexa,
};

pub(crate) fn midnight() -> Theme {
    let appearance = Appearance::Dark;
    let accent = Accent::default();
    let tokens = AccentTokens::derive(accent, appearance);
    Theme {
        name: DEFAULT_THEME.into(),
        appearance,
        accent,
        colors: ThemeColors {
            background: hex(0x0a0c10),
            surface: hex(0x0f1217),
            editor: hex(0x11141a),
            elevated: hex(0x161a21),
            element: hex(0x1a1f27),
            element_hover: hexa(0xffffff0d),
            element_active: hexa(0xffffff14),
            element_selected: tokens.element_selected,
            input: hex(0x0c0e13),
            overlay: hexa(0x05060ab3),
            shadow: hexa(0x00000099),
            code_block: hex(0x0b0d12),
            bubble_user: hex(0x1a1e27),

            border: hex(0x222731),
            border_variant: hex(0x191d25),
            border_focused: tokens.border_focused,

            text: hex(0xe4e7ee),
            text_muted: hex(0x959dac),
            text_placeholder: hex(0x5d6575),
            text_disabled: hex(0x464c59),
            text_accent: tokens.text_accent,
            text_on_accent: tokens.text_on_accent,
            link: hex(0x7cb4ff),

            icon: hex(0xc3c9d4),
            icon_muted: hex(0x7a8292),

            accent: tokens.accent,
            accent_hover: tokens.accent_hover,
            accent_muted: tokens.accent_muted,

            success: hex(0x3fd68f),
            warning: hex(0xf5b455),
            danger: hex(0xf2616b),
            info: hex(0x58b8f8),

            tab_bar: hex(0x0d1015),
            tab_active: hex(0x11141a),

            editor_line_number: hex(0x3a404d),
            editor_active_line_number: hex(0xa2aab8),
            editor_active_line: hexa(0xffffff07),
            editor_cursor: tokens.editor_cursor,

            grid_header: hex(0x13161d),
            grid_row_alt: hexa(0xffffff05),
            grid_row_hover: hexa(0xffffff0a),
            grid_row_selected: tokens.grid_row_selected,
            grid_border: hex(0x1b1f27),
            selection: tokens.selection,
            selection_border: tokens.selection_border,

            resize_handle: tokens.resize_handle,
        },
        syntax: SyntaxColors {
            keyword: hex(0xc49bff),
            function: hex(0x7cc7ff),
            type_name: hex(0xffd580),
            string: hex(0x9edc8a),
            number: hex(0xf7b26b),
            comment: hex(0x596273),
            operator: hex(0x8fd6e8),
            punctuation: hex(0x8a93a3),
            identifier: hex(0xe4e7ee),
            constant: hex(0xff8f9e),
        },
        fonts: ThemeFonts::default(),
        density: Density::default(),
        glass: None,
        native: None,
        ansi: None,
    }
}
