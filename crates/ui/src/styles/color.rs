use gpui::{App, Hsla};
use theme::ActiveTheme;

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub enum Color {
    #[default]
    Default,
    Muted,
    Placeholder,
    Disabled,
    Icon,
    IconMuted,
    Accent,
    OnAccent,
    Success,
    Warning,
    Danger,
    Info,
    Custom(Hsla),
}

impl Color {
    pub fn hsla(self, cx: &App) -> Hsla {
        let colors = &cx.theme().colors;
        match self {
            Self::Default => colors.text,
            Self::Muted => colors.text_muted,
            Self::Placeholder => colors.text_placeholder,
            Self::Disabled => colors.text_disabled,
            Self::Icon => colors.icon,
            Self::IconMuted => colors.icon_muted,
            Self::Accent => colors.text_accent,
            Self::OnAccent => colors.text_on_accent,
            Self::Success => colors.success,
            Self::Warning => colors.warning,
            Self::Danger => colors.danger,
            Self::Info => colors.info,
            Self::Custom(color) => color,
        }
    }
}

impl From<Hsla> for Color {
    fn from(color: Hsla) -> Self {
        Self::Custom(color)
    }
}
