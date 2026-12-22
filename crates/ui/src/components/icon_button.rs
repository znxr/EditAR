use gpui::{
    Action, App, ClickEvent, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use theme::ActiveTheme;

use super::ClickHandler;
use super::{DISABLED_OPACITY, key_binding_text::action_key};
use crate::{ButtonSize, ButtonStyle, Color, FocusStop, Icon, IconName, IconSize, Tooltip};

#[derive(IntoElement)]
pub struct IconButton {
    id: ElementId,
    icon: IconName,
    icon_size: IconSize,
    icon_color: Option<Color>,
    size: ButtonSize,
    style: ButtonStyle,
    selected: bool,
    disabled: bool,
    skip: bool,
    tooltip: Option<(SharedString, Option<SharedString>)>,
    on_click: Option<ClickHandler>,
}

impl IconButton {
    pub fn new(id: impl Into<ElementId>, icon: IconName) -> Self {
        Self {
            id: id.into(),
            icon,
            icon_size: IconSize::Small,
            icon_color: None,
            size: ButtonSize::Default,
            style: ButtonStyle::Ghost,
            selected: false,
            disabled: false,
            skip: false,
            tooltip: None,
            on_click: None,
        }
    }

    pub fn icon_size(mut self, size: IconSize) -> Self {
        self.icon_size = size;
        self
    }

    pub fn icon_color(mut self, color: impl Into<Color>) -> Self {
        self.icon_color = Some(color.into());
        self
    }

    pub fn size(mut self, size: ButtonSize) -> Self {
        self.size = size;
        self
    }

    pub fn style(mut self, style: ButtonStyle) -> Self {
        self.style = style;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn skip_focus(mut self) -> Self {
        self.skip = true;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn tooltip(mut self, title: impl Into<SharedString>) -> Self {
        self.tooltip = Some((title.into(), None));
        self
    }

    pub fn tooltip_with_key(
        mut self,
        title: impl Into<SharedString>,
        key: impl Into<SharedString>,
    ) -> Self {
        self.tooltip = Some((title.into(), Some(key.into())));
        self
    }

    pub fn tooltip_with_action(
        mut self,
        title: impl Into<SharedString>,
        action: &dyn Action,
        cx: &App,
    ) -> Self {
        self.tooltip = Some((title.into(), action_key(action, cx)));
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

impl RenderOnce for IconButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = self.style.colors(cx);
        let colors = cx.theme().colors;
        let interactive = !self.disabled;
        let stop = self
            .on_click
            .clone()
            .filter(|_| interactive && !self.skip)
            .map(|press| {
                FocusStop::new(
                    &self.id,
                    move |event, window, cx| press(event, window, cx),
                    window,
                    cx,
                )
            });
        let icon_color = match (self.selected, self.icon_color) {
            (true, _) => Color::Accent,
            (false, Some(color)) => color,
            (false, None) => Color::Custom(palette.fg),
        };

        div()
            .id(self.id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(self.size.height())
            .rounded_md()
            .bg(if self.selected {
                colors.element_selected
            } else {
                palette.bg
            })
            .when_some(palette.border, |this, border| {
                this.border_1().border_color(border)
            })
            .when(interactive, |this| {
                this.cursor_pointer()
                    .hover(|style| style.bg(palette.hover))
                    .active(|style| style.opacity(0.8))
            })
            .when(self.disabled, |this| this.opacity(DISABLED_OPACITY))
            .child(Icon::new(self.icon).size(self.icon_size).color(icon_color))
            .when_some(self.on_click.filter(|_| interactive), |this, handler| {
                this.on_click(move |event, window, cx| handler(event, window, cx))
            })
            .when_some(stop, |this, stop| stop.attach(this, cx))
            .when_some(self.tooltip, |this, (title, key)| {
                this.tooltip(Tooltip::with_key(title, key))
            })
    }
}
