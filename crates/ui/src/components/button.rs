use gpui::{
    App, ClickEvent, ElementId, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    Rems, RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, transparent_black,
};
use theme::ActiveTheme;

use super::{ClickHandler, DISABLED_OPACITY};
use crate::{
    Color, FocusStop, Icon, IconName, IconSize, Kbd, StyledExt, Tooltip, h_flex, rems_from_px,
};

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum ButtonStyle {
    Filled,
    #[default]
    Subtle,
    Outlined,
    Ghost,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum ButtonSize {
    Compact,
    #[default]
    Default,
    Large,
}

impl ButtonSize {
    pub fn height(self) -> Rems {
        rems_from_px(self.design_height())
    }

    fn design_height(self) -> f32 {
        let (comfortable, compact) = match self {
            Self::Compact => (22., 19.),
            Self::Default => (28., 23.),
            Self::Large => (34., 28.),
        };
        theme::Density::current().pick(comfortable, compact)
    }

    fn padding(self) -> Rems {
        match self {
            Self::Compact => crate::fit(6., 5.),
            Self::Default => crate::fit(10., 8.),
            Self::Large => crate::fit(14., 10.),
        }
    }

    fn text(self) -> Rems {
        rems_from_px(match self {
            Self::Compact => 12.,
            Self::Default | Self::Large => 13.,
        })
    }
}

pub(crate) struct ButtonColors {
    pub bg: Hsla,
    pub hover: Hsla,
    pub fg: Hsla,
    pub border: Option<Hsla>,
}

impl ButtonStyle {
    pub(crate) fn colors(self, cx: &App) -> ButtonColors {
        let colors = &cx.theme().colors;
        match self {
            Self::Filled => ButtonColors {
                bg: colors.accent,
                hover: colors.accent_hover,
                fg: colors.text_on_accent,
                border: None,
            },
            Self::Subtle => ButtonColors {
                bg: colors.element,
                hover: colors.element_active,
                fg: colors.text,
                border: Some(colors.border),
            },
            Self::Outlined => ButtonColors {
                bg: transparent_black(),
                hover: colors.element_hover,
                fg: colors.text,
                border: Some(colors.border),
            },
            Self::Ghost => ButtonColors {
                bg: transparent_black(),
                hover: colors.element_hover,
                fg: colors.text_muted,
                border: None,
            },
        }
    }
}

#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: SharedString,
    icon: Option<IconName>,
    icon_color: Option<Color>,
    end_icon: Option<IconName>,
    key_hint: Option<SharedString>,
    tooltip: Option<SharedString>,
    style: ButtonStyle,
    size: ButtonSize,
    selected: bool,
    disabled: bool,
    full_width: bool,
    spread: bool,
    muted: bool,
    skip: bool,
    on_click: Option<ClickHandler>,
}

impl Button {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            icon_color: None,
            end_icon: None,
            key_hint: None,
            tooltip: None,
            style: ButtonStyle::default(),
            size: ButtonSize::default(),
            selected: false,
            disabled: false,
            full_width: false,
            spread: false,
            muted: false,
            skip: false,
            on_click: None,
        }
    }

    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn icon_color(mut self, color: Color) -> Self {
        self.icon_color = Some(color);
        self
    }

    pub fn end_icon(mut self, icon: IconName) -> Self {
        self.end_icon = Some(icon);
        self
    }

    pub fn key_hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.key_hint = Some(hint.into()).filter(|hint| !hint.is_empty());
        self
    }

    pub fn tooltip(mut self, tooltip: impl Into<SharedString>) -> Self {
        self.tooltip = Some(tooltip.into());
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

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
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

    pub fn spread(mut self) -> Self {
        self.spread = true;
        self
    }

    pub fn muted(mut self, muted: bool) -> Self {
        self.muted = muted;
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

impl RenderOnce for Button {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = self.style.colors(cx);
        let selected_bg = cx.theme().colors.element_selected;
        let accent_fg = cx.theme().colors.text_accent;
        let placeholder_fg = cx.theme().colors.text_placeholder;
        let fg = match (self.selected, self.muted) {
            (true, _) => accent_fg,
            (false, true) => placeholder_fg,
            (false, false) => palette.fg,
        };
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
        let icon_color = Color::Custom(fg);

        h_flex()
            .id(self.id)
            .flex_none()
            .map(|this| {
                if self.spread {
                    this.justify_between()
                } else {
                    this.justify_center()
                }
            })
            .gap(crate::fit(6., 4.))
            .h(self.size.height())
            .px(self.size.padding())
            .rounded_md()
            .text_size(self.size.text())
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .bg(if self.selected {
                selected_bg
            } else {
                palette.bg
            })
            .when(self.full_width, |this| this.w_full().min_w_0())
            .when_some(palette.border, |this, border| {
                this.border_1().border_color(border)
            })
            .when(interactive, |this| {
                this.cursor_pointer()
                    .hover(|style| style.bg(palette.hover))
                    .active(|style| style.opacity(0.85))
            })
            .when(self.disabled, |this| this.opacity(DISABLED_OPACITY))
            .when_some(self.icon, |this, icon| {
                let color = self.icon_color.unwrap_or(icon_color);
                this.child(Icon::new(icon).size(IconSize::Small).color(color))
            })
            .child(div().whitespace_nowrap().map(|this| {
                if self.spread {
                    this.flex_1().min_w_0().ellipsis(self.label)
                } else if self.full_width {
                    this.min_w_0().ellipsis(self.label)
                } else {
                    this.child(self.label)
                }
            }))
            .when_some(self.end_icon, |this, icon| {
                this.child(Icon::new(icon).size(IconSize::XSmall).color(icon_color))
            })
            .when_some(self.key_hint, |this, hint| {
                this.child(
                    div()
                        .flex_none()
                        .ml_1()
                        .child(Kbd::new(hint).on_accent(self.style == ButtonStyle::Filled)),
                )
            })
            .when_some(self.on_click.filter(|_| interactive), |this, handler| {
                this.on_click(move |event, window, cx| handler(event, window, cx))
            })
            .when_some(stop, |this, stop| stop.attach(this, cx))
            .when_some(self.tooltip, |this, tooltip| {
                this.tooltip(Tooltip::text(tooltip))
            })
    }
}
