use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, Context, ElementId, InteractiveElement, IntoElement,
    ParentElement, Rems, RenderOnce, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder,
};
use smallvec::SmallVec;
use theme::ActiveTheme;

use crate::{ContextMenu, ContextMenuBuilder, ContextMenuExt};

use super::ClickHandler;
use crate::{Color, FocusStop, Icon, IconName, IconSize, h_flex, list_row_height, rems_from_px};

const INSET: Rems = rems_from_px(6.);

#[derive(IntoElement)]
pub struct ListItem {
    id: ElementId,
    depth: usize,
    toggle: Option<bool>,
    start: Option<AnyElement>,
    end: Option<AnyElement>,
    children: SmallVec<[AnyElement; 2]>,
    selected: bool,
    list: Option<gpui::FocusHandle>,
    height: Option<Rems>,
    skip: bool,
    on_click: Option<ClickHandler>,
    context_menu: Option<ContextMenuBuilder>,
}

impl ListItem {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            depth: 0,
            toggle: None,
            start: None,
            end: None,
            children: SmallVec::new(),
            selected: false,
            list: None,
            height: None,
            skip: false,
            on_click: None,
            context_menu: None,
        }
    }

    pub fn depth(mut self, depth: usize) -> Self {
        self.depth = depth;
        self
    }

    pub fn toggle(mut self, expanded: Option<bool>) -> Self {
        self.toggle = expanded;
        self
    }

    pub fn start_slot(mut self, element: impl IntoElement) -> Self {
        self.start = Some(element.into_any_element());
        self
    }

    pub fn end_slot(mut self, element: impl IntoElement) -> Self {
        self.end = Some(element.into_any_element());
        self
    }

    pub fn skip_focus(mut self) -> Self {
        self.skip = true;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn height(mut self, height: Rems) -> Self {
        self.height = Some(height);
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(std::rc::Rc::new(handler));
        self
    }

    pub fn in_list(mut self, focus: &gpui::FocusHandle) -> Self {
        self.list = Some(focus.clone());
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

impl ParentElement for ListItem {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for ListItem {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let stop = self.on_click.clone().filter(|_| !self.skip).map(|press| {
            FocusStop::new(
                &self.id,
                move |event, window, cx| press(event, window, cx),
                window,
                cx,
            )
        });
        let owner = if self.selected { self.list } else { None };
        let owner = owner.or_else(|| {
            let focused = stop.as_ref().is_some_and(|stop| stop.focused);
            window.focused(cx).filter(|_| focused)
        });
        let spot = owner
            .zip(self.context_menu.clone())
            .map(|(owner, menu)| crate::menu_spot(&owner, menu));
        let height = self.height.unwrap_or_else(|| list_row_height(cx));
        let colors = cx.theme().colors;
        let disclosure = match self.toggle {
            Some(expanded) => Icon::new(if expanded {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .size(IconSize::XSmall)
            .color(Color::IconMuted)
            .into_any_element(),
            None => div()
                .w(IconSize::XSmall.px())
                .flex_none()
                .into_any_element(),
        };

        h_flex()
            .id(self.id)
            .w_full()
            .min_w_0()
            .h(height)
            .flex_none()
            .pl(crate::fit(14., 11.) * self.depth as f32 + INSET)
            .pr_2()
            .gap(crate::fit(6., 5.))
            .rounded_md()
            .cursor_pointer()
            .text_color(colors.text)
            .map(|this| {
                if self.selected {
                    this.bg(colors.element_selected)
                } else {
                    this.hover(|style| style.bg(colors.element_hover))
                }
            })
            .child(disclosure)
            .when_some(self.start, |this, start| {
                this.child(h_flex().flex_none().child(start))
            })
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .gap_1p5()
                    .children(content_slots(self.children)),
            )
            .when_some(self.end, |this, end| {
                this.child(h_flex().flex_none().ml_1p5().gap_1().child(end))
            })
            .when_some(self.on_click, |this, handler| {
                this.on_click(move |event, window, cx| handler(event, window, cx))
            })
            .children(spot)
            .when_some(stop, |this, stop| stop.ring(this, gpui::px(0.), cx))
            .when_some(self.context_menu, |this, builder| {
                this.context_menu(move |menu, window, cx| builder(menu, window, cx))
            })
    }
}

fn content_slots(children: SmallVec<[AnyElement; 2]>) -> impl Iterator<Item = AnyElement> {
    let last = children.len().saturating_sub(1);
    children.into_iter().enumerate().map(move |(ix, child)| {
        if ix == last {
            div().flex_1().min_w_0().child(child).into_any_element()
        } else {
            div().flex_none().child(child).into_any_element()
        }
    })
}
