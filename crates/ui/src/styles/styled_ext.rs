use gpui::{App, BoxShadow, ParentElement, SharedString, Styled, point, px};
use theme::ActiveTheme;

use crate::Clipped;

pub trait StyledExt: Styled + Sized {
    fn font_ui(self, cx: &App) -> Self {
        let fonts = &cx.theme().fonts;
        self.font_family(fonts.ui.clone()).text_size(fonts.ui_size)
    }

    fn font_mono(self, cx: &App) -> Self {
        self.font_family(cx.theme().fonts.mono.clone())
    }

    fn ellipsis(self, text: impl Into<SharedString>) -> Self
    where
        Self: ParentElement,
    {
        self.overflow_hidden().child(Clipped::new(text))
    }

    fn elevation_1(self, cx: &App) -> Self {
        let colors = &cx.theme().colors;
        self.bg(colors.elevated)
            .border_1()
            .border_color(colors.border)
            .rounded_md()
            .shadow(vec![BoxShadow {
                color: colors.shadow.opacity(0.5),
                offset: point(px(0.), px(2.)),
                blur_radius: px(8.),
                spread_radius: px(0.),
            }])
    }

    fn elevation_3(self, cx: &App) -> Self {
        let colors = &cx.theme().colors;
        self.bg(colors.elevated)
            .border_1()
            .border_color(colors.border)
            .rounded_xl()
            .shadow(vec![
                BoxShadow {
                    color: colors.shadow,
                    offset: point(px(0.), px(24.)),
                    blur_radius: px(64.),
                    spread_radius: px(-8.),
                },
                BoxShadow {
                    color: colors.shadow.opacity(0.4),
                    offset: point(px(0.), px(2.)),
                    blur_radius: px(6.),
                    spread_radius: px(0.),
                },
            ])
    }
}

impl<E: Styled> StyledExt for E {}
