use gpui::{
    AnyElement, App, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window, div,
    prelude::FluentBuilder,
};
use theme::ActiveTheme;

use crate::{Color, Icon, IconName, IconSize, Label, LabelSize, rems_from_px, v_flex};

#[derive(IntoElement)]
pub struct EmptyState {
    icon: IconName,
    title: SharedString,
    description: SharedString,
    action: Option<AnyElement>,
}

impl EmptyState {
    pub fn new(
        icon: IconName,
        title: impl Into<SharedString>,
        description: impl Into<SharedString>,
    ) -> Self {
        Self {
            icon,
            title: title.into(),
            description: description.into(),
            action: None,
        }
    }

    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.action = Some(action.into_any_element());
        self
    }
}

impl RenderOnce for EmptyState {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = &cx.theme().colors;
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .p_6()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(crate::fit(44., 36.))
                    .rounded_lg()
                    .bg(colors.element)
                    .border_1()
                    .border_color(colors.border)
                    .child(
                        Icon::new(self.icon)
                            .size(IconSize::Large)
                            .color(Color::Muted),
                    ),
            )
            .child(
                v_flex()
                    .items_center()
                    .gap_1()
                    .child(Label::new(self.title).medium())
                    .child(
                        div()
                            .max_w(rems_from_px(260.))
                            .text_center()
                            .text_size(LabelSize::Small.px())
                            .text_color(colors.text_muted)
                            .child(self.description),
                    ),
            )
            .when_some(self.action, |this, action| this.child(action))
    }
}
