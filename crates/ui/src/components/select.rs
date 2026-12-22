use std::{cell::Cell, rc::Rc};

use gpui::{
    App, Bounds, Corner, ElementId, EntityId, IntoElement, ParentElement, Pixels, RenderOnce,
    SharedString, Styled, Window, canvas, div, point, prelude::FluentBuilder, px,
};

use crate::{
    Button, ButtonSize, ButtonStyle, ContextMenu, ContextMenuItem, IconName, is_overlay_view_open,
    show_overlay,
};

type SelectHandler = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone)]
pub struct SelectOption {
    label: SharedString,
    icon: Option<IconName>,
    detail: Option<SharedString>,
    selected: bool,
    handler: Option<SelectHandler>,
}

impl SelectOption {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            detail: None,
            selected: false,
            handler: None,
        }
    }

    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn on_select(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.handler = Some(Rc::new(handler));
        self
    }

    fn menu_item(&self) -> ContextMenuItem {
        let mut item = ContextMenuItem::new(self.label.clone()).checked(self.selected);
        if let Some(icon) = self.icon {
            item = item.icon(icon);
        }
        if let Some(detail) = self.detail.clone() {
            item = item.detail(detail);
        }
        if let Some(handler) = self.handler.clone() {
            item = item.on_click(move |window, cx| handler(window, cx));
        }
        item
    }
}

#[derive(IntoElement)]
pub struct Select {
    id: ElementId,
    label: SharedString,
    icon: Option<IconName>,
    style: ButtonStyle,
    size: ButtonSize,
    placeholder: bool,
    disabled: bool,
    full_width: bool,
    tooltip: Option<SharedString>,
    options: Vec<SelectOption>,
}

impl Select {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            style: ButtonStyle::Subtle,
            size: ButtonSize::Default,
            placeholder: false,
            disabled: false,
            full_width: false,
            tooltip: None,
            options: Vec::new(),
        }
    }

    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn style(mut self, style: ButtonStyle) -> Self {
        self.style = style;
        self
    }

    pub fn size(mut self, size: ButtonSize) -> Self {
        self.size = size;
        self
    }

    pub fn placeholder(mut self, placeholder: bool) -> Self {
        self.placeholder = placeholder;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn full_width(mut self) -> Self {
        self.full_width = true;
        self
    }

    pub fn tooltip(mut self, tooltip: impl Into<SharedString>) -> Self {
        self.tooltip = Some(tooltip.into());
        self
    }

    pub fn option(mut self, option: SelectOption) -> Self {
        self.options.push(option);
        self
    }

    pub fn options(mut self, options: impl IntoIterator<Item = SelectOption>) -> Self {
        self.options.extend(options);
        self
    }
}

impl RenderOnce for Select {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let options: Rc<[SelectOption]> = self.options.into();
        let (anchor, menu) = window
            .use_keyed_state(self.id.clone(), cx, |_, _| {
                (
                    Rc::new(Cell::new(Bounds::<Pixels>::default())),
                    Rc::new(Cell::new(None::<EntityId>)),
                )
            })
            .read(cx)
            .clone();
        let probe = anchor.clone();
        let open = menu.get().is_some_and(|id| is_overlay_view_open(id, cx));
        let tooltip = self.tooltip.filter(|_| !open);
        let full_width = self.full_width;

        let button = Button::new(self.id, self.label)
            .style(self.style)
            .size(self.size)
            .end_icon(IconName::ChevronDown)
            .muted(self.placeholder)
            .disabled(self.disabled)
            .when(full_width, |this| this.full_width().spread())
            .when_some(self.icon, |this, icon| this.icon(icon))
            .when_some(tooltip, |this, tooltip| this.tooltip(tooltip))
            .on_click(move |event, window, cx| {
                let options = options.clone();
                let bounds = anchor.get();
                let position = if bounds.size.width > px(0.) {
                    point(bounds.left(), bounds.bottom() + px(4.))
                } else {
                    event.position() + point(px(0.), px(10.))
                };
                let view = ContextMenu::build(window, cx, |list, _, _| {
                    options
                        .iter()
                        .fold(list, |list, option| list.item(option.menu_item()))
                });
                menu.set(Some(view.entity_id()));
                show_overlay(view, position, Corner::TopLeft, window, cx);
            });
        div()
            .relative()
            .min_w_0()
            .when(full_width, |this| this.w_full())
            .child(button)
            .child(
                canvas(move |bounds, _, _| probe.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            )
    }
}
