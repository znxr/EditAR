use gpui::{
    App, BorderStyle, Bounds, ClickEvent, ElementId, InteractiveElement, IntoElement,
    ParentElement, Pixels, RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window,
    canvas, fill, point, prelude::FluentBuilder, px, quad, size,
};
use theme::ActiveTheme;

use super::ClickHandler;
use super::label::wrapping_label;
use crate::{FocusStop, h_flex, rems_from_px};

#[derive(IntoElement)]
pub struct Switch {
    id: ElementId,
    on: bool,
    label: Option<SharedString>,
    skip: bool,
    on_click: Option<ClickHandler>,
}

impl Switch {
    pub fn new(id: impl Into<ElementId>, on: bool) -> Self {
        Self {
            id: id.into(),
            on,
            label: None,
            skip: false,
            on_click: None,
        }
    }

    pub fn skip_focus(mut self) -> Self {
        self.skip = true;
        self
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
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

impl RenderOnce for Switch {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let stop = self.on_click.clone().filter(|_| !self.skip).map(|press| {
            FocusStop::new(
                &self.id,
                move |event, window, cx| press(event, window, cx),
                window,
                cx,
            )
        });
        let colors = cx.theme().colors;
        let track = if self.on {
            colors.accent
        } else {
            colors.element
        };
        let thumb = if self.on {
            colors.text_on_accent
        } else {
            colors.text_muted
        };

        let (on, labeled) = (self.on, self.label.is_some());
        let border = if on { colors.accent } else { colors.border };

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
            .cursor_pointer()
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let scale = window.scale_factor();
                        let snap = |value: Pixels| (f32::from(value) * scale).round();
                        let (height, width) = (snap(bounds.size.height), snap(bounds.size.width));
                        let gap = (height * 0.19).round();
                        let side = height - 2. * gap;
                        let (left, top) = (snap(bounds.origin.x), snap(bounds.origin.y));
                        let area = |x: f32, y: f32, w: f32, h: f32| {
                            Bounds::new(
                                point(px(x / scale), px(y / scale)),
                                size(px(w / scale), px(h / scale)),
                            )
                        };
                        window.paint_quad(quad(
                            area(left, top, width, height),
                            px(height / scale / 2.),
                            track,
                            px(1.),
                            border,
                            BorderStyle::Solid,
                        ));
                        let x = if on {
                            left + width - gap - side
                        } else {
                            left + gap
                        };
                        window.paint_quad(
                            fill(area(x, top + gap, side, side), thumb)
                                .corner_radii(px(side / scale / 2.)),
                        );
                    },
                )
                .flex_none()
                .w(rems_from_px(28.))
                .h(rems_from_px(16.)),
            )
            .when_some(self.label, |this, label| {
                this.child(wrapping_label(label, cx))
            })
            .when_some(self.on_click, |this, handler| {
                this.on_click(move |event, window, cx| handler(event, window, cx))
            })
            .when_some(stop, |this, stop| stop.attach(this, cx))
    }
}
