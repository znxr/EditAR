mod accent;
mod accent_tokens;
mod colors;
mod contrast;
mod density;
mod fonts;
mod registry;
mod scheme;
mod setters;
mod syntax;
mod themes;

pub use accent::Accent;
pub use colors::ThemeColors;
pub use density::Density;
pub use fonts::{
    BASE_REM_SIZE, DEFAULT_FONT_SIZE, DEFAULT_MONO_FONT, DEFAULT_UI_FONT, MONO_LINE_HEIGHT_RATIO,
    ThemeFonts, font_scale, rem_size_for,
};
pub use registry::{ThemeMeta, ThemePreview, ThemeRegistry};
pub use scheme::{Scheme, mix};
pub use setters::{
    MAX_FONT_SIZE, MIN_FONT_SIZE, active_accent, refresh_theme, set_accent, set_custom,
    set_density, set_glass, set_mono_font_family, set_mono_font_size, set_mono_line_ratio,
    set_others, set_theme, set_ui_font_size, themes,
};
pub use syntax::SyntaxColors;

use std::{cell::Cell, sync::atomic::AtomicBool};

use gpui::{App, Global, Hsla, SharedString, rgb, rgba};

pub const DEFAULT_THEME: &str = "Midnight";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Appearance {
    Light,
    Dark,
}

#[derive(Clone, Debug)]
pub struct Theme {
    pub name: SharedString,
    pub appearance: Appearance,
    pub accent: Accent,
    pub colors: ThemeColors,
    pub syntax: SyntaxColors,
    pub fonts: ThemeFonts,
    pub density: Density,
    pub glass: Option<f32>,
    pub(crate) native: Option<accent::AccentPalette>,
    pub ansi: Option<[Hsla; 16]>,
}

pub struct Themes {
    pub(crate) base: Theme,
    pub(crate) others: Vec<Theme>,
    shown: Cell<Option<usize>>,
}

impl Global for Themes {}

impl Themes {
    pub fn show(&self, other: Option<usize>) {
        self.shown.set(other);
    }

    pub(crate) fn current_mut(&mut self) -> &mut Theme {
        match self.shown.get() {
            Some(ix) if ix < self.others.len() => &mut self.others[ix],
            _ => &mut self.base,
        }
    }
}

pub static HIGH_CONTRAST: AtomicBool = AtomicBool::new(false);
pub static CALM: AtomicBool = AtomicBool::new(false);

impl Theme {
    pub(crate) fn apply_contrast(&mut self) {
        let colors = &mut self.colors;
        let (back, ink) = (colors.editor, contrast::readable_ink(colors.editor));
        let clear = |color: &mut Hsla, least: f32| {
            for _ in 0..20 {
                if contrast::contrast_ratio(*color, back) >= least {
                    break;
                }
                *color = mix(*color, ink, 0.15);
            }
        };
        colors.text = ink;
        for color in [
            &mut colors.text_muted,
            &mut colors.text_placeholder,
            &mut colors.text_accent,
            &mut colors.link,
            &mut colors.icon,
            &mut colors.icon_muted,
            &mut colors.success,
            &mut colors.warning,
            &mut colors.danger,
            &mut colors.info,
            &mut colors.editor_line_number,
            &mut colors.editor_active_line_number,
            &mut self.syntax.keyword,
            &mut self.syntax.function,
            &mut self.syntax.type_name,
            &mut self.syntax.string,
            &mut self.syntax.number,
            &mut self.syntax.comment,
            &mut self.syntax.operator,
            &mut self.syntax.punctuation,
            &mut self.syntax.identifier,
            &mut self.syntax.constant,
        ] {
            clear(color, 7.);
        }
        for color in [
            &mut colors.text_disabled,
            &mut colors.border,
            &mut colors.border_variant,
            &mut colors.border_focused,
            &mut colors.grid_border,
        ] {
            clear(color, 3.);
        }
    }

    pub fn midnight() -> Self {
        themes::midnight()
    }

    pub fn apply_accent(&mut self, accent: Accent) {
        self.accent = accent;
        if self.native.is_none() {
            self.colors.apply_accent(accent, self.appearance);
        }
    }

    pub fn is_custom(&self) -> bool {
        self.native.is_some()
    }

    pub fn ansi(&self, index: usize) -> Hsla {
        if let Some(colors) = &self.ansi {
            return colors[index.min(15)];
        }
        let colors = &self.colors;
        let bright = |color: Hsla| mix(color, colors.text, 0.22);
        [
            colors.element,
            colors.danger,
            colors.success,
            colors.warning,
            colors.info,
            self.syntax.keyword,
            self.syntax.operator,
            colors.icon,
            colors.text_placeholder,
            bright(colors.danger),
            bright(colors.success),
            bright(colors.warning),
            bright(colors.info),
            bright(self.syntax.keyword),
            bright(self.syntax.operator),
            colors.text,
        ][index.min(15)]
    }

    pub fn apply_glass(&mut self, opacity: f32) {
        let layer = (1. - (1. - opacity) * 2.5).clamp(0.2, 0.6);
        let colors = &mut self.colors;
        colors.background = colors.background.opacity(opacity);
        for color in [
            &mut colors.surface,
            &mut colors.editor,
            &mut colors.tab_bar,
            &mut colors.tab_active,
            &mut colors.grid_header,
            &mut colors.code_block,
        ] {
            *color = color.opacity(layer);
        }
        colors.input = colors.input.opacity(colors.input.a.min(0.75));
    }
}

pub trait ActiveTheme {
    fn theme(&self) -> &Theme;
}

impl ActiveTheme for App {
    fn theme(&self) -> &Theme {
        let themes = self.global::<Themes>();
        themes
            .shown
            .get()
            .and_then(|ix| themes.others.get(ix))
            .unwrap_or(&themes.base)
    }
}

pub fn init(cx: &mut App) {
    cx.set_global(ThemeRegistry::new());
    cx.set_global(Themes {
        base: Theme::midnight(),
        others: Vec::new(),
        shown: Cell::new(None),
    });
}

pub(crate) fn hex(value: u32) -> Hsla {
    rgb(value).into()
}

pub(crate) fn hexa(value: u32) -> Hsla {
    rgba(value).into()
}
