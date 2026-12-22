use gpui::{
    AnyElement, Bounds, CursorStyle, Decorations, DispatchPhase, HitboxBehavior, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, Point, ResizeEdge, Size, Tiling, canvas, point,
};
use ui::prelude::*;

const RESIZE_EDGE: Pixels = px(6.);

pub(crate) fn window_frame(content: impl IntoElement, window: &Window) -> AnyElement {
    let Decorations::Client { tiling } = window.window_decorations() else {
        return div().size_full().child(content).into_any_element();
    };
    if tiling.is_tiled() {
        return div().size_full().child(content).into_any_element();
    }

    div()
        .id("window-frame")
        .relative()
        .size_full()
        .child(content)
        .child(
            canvas(
                |_, window, _| {
                    window.insert_hitbox(
                        Bounds::new(
                            point(px(0.), px(0.)),
                            window.window_bounds().get_bounds().size,
                        ),
                        HitboxBehavior::Normal,
                    )
                },
                move |_, hitbox, window, _| {
                    let size = window.window_bounds().get_bounds().size;
                    if let Some(edge) = resize_edge(window.mouse_position(), size, tiling) {
                        window.set_cursor_style(cursor_for(edge), &hitbox);
                    }
                    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture || event.button != MouseButton::Left {
                            return;
                        }
                        let size = window.window_bounds().get_bounds().size;
                        if let Some(edge) = resize_edge(event.position, size, tiling) {
                            cx.stop_propagation();
                            window.start_window_resize(edge);
                        }
                    });
                    window.on_mouse_event(|event: &MouseMoveEvent, phase, window, _| {
                        if phase != DispatchPhase::Bubble {
                            return;
                        }
                        let size = window.window_bounds().get_bounds().size;
                        if near_edge(event.position, size) {
                            window.refresh();
                        }
                    });
                },
            )
            .absolute()
            .size_full(),
        )
        .into_any_element()
}

fn near_edge(position: Point<Pixels>, size: Size<Pixels>) -> bool {
    let band = RESIZE_EDGE * 3.;
    position.x < band
        || position.y < band
        || position.x > size.width - band
        || position.y > size.height - band
}

fn cursor_for(edge: ResizeEdge) -> CursorStyle {
    match edge {
        ResizeEdge::Top | ResizeEdge::Bottom => CursorStyle::ResizeUpDown,
        ResizeEdge::Left | ResizeEdge::Right => CursorStyle::ResizeLeftRight,
        ResizeEdge::TopLeft | ResizeEdge::BottomRight => CursorStyle::ResizeUpLeftDownRight,
        ResizeEdge::TopRight | ResizeEdge::BottomLeft => CursorStyle::ResizeUpRightDownLeft,
    }
}

fn resize_edge(position: Point<Pixels>, size: Size<Pixels>, tiling: Tiling) -> Option<ResizeEdge> {
    let top = !tiling.top && position.y < RESIZE_EDGE;
    let bottom = !tiling.bottom && position.y > size.height - RESIZE_EDGE;
    let left = !tiling.left && position.x < RESIZE_EDGE;
    let right = !tiling.right && position.x > size.width - RESIZE_EDGE;
    match (top, bottom, left, right) {
        (true, _, true, _) => Some(ResizeEdge::TopLeft),
        (true, _, _, true) => Some(ResizeEdge::TopRight),
        (_, true, true, _) => Some(ResizeEdge::BottomLeft),
        (_, true, _, true) => Some(ResizeEdge::BottomRight),
        (true, ..) => Some(ResizeEdge::Top),
        (_, true, ..) => Some(ResizeEdge::Bottom),
        (_, _, true, _) => Some(ResizeEdge::Left),
        (_, _, _, true) => Some(ResizeEdge::Right),
        _ => None,
    }
}
