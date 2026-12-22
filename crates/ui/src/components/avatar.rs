use gpui::{
    App, FontWeight, Hsla, IntoElement, ParentElement, Pixels, RenderOnce, SharedString, Styled,
    Window, div, px,
};
use theme::ActiveTheme;

use crate::{Color, Icon, IconName, IconSize, rems_from_px};

enum AvatarContent {
    Initials(SharedString),
    Icon(IconName),
}

#[derive(IntoElement)]
pub struct Avatar {
    content: AvatarContent,
    size: Pixels,
    color: Option<Hsla>,
}

impl Avatar {
    pub fn new(initials: impl Into<SharedString>) -> Self {
        Self {
            content: AvatarContent::Initials(initials.into()),
            size: px(24.),
            color: None,
        }
    }

    pub fn icon(icon: IconName) -> Self {
        Self {
            content: AvatarContent::Icon(icon),
            size: px(24.),
            color: None,
        }
    }

    pub fn size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }

    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }
}

impl RenderOnce for Avatar {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let color = self.color.unwrap_or(cx.theme().colors.accent);
        let side = f32::from(self.size);
        let base = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(rems_from_px(side))
            .rounded_full()
            .bg(color.opacity(0.18))
            .border_1()
            .border_color(color.opacity(0.32))
            .text_color(color);

        match self.content {
            AvatarContent::Initials(initials) => base
                .text_size(rems_from_px(side * 0.42))
                .font_weight(FontWeight::SEMIBOLD)
                .child(initials),
            AvatarContent::Icon(icon) => base.child(
                Icon::new(icon)
                    .size(icon_size_for(self.size))
                    .color(Color::Custom(color)),
            ),
        }
    }
}

fn icon_size_for(avatar_size: Pixels) -> IconSize {
    if avatar_size >= px(32.) {
        IconSize::Large
    } else if avatar_size >= px(24.) {
        IconSize::Medium
    } else {
        IconSize::Small
    }
}
