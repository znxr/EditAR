use crate::{
    Accent, Appearance, Density, SyntaxColors, Theme, ThemeColors, ThemeFonts,
    accent_tokens::AccentTokens, hex, hexa,
};

pub(crate) fn daylight() -> Theme {
    let appearance = Appearance::Light;
    let accent = Accent::default();
    let tokens = AccentTokens::derive(accent, appearance);
    Theme {
        name: "Daylight".into(),
        appearance,
        accent,
        colors: ThemeColors {
            background: hex(0xeceef3),
            surface: hex(0xf6f7f9),
            editor: hex(0xffffff),
            elevated: hex(0xffffff),
            element: hex(0xe8ebf0),
            element_hover: hexa(0x0f172a0d),
            element_active: hexa(0x0f172a17),
            element_selected: tokens.element_selected,
            input: hex(0xffffff),
            overlay: hexa(0x0f172a4d),
            shadow: hexa(0x0f172a29),
            code_block: hex(0xf1f3f6),
            bubble_user: hex(0xeaedf3),

            border: hex(0xd7dbe3),
            border_variant: hex(0xe5e8ee),
            border_focused: tokens.border_focused,

            text: hex(0x1a1d24),
            text_muted: hex(0x5b6372),
            text_placeholder: hex(0x8a92a0),
            text_disabled: hex(0xa9b0bc),
            text_accent: tokens.text_accent,
            text_on_accent: tokens.text_on_accent,
            link: hex(0x1f6fd1),

            icon: hex(0x3d4452),
            icon_muted: hex(0x737b8a),

            accent: tokens.accent,
            accent_hover: tokens.accent_hover,
            accent_muted: tokens.accent_muted,

            success: hex(0x13844f),
            warning: hex(0xa65d07),
            danger: hex(0xd03543),
            info: hex(0x1f74d0),

            tab_bar: hex(0xeceef3),
            tab_active: hex(0xffffff),

            editor_line_number: hex(0xb3b9c4),
            editor_active_line_number: hex(0x4a5262),
            editor_active_line: hexa(0x0f172a08),
            editor_cursor: tokens.editor_cursor,

            grid_header: hex(0xf3f4f7),
            grid_row_alt: hexa(0x0f172a05),
            grid_row_hover: hexa(0x0f172a0a),
            grid_row_selected: tokens.grid_row_selected,
            grid_border: hex(0xe3e6eb),
            selection: tokens.selection,
            selection_border: tokens.selection_border,

            resize_handle: tokens.resize_handle,
        },
        syntax: SyntaxColors {
            keyword: hex(0x7c3aed),
            function: hex(0x0b6bcb),
            type_name: hex(0xa1580a),
            string: hex(0x2f7d32),
            number: hex(0xb4530f),
            comment: hex(0x8b93a1),
            operator: hex(0x0e7f93),
            punctuation: hex(0x5b6372),
            identifier: hex(0x1a1d24),
            constant: hex(0xc4304a),
        },
        fonts: ThemeFonts::default(),
        density: Density::default(),
        glass: None,
        native: None,
        ansi: None,
    }
}
