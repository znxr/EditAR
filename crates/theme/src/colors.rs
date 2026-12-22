use gpui::Hsla;

#[derive(Clone, Copy, Debug)]
pub struct ThemeColors {
    pub background: Hsla,
    pub surface: Hsla,
    pub editor: Hsla,
    pub elevated: Hsla,
    pub element: Hsla,
    pub element_hover: Hsla,
    pub element_active: Hsla,
    pub element_selected: Hsla,
    pub input: Hsla,
    pub overlay: Hsla,
    pub shadow: Hsla,
    pub code_block: Hsla,
    pub bubble_user: Hsla,

    pub border: Hsla,
    pub border_variant: Hsla,
    pub border_focused: Hsla,

    pub text: Hsla,
    pub text_muted: Hsla,
    pub text_placeholder: Hsla,
    pub text_disabled: Hsla,
    pub text_accent: Hsla,
    pub text_on_accent: Hsla,
    pub link: Hsla,

    pub icon: Hsla,
    pub icon_muted: Hsla,

    pub accent: Hsla,
    pub accent_hover: Hsla,
    pub accent_muted: Hsla,

    pub success: Hsla,
    pub warning: Hsla,
    pub danger: Hsla,
    pub info: Hsla,

    pub tab_bar: Hsla,
    pub tab_active: Hsla,

    pub editor_line_number: Hsla,
    pub editor_active_line_number: Hsla,
    pub editor_active_line: Hsla,
    pub editor_cursor: Hsla,

    pub grid_header: Hsla,
    pub grid_row_alt: Hsla,
    pub grid_row_hover: Hsla,
    pub grid_row_selected: Hsla,
    pub grid_border: Hsla,
    pub selection: Hsla,
    pub selection_border: Hsla,

    pub resize_handle: Hsla,
}
