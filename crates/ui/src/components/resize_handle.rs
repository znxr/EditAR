use std::rc::Rc;

use gpui::{
    App, AppContext, CursorStyle, EmptyView, InteractiveElement, IntoElement, ParentElement,
    Pixels, RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use theme::ActiveTheme;

const HIT_AREA: Pixels = px(6.);
const LINE_THICKNESS: Pixels = px(2.);

type ResetHandler = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(Clone, Debug)]
pub struct DraggedResize {
    pub id: SharedString,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ResizeAxis {
    Vertical,
    Horizontal,
}

#[derive(IntoElement)]
pub struct ResizeHandle {
    id: SharedString,
    axis: ResizeAxis,
    on_reset: Option<ResetHandler>,
}

impl ResizeHandle {
    pub fn vertical(id: impl Into<SharedString>) -> Self {
        Self::new(id.into(), ResizeAxis::Vertical)
    }

    pub fn horizontal(id: impl Into<SharedString>) -> Self {
        Self::new(id.into(), ResizeAxis::Horizontal)
    }

    fn new(id: SharedString, axis: ResizeAxis) -> Self {
        Self {
            id,
            axis,
            on_reset: None,
        }
    }

    pub fn on_reset(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_reset = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for ResizeHandle {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = &cx.theme().colors;
        let accent = colors.resize_handle;
        let group: SharedString = format!("resize-handle-{}", self.id).into();
        let offset = (HIT_AREA - px(1.)) / 2.;
        let line_offset = (HIT_AREA - LINE_THICKNESS) / 2.;
        let dragged = DraggedResize {
            id: self.id.clone(),
        };

        let line = div()
            .absolute()
            .invisible()
            .bg(accent)
            .group_hover(group.clone(), |style| style.visible());

        let hit_area = div()
            .id(self.id.clone())
            .group(group.clone())
            .absolute()
            .occlude()
            .map(|this| match self.axis {
                ResizeAxis::Vertical => this
                    .top_0()
                    .bottom_0()
                    .left(-offset)
                    .w(HIT_AREA)
                    .cursor(CursorStyle::ResizeColumn)
                    .child(line.top_0().bottom_0().left(line_offset).w(LINE_THICKNESS)),
                ResizeAxis::Horizontal => this
                    .left_0()
                    .right_0()
                    .top(-offset)
                    .h(HIT_AREA)
                    .cursor(CursorStyle::ResizeRow)
                    .child(line.left_0().right_0().top(line_offset).h(LINE_THICKNESS)),
            })
            .on_drag(dragged, |_, _, _, cx| cx.new(|_| EmptyView))
            .when_some(self.on_reset, |this, handler| {
                this.on_click(move |event, window, cx| {
                    if event.click_count() >= 2 {
                        handler(window, cx);
                    }
                })
            });

        div()
            .relative()
            .flex_none()
            .bg(colors.border_variant)
            .map(|this| match self.axis {
                ResizeAxis::Vertical => this.w(px(1.)).h_full(),
                ResizeAxis::Horizontal => this.h(px(1.)).w_full(),
            })
            .child(hit_area)
    }
}
