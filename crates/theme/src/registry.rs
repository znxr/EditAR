use gpui::{App, Global, Hsla, SharedString};

use crate::{Accent, Appearance, Theme, themes};

#[derive(Clone, Copy, Debug)]
pub struct ThemePreview {
    pub background: Hsla,
    pub surface: Hsla,
    pub border: Hsla,
    pub accent: Hsla,
    pub text: Hsla,
    pub text_muted: Hsla,
}

#[derive(Clone, Debug)]
pub struct ThemeMeta {
    pub name: SharedString,
    pub appearance: Appearance,
    pub custom: bool,
    pub preview: ThemePreview,
}

pub struct ThemeRegistry {
    themes: Vec<Theme>,
}

impl Global for ThemeRegistry {}

impl ThemeRegistry {
    pub(crate) fn new() -> Self {
        Self {
            themes: themes::all(),
        }
    }

    pub fn global(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    pub fn theme(&self, name: &str) -> Option<&Theme> {
        self.themes.iter().find(|theme| theme.name == name)
    }

    pub(crate) fn set_custom(&mut self, custom: Vec<Theme>) {
        self.themes = themes::all();
        for theme in custom {
            if self.theme(&theme.name).is_none() {
                self.themes.push(theme);
            }
        }
    }

    pub fn metas(&self, accent: Accent) -> Vec<ThemeMeta> {
        self.themes
            .iter()
            .map(|theme| ThemeMeta {
                name: theme.name.clone(),
                appearance: theme.appearance,
                custom: theme.native.is_some(),
                preview: ThemePreview {
                    background: theme.colors.background,
                    surface: theme.colors.surface,
                    border: theme.colors.border,
                    accent: theme
                        .native
                        .map_or(accent.swatch(theme.appearance), |native| native.base),
                    text: theme.colors.text,
                    text_muted: theme.colors.text_muted,
                },
            })
            .collect()
    }
}
