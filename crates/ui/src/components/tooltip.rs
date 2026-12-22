use gpui::{
    AnyView, App, AppContext, Context, IntoElement, ParentElement, Render, SharedString, Styled,
    Window, prelude::FluentBuilder,
};

use crate::{Color, Kbd, Label, LabelSize, StyledExt, h_flex, rems_from_px};

pub struct Tooltip {
    title: SharedString,
    key: Option<SharedString>,
}

impl Tooltip {
    pub fn with_key(
        title: impl Into<SharedString>,
        key: Option<SharedString>,
    ) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
        let title = title.into();
        move |_window, cx| {
            let title = title.clone();
            let key = key.clone();
            cx.new(move |_| Self { title, key }).into()
        }
    }

    pub fn text(
        title: impl Into<SharedString>,
    ) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
        Self::with_key(title, None)
    }
}

impl Render for Tooltip {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .font_ui(cx)
            .elevation_1(cx)
            .gap_2()
            .px_2()
            .py(rems_from_px(5.))
            .mt_2()
            .child(
                Label::new(self.title.clone())
                    .size(LabelSize::Small)
                    .color(Color::Default),
            )
            .when_some(self.key.clone(), |this, key| this.child(Kbd::new(key)))
    }
}
