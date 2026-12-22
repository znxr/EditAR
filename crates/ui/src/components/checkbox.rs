use gpui::{
    App, ClickEvent, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use theme::ActiveTheme;

use super::label::wrapping_label;
use super::{ClickHandler, DISABLED_OPACITY};
use crate::{Color, FocusStop, Icon, IconName, IconSize, h_flex, rems_from_px};

#[derive(IntoElement)]
pub struct Checkbox {
    id: ElementId,
    checked: bool,
    disabled: bool,
    label: Option<SharedString>,
    on_click: Option<ClickHandler>,
}

impl Checkbox {
    pub fn new(id: impl Into<ElementId>, checked: bool) -> Self {
        Self {
            id: id.into(),
            checked,
            disabled: false,
            label: None,
            on_click: None,
        }
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(std::rc::Rc::new(handler));
        self
    }
}

impl RenderOnce for Checkbox {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = cx.theme().colors;
        let filled = self.checked;
        let interactive = !self.disabled;
        let stop = self.on_click.clone().filter(|_| interactive).map(|press| {
            FocusStop::new(
                &self.id,
                move |event, window, cx| press(event, window, cx),
                window,
                cx,
            )
        });

        let labeled = self.label.is_some();

        h_flex()
            .id(self.id)
            .map(|this| {
                if labeled {
                    this.min_w_0().items_start()
                } else {
                    this.flex_none()
                }
            })
            .gap_3()
            .when(interactive, |this| this.cursor_pointer())
            .when(self.disabled, |this| this.opacity(DISABLED_OPACITY))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(rems_from_px(14.))
                    .when(labeled, |this| this.mt(px(1.)))
                    .rounded(px(3.))
                    .border_1()
                    .map(|this| {
                        if filled {
                            this.bg(colors.accent).border_color(colors.accent)
                        } else {
                            this.bg(colors.input)
                                .border_color(colors.text_disabled)
                                .hover(|style| style.border_color(colors.text_muted))
                        }
                    })
                    .when(filled, |this| {
                        this.child(
                            Icon::new(IconName::Check)
                                .size(IconSize::XSmall)
                                .color(Color::OnAccent),
                        )
                    }),
            )
            .when_some(self.label, |this, label| {
                this.child(wrapping_label(label, cx))
            })
            .when_some(self.on_click.filter(|_| interactive), |this, handler| {
                this.on_click(move |event, window, cx| handler(event, window, cx))
            })
            .when_some(stop, |this, stop| stop.attach(this, cx))
    }
}
