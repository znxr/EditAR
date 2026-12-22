use gpui::{
    App, FontWeight, IntoElement, ParentElement, Pixels, RenderOnce, SharedString, Styled, Window,
    div, prelude::FluentBuilder, px,
};

use crate::{Color, rems_from_px};

#[derive(IntoElement)]
pub struct Tag {
    label: SharedString,
    color: Color,
    width: Option<Pixels>,
}

impl Tag {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            color: Color::Muted,
            width: None,
        }
    }

    pub fn color(mut self, color: impl Into<Color>) -> Self {
        self.color = color.into();
        self
    }

    pub fn width(mut self, width: Pixels) -> Self {
        self.width = Some(width);
        self
    }
}

impl RenderOnce for Tag {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let color = self.color.hsla(cx);
        div()
            .flex_none()
            .px(rems_from_px(5.))
            .h(rems_from_px(16.))
            .flex()
            .items_center()
            .rounded(px(4.))
            .bg(color.opacity(0.14))
            .text_color(color)
            .text_size(rems_from_px(9.5))
            .font_weight(FontWeight::BOLD)
            .whitespace_nowrap()
            .when_some(self.width, |this, width| {
                this.w(rems_from_px(f32::from(width))).justify_center()
            })
            .child(self.label)
    }
}
