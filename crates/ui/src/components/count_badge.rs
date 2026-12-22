use gpui::{
    App, FontWeight, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window, div,
    prelude::FluentBuilder,
};
use theme::ActiveTheme;

use crate::{Color, rems_from_px};

const MAX_VISIBLE_COUNT: usize = 99;

#[derive(IntoElement)]
pub struct CountBadge {
    count: usize,
    color: Color,
}

impl CountBadge {
    pub fn new(count: usize) -> Self {
        Self {
            count,
            color: Color::Accent,
        }
    }

    pub fn color(mut self, color: impl Into<Color>) -> Self {
        self.color = color.into();
        self
    }

    fn text(&self) -> SharedString {
        if self.count > MAX_VISIBLE_COUNT {
            SharedString::from("99+")
        } else {
            self.count.to_string().into()
        }
    }
}

impl RenderOnce for CountBadge {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let background = match self.color {
            Color::Accent => cx.theme().colors.accent,
            color => color.hsla(cx),
        };
        let text = self.text();

        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .h(rems_from_px(16.))
            .min_w(rems_from_px(16.))
            .px(rems_from_px(4.))
            .rounded_full()
            .bg(background)
            .text_color(cx.theme().colors.text_on_accent)
            .text_size(rems_from_px(10.))
            .font_weight(FontWeight::BOLD)
            .child(text)
            .when(self.count == 0, |this| this.hidden())
    }
}
