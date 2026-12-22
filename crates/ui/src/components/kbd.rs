use gpui::{
    App, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use theme::ActiveTheme;

use crate::{StyledExt, rems_from_px};

use super::key_binding_text::{MAC, platform_keys};

#[derive(IntoElement)]
pub struct Kbd {
    keys: SharedString,
    on_accent: bool,
}

impl Kbd {
    pub fn new(keys: impl Into<SharedString>) -> Self {
        Self {
            keys: keys.into(),
            on_accent: false,
        }
    }

    pub fn on_accent(mut self, on_accent: bool) -> Self {
        self.on_accent = on_accent;
        self
    }
}

impl RenderOnce for Kbd {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = &cx.theme().colors;
        let (bg, border, fg) = if self.on_accent {
            (
                colors.text_on_accent.opacity(0.12),
                colors.text_on_accent.opacity(0.18),
                colors.text_on_accent.opacity(0.75),
            )
        } else {
            (colors.element, colors.border, colors.text_muted)
        };

        div()
            .flex_none()
            .when(!MAC, |this| {
                this.font_mono(cx).text_size(rems_from_px(10.5))
            })
            .when(MAC, |this| this.font_ui(cx).text_size(rems_from_px(12.)))
            .px(rems_from_px(5.))
            .py(rems_from_px(1.))
            .rounded(px(4.))
            .bg(bg)
            .border_1()
            .border_color(border)
            .text_color(fg)
            .whitespace_nowrap()
            .child(platform_keys(self.keys))
    }
}
