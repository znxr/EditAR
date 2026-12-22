use std::{rc::Rc, time::Duration};

use gpui::{
    Animation, AnimationExt, App, ClickEvent, Context, ElementId, InteractiveElement, IntoElement,
    ParentElement, Rems, RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use theme::ActiveTheme;

use crate::{ContextMenu, ContextMenuBuilder, ContextMenuExt};

use super::ClickHandler;
use crate::{Color, Icon, IconName, IconSize, StyledExt, h_flex, rems_from_px};

const TAB_LABEL_MAX_WIDTH: Rems = rems_from_px(240.);

#[derive(IntoElement)]
pub struct Tab {
    id: ElementId,
    label: SharedString,
    icon: Option<(IconName, Color)>,
    worker: Option<(IconName, bool)>,
    active: bool,
    quiet: bool,
    dirty: bool,
    pinned: bool,
    on_click: Option<ClickHandler>,
    on_close: Option<ClickHandler>,
    context_menu: Option<ContextMenuBuilder>,
}

impl Tab {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            worker: None,
            active: false,
            quiet: false,
            dirty: false,
            on_click: None,
            on_close: None,
            pinned: false,
            context_menu: None,
        }
    }

    pub fn icon(mut self, icon: IconName, color: impl Into<Color>) -> Self {
        self.icon = Some((icon, color.into()));
        self
    }

    pub fn worker(mut self, worker: Option<(IconName, bool)>) -> Self {
        self.worker = worker;
        self
    }

    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    pub fn quiet(mut self, quiet: bool) -> Self {
        self.quiet = quiet;
        self
    }

    pub fn pinned(mut self, pinned: bool) -> Self {
        self.pinned = pinned;
        self
    }

    pub fn dirty(mut self, dirty: bool) -> Self {
        self.dirty = dirty;
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(std::rc::Rc::new(handler));
        self
    }

    pub fn on_close(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_close = Some(std::rc::Rc::new(handler));
        self
    }

    pub fn context_menu(
        mut self,
        builder: impl Fn(ContextMenu, &mut Window, &mut Context<ContextMenu>) -> ContextMenu + 'static,
    ) -> Self {
        self.context_menu = Some(Rc::new(builder));
        self
    }
}

impl RenderOnce for Tab {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = &cx.theme().colors;
        let group: SharedString = format!("tab-{}", self.id).into();
        let close_id = ElementId::Name(format!("{}-close", self.id).into());
        let show_dirty = self.dirty;

        let mark = if self.pinned {
            IconName::Pin
        } else {
            IconName::Close
        };
        let close = div()
            .id(close_id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(rems_from_px(16.))
            .rounded(px(4.))
            .cursor_pointer()
            .hover(|style| style.bg(colors.element_active))
            .child(
                div()
                    .when(show_dirty || !(self.active || self.pinned), |this| {
                        this.invisible()
                            .group_hover(group.clone(), |style| style.visible())
                    })
                    .child(Icon::new(mark).size(IconSize::XSmall)),
            )
            .when(show_dirty, |this| {
                this.child(
                    div()
                        .absolute()
                        .size(rems_from_px(6.))
                        .rounded_full()
                        .bg(colors.text_muted)
                        .group_hover(group.clone(), |style| style.invisible()),
                )
            })
            .when_some(self.on_close, |this, handler| {
                this.on_click(move |event, window, cx| {
                    cx.stop_propagation();
                    handler(event, window, cx)
                })
            });

        h_flex()
            .id(self.id)
            .group(group.clone())
            .relative()
            .flex_none()
            .h_full()
            .pl_3()
            .pr_1p5()
            .gap_2()
            .border_r_1()
            .border_color(colors.border_variant)
            .cursor_pointer()
            .text_size(rems_from_px(12.5))
            .map(|this| {
                if self.active {
                    this.bg(colors.tab_active).text_color(colors.text)
                } else {
                    this.bg(colors.tab_bar)
                        .text_color(colors.text_muted)
                        .hover(|style| style.text_color(colors.text))
                }
            })
            .when(self.active, |this| {
                this.child(div().absolute().top_0().left_0().right_0().h(px(2.)).bg(
                    if self.quiet {
                        colors.border
                    } else {
                        colors.accent
                    },
                ))
            })
            .when_some(self.icon, |this, (icon, color)| {
                this.child(Icon::new(icon).size(IconSize::Small).color(color))
            })
            .when_some(self.worker, |this, (icon, busy)| {
                let icon = Icon::new(icon).size(IconSize::Small).color(Color::Accent);
                this.child(if busy {
                    div()
                        .child(icon)
                        .with_animation(
                            "tab-worker",
                            Animation::new(Duration::from_millis(1400)).repeat(),
                            |this, delta| {
                                this.opacity(0.35 + 0.65 * (1. - (delta * 2. - 1.).abs()))
                            },
                        )
                        .into_any_element()
                } else {
                    icon.into_any_element()
                })
            })
            .child(
                div()
                    .min_w_0()
                    .max_w(TAB_LABEL_MAX_WIDTH)
                    .ellipsis()
                    .child(self.label),
            )
            .child(close)
            .when_some(self.on_click, |this, handler| {
                this.on_click(move |event, window, cx| handler(event, window, cx))
            })
            .when_some(self.context_menu, |this, builder| {
                this.context_menu(move |menu, window, cx| builder(menu, window, cx))
            })
    }
}
