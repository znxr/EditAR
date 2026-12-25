use gpui::{Decorations, Hsla, WindowControlArea, rgb, svg};
use ui::prelude::*;

const CAPTION_BUTTON_WIDTH: Pixels = px(46.);
const CAPTION_ICON_SIZE: Pixels = px(10.);
const CAPTION_CLOSE_HOVER: u32 = 0xc42b1c;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Caption {
    Minimize,
    Maximize,
    Restore,
    Close,
}

impl Caption {
    fn id(self) -> &'static str {
        match self {
            Self::Minimize => "caption-minimize",
            Self::Maximize => "caption-maximize",
            Self::Restore => "caption-restore",
            Self::Close => "caption-close",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Minimize => "icons/caption/minimize.svg",
            Self::Maximize => "icons/caption/maximize.svg",
            Self::Restore => "icons/caption/restore.svg",
            Self::Close => "icons/caption/close.svg",
        }
    }

    fn area(self) -> WindowControlArea {
        match self {
            Self::Minimize => WindowControlArea::Min,
            Self::Maximize | Self::Restore => WindowControlArea::Max,
            Self::Close => WindowControlArea::Close,
        }
    }

    fn perform(self, window: &mut Window, cx: &mut App) {
        match self {
            Self::Minimize => window.minimize_window(),
            Self::Maximize | Self::Restore => window.zoom_window(),
            Self::Close => {
                let workspace = window.root::<crate::workspace::Workspace>().flatten();
                if workspace
                    .is_none_or(|this| this.update(cx, |this, cx| this.may_close(window, cx)))
                {
                    window.remove_window()
                }
            }
        }
    }
}

pub(crate) fn drag_area(window: &Window) -> impl IntoElement {
    let inset = if window.is_maximized() {
        px(0.)
    } else {
        px(5.)
    };
    div().id("title-edge").absolute().inset_0().occlude().child(
        div()
            .id("title-drag")
            .absolute()
            .top(inset)
            .left_0()
            .right_0()
            .bottom_0()
            .window_control_area(WindowControlArea::Drag),
    )
}

#[derive(IntoElement)]
pub(crate) struct CaptionButtons {
    minimize: bool,
    maximize: bool,
    maximized: bool,
}

impl CaptionButtons {
    pub(crate) fn for_window(window: &Window) -> Option<Self> {
        if cfg!(target_os = "macos") || window.is_fullscreen() {
            return None;
        }
        let maximized = window.is_maximized();
        if cfg!(target_os = "windows") {
            return Some(Self {
                minimize: true,
                maximize: true,
                maximized,
            });
        }
        match window.window_decorations() {
            Decorations::Client { .. } => {
                let controls = window.window_controls();
                Some(Self {
                    minimize: controls.minimize,
                    maximize: controls.maximize,
                    maximized,
                })
            }
            Decorations::Server => None,
        }
    }
}

impl RenderOnce for CaptionButtons {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let zoom = if self.maximized {
            Caption::Restore
        } else {
            Caption::Maximize
        };
        h_flex()
            .id("caption-buttons")
            .flex_none()
            .h_full()
            .when(self.minimize, |this| {
                this.child(caption_button(Caption::Minimize, cx))
            })
            .when(self.maximize, |this| this.child(caption_button(zoom, cx)))
            .child(caption_button(Caption::Close, cx))
    }
}

fn caption_button(caption: Caption, cx: &App) -> impl IntoElement {
    let colors = cx.theme().colors;
    let (hover_bg, active_bg, hover_fg) = if caption == Caption::Close {
        let close = Hsla::from(rgb(CAPTION_CLOSE_HOVER));
        (close, close.opacity(0.9), gpui::white())
    } else {
        (colors.element_hover, colors.element_active, colors.text)
    };
    let group = caption.id();

    h_flex()
        .id(caption.id())
        .group(group)
        .flex_none()
        .w(CAPTION_BUTTON_WIDTH)
        .h_full()
        .justify_center()
        .occlude()
        .hover(|style| style.bg(hover_bg))
        .active(|style| style.bg(active_bg))
        .map(|this| {
            if cfg!(target_os = "windows") {
                this.window_control_area(caption.area())
            } else {
                this.on_click(move |_, window, cx| caption.perform(window, cx))
            }
        })
        .child(
            svg()
                .path(caption.icon())
                .size(CAPTION_ICON_SIZE)
                .flex_none()
                .text_color(colors.text)
                .group_hover(group, |style| style.text_color(hover_fg)),
        )
}
