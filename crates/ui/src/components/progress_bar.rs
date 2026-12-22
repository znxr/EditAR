use gpui::{
    App, IntoElement, ParentElement, Pixels, RenderOnce, Styled, Window, div, px, relative,
};
use theme::ActiveTheme;

use crate::Color;

#[derive(IntoElement)]
pub struct ProgressBar {
    fraction: f32,
    color: Color,
    height: Pixels,
}

impl ProgressBar {
    pub fn new(fraction: f32) -> Self {
        Self {
            fraction,
            color: Color::Accent,
            height: px(4.),
        }
    }

    pub fn color(mut self, color: impl Into<Color>) -> Self {
        self.color = color.into();
        self
    }

    pub fn height(mut self, height: Pixels) -> Self {
        self.height = height;
        self
    }
}

impl RenderOnce for ProgressBar {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let fill = match self.color {
            Color::Accent => cx.theme().colors.accent,
            color => color.hsla(cx),
        };
        let fraction = if self.fraction.is_finite() {
            self.fraction.clamp(0., 1.)
        } else {
            0.
        };

        div()
            .w_full()
            .h(self.height)
            .flex_none()
            .rounded_full()
            .overflow_hidden()
            .bg(cx.theme().colors.element)
            .child(div().h_full().w(relative(fraction)).rounded_full().bg(fill))
    }
}
