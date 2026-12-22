use gpui::{Hsla, Rgba, SharedString};

use crate::{
    Accent, Appearance, Density, SyntaxColors, Theme, ThemeColors, ThemeFonts,
    accent::AccentPalette, accent_tokens::AccentTokens, contrast::contrast_ratio, hex,
};

#[derive(Clone, PartialEq, Debug)]
pub struct Scheme {
    pub name: SharedString,
    pub author: SharedString,
    pub dark: bool,
    pub colors: [u32; 16],
    pub accent: Option<u32>,
}

pub fn mix(a: Hsla, b: Hsla, amount: f32) -> Hsla {
    let (a, b) = (a.to_rgb(), b.to_rgb());
    let channel = |a: f32, b: f32| a + (b - a) * amount;
    Rgba {
        r: channel(a.r, b.r),
        g: channel(a.g, b.g),
        b: channel(a.b, b.b),
        a: 1.,
    }
    .into()
}

fn legible(color: Hsla, background: Hsla, text: Hsla, least: f32) -> Hsla {
    (0..8)
        .map(|step| mix(color, text, step as f32 * 0.12))
        .find(|color| contrast_ratio(*color, background) >= least)
        .unwrap_or(text)
}

impl Scheme {
    pub fn accent_color(&self) -> u32 {
        self.accent.unwrap_or(self.colors[13])
    }

    pub fn theme(&self) -> Theme {
        let base = self.colors.map(hex);
        let (back, text) = (
            base[0],
            legible(
                base[5],
                base[0],
                if self.dark { hex(0xffffff) } else { hex(0) },
                4.5,
            ),
        );
        let (black, white) = (hex(0), hex(0xffffff));
        let appearance = if self.dark {
            Appearance::Dark
        } else {
            Appearance::Light
        };
        let raise = |amount: f32| mix(back, text, amount);
        let sink = |amount: f32| mix(back, black, if self.dark { amount } else { amount * 0.22 });
        let accent = hex(self.accent_color());
        let edge = if self.dark { white } else { black };
        let native = AccentPalette {
            base: accent,
            hover: mix(accent, edge, 0.15),
            text: legible(accent, back, text, 4.),
        };
        let tokens = AccentTokens::from_palette(native, appearance);
        let tone = |ix: usize| legible(base[ix], back, text, 2.6);
        let bright = |ix: usize| mix(base[ix], edge, 0.14);
        Theme {
            name: self.name.clone(),
            appearance,
            accent: Accent::default(),
            native: Some(native),
            ansi: Some([
                raise(0.12),
                base[8],
                base[11],
                base[10],
                base[13],
                base[14],
                base[12],
                mix(text, back, 0.15),
                raise(0.4),
                bright(8),
                bright(11),
                bright(10),
                bright(13),
                bright(14),
                bright(12),
                text,
            ]),
            colors: ThemeColors {
                background: sink(0.3),
                surface: sink(0.15),
                editor: back,
                elevated: if self.dark {
                    raise(0.05)
                } else {
                    mix(back, white, 0.6)
                },
                element: raise(0.08),
                element_hover: text.opacity(0.06),
                element_active: text.opacity(0.1),
                element_selected: tokens.element_selected,
                input: if self.dark {
                    sink(0.2)
                } else {
                    mix(back, white, 0.6)
                },
                overlay: black.opacity(if self.dark { 0.6 } else { 0.3 }),
                shadow: black.opacity(if self.dark { 0.5 } else { 0.16 }),
                code_block: sink(0.22),
                bubble_user: raise(0.07),
                border: raise(0.15),
                border_variant: raise(0.09),
                border_focused: tokens.border_focused,
                text,
                text_muted: mix(text, back, 0.32),
                text_placeholder: mix(text, back, 0.52),
                text_disabled: mix(text, back, 0.64),
                text_accent: tokens.text_accent,
                text_on_accent: tokens.text_on_accent,
                link: tone(13),
                icon: mix(text, back, 0.14),
                icon_muted: mix(text, back, 0.42),
                accent: tokens.accent,
                accent_hover: tokens.accent_hover,
                accent_muted: tokens.accent_muted,
                success: tone(11),
                warning: tone(10),
                danger: tone(8),
                info: tone(13),
                tab_bar: sink(0.2),
                tab_active: back,
                editor_line_number: raise(0.3),
                editor_active_line_number: mix(text, back, 0.28),
                editor_active_line: text.opacity(0.035),
                editor_cursor: tokens.editor_cursor,
                grid_header: raise(0.03),
                grid_row_alt: text.opacity(0.02),
                grid_row_hover: text.opacity(0.045),
                grid_row_selected: tokens.grid_row_selected,
                grid_border: raise(0.1),
                selection: tokens.selection,
                selection_border: tokens.selection_border,
                resize_handle: tokens.resize_handle,
            },
            syntax: SyntaxColors {
                keyword: tone(14),
                function: tone(13),
                type_name: tone(10),
                string: tone(11),
                number: tone(9),
                comment: legible(base[3], back, text, 2.4),
                operator: tone(12),
                punctuation: mix(text, back, 0.3),
                identifier: text,
                constant: tone(8),
            },
            fonts: ThemeFonts::default(),
            density: Density::default(),
            glass: None,
        }
    }
}
