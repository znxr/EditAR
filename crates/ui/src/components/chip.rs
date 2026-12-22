use gpui::{
    App, ClickEvent, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};

use super::ClickHandler;
use crate::{Color, Icon, IconName, IconSize, h_flex, rems_from_px};

#[derive(IntoElement)]
pub struct Chip {
    id: ElementId,
    label: SharedString,
    icon: Option<IconName>,
    color: Color,
    on_click: Option<ClickHandler>,
    on_remove: Option<ClickHandler>,
}

impl Chip {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            color: Color::Muted,
            on_click: None,
            on_remove: None,
        }
    }

    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn color(mut self, color: impl Into<Color>) -> Self {
        self.color = color.into();
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(std::rc::Rc::new(handler));
        self
    }

    pub fn on_remove(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_remove = Some(std::rc::Rc::new(handler));
        self
    }
}

impl RenderOnce for Chip {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let color = self.color.hsla(cx);
        let remove_id = ElementId::Name(format!("{}-remove", self.id).into());
        let removable = self.on_remove.is_some();

        h_flex()
            .id(self.id)
            .flex_none()
            .h(crate::fit(22., 19.))
            .pl(crate::fit(8., 6.))
            .pr(rems_from_px(if removable { 3. } else { 8. }))
            .gap_1()
            .rounded_md()
            .bg(color.opacity(0.12))
            .border_1()
            .border_color(color.opacity(0.24))
            .text_color(color)
            .text_size(rems_from_px(12.))
            .font_weight(FontWeight::MEDIUM)
            .when_some(self.icon, |this, icon| {
                this.child(Icon::new(icon).size(IconSize::XSmall).color(self.color))
            })
            .child(div().whitespace_nowrap().child(self.label))
            .when_some(self.on_click, |this, handler| {
                this.cursor_pointer()
                    .hover(|style| style.bg(color.opacity(0.18)))
                    .on_click(move |event, window, cx| handler(event, window, cx))
            })
            .when_some(self.on_remove, |this, handler| {
                this.child(
                    div()
                        .id(remove_id)
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(rems_from_px(16.))
                        .rounded(px(4.))
                        .cursor_pointer()
                        .hover(|style| style.bg(color.opacity(0.2)))
                        .child(
                            Icon::new(IconName::Close)
                                .size(IconSize::XSmall)
                                .color(self.color),
                        )
                        .on_click(move |event, window, cx| {
                            cx.stop_propagation();
                            handler(event, window, cx)
                        }),
                )
            })
    }
}
