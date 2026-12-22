use gpui::{
    App, Bounds, Div, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels,
    RenderOnce, ScrollHandle, Stateful, StatefulInteractiveElement, StyleRefinement, Styled,
    Window, canvas, div, fill, linear_color_stop, linear_gradient, point, px, size,
    transparent_black,
};
use theme::ActiveTheme;

use super::IconName;

const DEPTH: Pixels = px(34.);

#[derive(IntoElement)]
pub struct EdgeFade {
    handle: ScrollHandle,
    color: Option<Hsla>,
}

impl EdgeFade {
    pub fn new(handle: &ScrollHandle) -> Self {
        Self {
            handle: handle.clone(),
            color: None,
        }
    }

    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }
}

impl RenderOnce for EdgeFade {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = cx.theme().colors;
        let color = self.color.unwrap_or(colors.elevated);
        canvas(
            |_, _, _| {},
            move |area, _, window, cx| {
                let (above, most) = (-self.handle.offset().y, self.handle.max_offset().height);
                let depth = DEPTH.min(area.size.height / 3.);
                let solid = Hsla { a: 1., ..color };
                let clear = Hsla { a: 0., ..solid };
                for (hidden, top) in [(above, true), (most - above, false)] {
                    if hidden <= px(8.) {
                        continue;
                    }
                    let strength = (hidden / px(24.)).min(1.);
                    let y = if top {
                        area.top()
                    } else {
                        area.bottom() - depth
                    };
                    let shade = linear_gradient(
                        if top { 180. } else { 0. },
                        linear_color_stop(solid.opacity(strength), 0.25),
                        linear_color_stop(clear, 1.),
                    );
                    window.paint_quad(fill(
                        Bounds::new(point(area.left(), y), size(area.size.width, depth)),
                        shade,
                    ));
                    let side = px(12.);
                    let place = point(
                        area.center().x - side / 2.,
                        if top {
                            area.top() + px(2.)
                        } else {
                            area.bottom() - side - px(2.)
                        },
                    );
                    let icon = if top {
                        IconName::ChevronUp
                    } else {
                        IconName::ChevronDown
                    };
                    let tint = if strength < 1. {
                        transparent_black()
                    } else {
                        colors.text_muted
                    };
                    let _ = window.paint_svg(
                        Bounds::new(place, size(side, side)),
                        icon.path().into(),
                        gpui::TransformationMatrix::unit(),
                        tint,
                        cx,
                    );
                }
            },
        )
        .absolute()
        .inset_0()
    }
}

#[derive(IntoElement)]
pub struct Faded {
    id: ElementId,
    frame: Div,
    body: Stateful<Div>,
    color: Option<Hsla>,
}

impl Faded {
    pub fn new(id: impl Into<ElementId>, body: Div) -> Self {
        let id = id.into();
        Self {
            frame: div(),
            body: body.id(id.clone()),
            id,
            color: None,
        }
    }

    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }
}

impl Styled for Faded {
    fn style(&mut self) -> &mut StyleRefinement {
        self.frame.style()
    }
}

impl RenderOnce for Faded {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let handle = window
            .use_keyed_state(self.id, cx, |_, _| ScrollHandle::new())
            .read(cx)
            .clone();
        let fade = EdgeFade {
            handle: handle.clone(),
            color: self.color,
        };
        self.frame
            .relative()
            .child(self.body.overflow_y_scroll().track_scroll(&handle))
            .child(fade)
    }
}
