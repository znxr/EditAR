use std::rc::Rc;

use gpui::{
    App, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use smallvec::SmallVec;
use theme::ActiveTheme;

use crate::{
    ButtonSize, Color, FocusStop, Icon, IconName, IconSize, StyledExt, h_flex, rems_from_px,
};

type SegmentHandler = Rc<dyn Fn(usize, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct SegmentedControl {
    id: ElementId,
    options: SmallVec<[(SharedString, Option<IconName>); 4]>,
    selected: usize,
    size: ButtonSize,
    full_width: bool,
    on_select: Option<SegmentHandler>,
}

impl SegmentedControl {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            options: SmallVec::new(),
            selected: 0,
            size: ButtonSize::Default,
            full_width: false,
            on_select: None,
        }
    }

    pub fn option(mut self, label: impl Into<SharedString>, icon: Option<IconName>) -> Self {
        self.options.push((label.into(), icon));
        self
    }

    pub fn selected(mut self, index: usize) -> Self {
        self.selected = index;
        self
    }

    pub fn size(mut self, size: ButtonSize) -> Self {
        self.size = size;
        self
    }

    pub fn full_width(mut self) -> Self {
        self.full_width = true;
        self
    }

    pub fn on_select(mut self, handler: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for SegmentedControl {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = cx.theme().colors;
        let segment_height = self.size.height() - rems_from_px(4.);
        let text_size = match self.size {
            ButtonSize::Compact => rems_from_px(11.5),
            ButtonSize::Default | ButtonSize::Large => rems_from_px(12.5),
        };
        let selected = self.selected;
        let full_width = self.full_width;
        let count = self.options.len();
        let stop = self.on_select.clone().map(|select| {
            FocusStop::new(&self.id, |_, _, _| {}, window, cx).on_key(move |key, window, cx| {
                match key {
                    "right" | "down" => select((selected + 1) % count, window, cx),
                    "left" | "up" => select((selected + count - 1) % count, window, cx),
                    _ => {}
                }
            })
        });

        let segments = self
            .options
            .into_iter()
            .enumerate()
            .map(|(ix, (label, icon))| {
                let active = ix == selected;
                let handler = self.on_select.clone();
                let fg = if active {
                    colors.text
                } else {
                    colors.text_muted
                };
                h_flex()
                    .id(ix)
                    .h(segment_height)
                    .px_2p5()
                    .gap_1p5()
                    .justify_center()
                    .rounded(px(5.))
                    .text_size(text_size)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(fg)
                    .cursor_pointer()
                    .when(full_width, |this| this.flex_1().min_w_0())
                    .map(|this| {
                        if active {
                            this.bg(colors.tab_active)
                                .border_1()
                                .border_color(colors.border)
                        } else {
                            this.hover(|style| style.text_color(colors.text))
                        }
                    })
                    .when_some(icon, |this, icon| {
                        this.child(
                            Icon::new(icon)
                                .size(IconSize::Small)
                                .color(Color::Custom(fg)),
                        )
                    })
                    .when(!label.is_empty(), |this| {
                        this.child(if full_width {
                            div().min_w_0().ellipsis(label)
                        } else {
                            div().flex_none().whitespace_nowrap().child(label)
                        })
                    })
                    .when_some(handler, |this, handler| {
                        this.on_click(move |_, window, cx| handler(ix, window, cx))
                    })
            });

        h_flex()
            .id(self.id)
            .flex_none()
            .h(self.size.height())
            .p(rems_from_px(2.))
            .gap(rems_from_px(2.))
            .rounded_md()
            .bg(colors.element)
            .border_1()
            .border_color(colors.border_variant)
            .when(full_width, |this| this.w_full())
            .children(segments)
            .when_some(stop, |this, stop| stop.attach(this, cx))
    }
}
