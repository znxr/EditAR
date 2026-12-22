use gpui::{App, IntoElement, RenderOnce, Styled, Window, div, px};
use theme::ActiveTheme;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Axis {
    Horizontal,
    Vertical,
}

#[derive(IntoElement)]
pub struct Divider {
    axis: Axis,
    strong: bool,
}

impl Divider {
    pub fn horizontal() -> Self {
        Self {
            axis: Axis::Horizontal,
            strong: false,
        }
    }

    pub fn vertical() -> Self {
        Self {
            axis: Axis::Vertical,
            strong: false,
        }
    }

    pub fn strong(mut self) -> Self {
        self.strong = true;
        self
    }
}

impl RenderOnce for Divider {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = &cx.theme().colors;
        let color = if self.strong {
            colors.border
        } else {
            colors.border_variant
        };
        let line = div().flex_none().bg(color);
        match self.axis {
            Axis::Horizontal => line.w_full().h(px(1.)),
            Axis::Vertical => line.h_full().w(px(1.)),
        }
    }
}
