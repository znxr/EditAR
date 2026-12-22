use crate::{
    Accent, Appearance, Density, SyntaxColors, Theme, ThemeColors, ThemeFonts,
    accent_tokens::AccentTokens, hex, hexa,
};

pub(crate) fn obsidian() -> Theme {
    let appearance = Appearance::Dark;
    let accent = Accent::default();
    let tokens = AccentTokens::derive(accent, appearance);
    Theme {
        name: "Obsidian".into(),
        appearance,
        accent,
        colors: ThemeColors {
            background: hex(0x050506),
            surface: hex(0x09090b),
            editor: hex(0x0b0b0e),
            elevated: hex(0x121216),
            element: hex(0x17171c),
            element_hover: hexa(0xffffff10),
            element_active: hexa(0xffffff1a),
            element_selected: tokens.element_selected,
            input: hex(0x070709),
            overlay: hexa(0x000000c7),
            shadow: hexa(0x000000b3),
            code_block: hex(0x0f0f13),
            bubble_user: hex(0x18181e),

            border: hex(0x2a2a33),
            border_variant: hex(0x1b1b21),
            border_focused: tokens.border_focused,

            text: hex(0xf5f5f8),
            text_muted: hex(0xaaaab6),
            text_placeholder: hex(0x6e6e7a),
            text_disabled: hex(0x4b4b55),
            text_accent: tokens.text_accent,
            text_on_accent: tokens.text_on_accent,
            link: hex(0x80bdff),

            icon: hex(0xd8d8e0),
            icon_muted: hex(0x8c8c98),

            accent: tokens.accent,
            accent_hover: tokens.accent_hover,
            accent_muted: tokens.accent_muted,

            success: hex(0x46e09a),
            warning: hex(0xffbf5e),
            danger: hex(0xff6b75),
            info: hex(0x62c1ff),

            tab_bar: hex(0x070708),
            tab_active: hex(0x0b0b0e),

            editor_line_number: hex(0x3f3f49),
            editor_active_line_number: hex(0xc6c6d0),
            editor_active_line: hexa(0xffffff09),
            editor_cursor: tokens.editor_cursor,

            grid_header: hex(0x0f0f13),
            grid_row_alt: hexa(0xffffff06),
            grid_row_hover: hexa(0xffffff0e),
            grid_row_selected: tokens.grid_row_selected,
            grid_border: hex(0x1d1d24),
            selection: tokens.selection,
            selection_border: tokens.selection_border,

            resize_handle: tokens.resize_handle,
        },
        syntax: SyntaxColors {
            keyword: hex(0xcfa6ff),
            function: hex(0x82ccff),
            type_name: hex(0xffdb8a),
            string: hex(0xa6e590),
            number: hex(0xffb870),
            comment: hex(0x62677a),
            operator: hex(0x94dcee),
            punctuation: hex(0x9a9aa8),
            identifier: hex(0xf5f5f8),
            constant: hex(0xff95a3),
        },
        fonts: ThemeFonts::default(),
        density: Density::default(),
        glass: None,
        native: None,
        ansi: None,
    }
}
