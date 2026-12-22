use std::time::Duration;

use gpui::{
    Animation, AnimationExt, App, ElementId, IntoElement, RenderOnce, Styled, Transformation,
    Window, percentage, svg,
};

use crate::{Color, IconName, IconSize};

#[derive(IntoElement)]
pub struct Spinner {
    id: ElementId,
    size: IconSize,
    color: Color,
}

impl Spinner {
    pub fn new() -> Self {
        Self {
            id: ElementId::Name("spinner".into()),
            size: IconSize::Small,
            color: Color::Accent,
        }
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = id.into();
        self
    }

    pub fn size(mut self, size: IconSize) -> Self {
        self.size = size;
        self
    }

    pub fn color(mut self, color: impl Into<Color>) -> Self {
        self.color = color.into();
        self
    }
}

impl Default for Spinner {
    fn default() -> Self {
        Self::new()
    }
}

impl RenderOnce for Spinner {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        svg()
            .path(IconName::Loader.path())
            .size(self.size.px())
            .flex_none()
            .text_color(self.color.hsla(cx))
            .with_animation(
                self.id,
                Animation::new(Duration::from_millis(900)).repeat(),
                |spinner, delta| {
                    spinner.with_transformation(Transformation::rotate(percentage(delta)))
                },
            )
    }
}
