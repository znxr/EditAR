use gpui::{
    AnyElement, App, Bounds, DispatchPhase, Div, HitboxBehavior, InteractiveElement, IntoElement,
    ListOffset, ListState, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, Pixels, RenderOnce, ScrollHandle, SharedString, StatefulInteractiveElement,
    Styled, UniformListScrollHandle, Window, canvas, div, fill, point, prelude::FluentBuilder, px,
    size,
};
use theme::ActiveTheme;

const WIDTH: Pixels = px(10.);

const ROW: Pixels = px(60.);

#[derive(Clone)]
pub enum Handle {
    Pixels(ScrollHandle),
    Items(ListState),
}

impl From<ScrollHandle> for Handle {
    fn from(handle: ScrollHandle) -> Self {
        Self::Pixels(handle)
    }
}

impl From<ListState> for Handle {
    fn from(list: ListState) -> Self {
        Self::Items(list)
    }
}

impl Handle {
    fn max_offset(&self) -> gpui::Size<Pixels> {
        match self {
            Self::Pixels(handle) => handle.max_offset(),
            Self::Items(list) => size(px(0.), ROW * list.item_count().saturating_sub(1) as f32),
        }
    }

    fn offset(&self) -> gpui::Point<Pixels> {
        match self {
            Self::Pixels(handle) => handle.offset(),
            Self::Items(list) => {
                let top = list.logical_scroll_top();
                let height = list
                    .bounds_for_item(top.item_ix)
                    .map(|item| item.size.height);
                let part = height.map_or(0., |height| top.offset_in_item / height.max(px(1.)));
                point(px(0.), -ROW * (top.item_ix as f32 + part))
            }
        }
    }

    fn set_offset(&self, offset: gpui::Point<Pixels>) {
        match self {
            Self::Pixels(handle) => handle.set_offset(offset),
            Self::Items(list) => list.scroll_to(ListOffset {
                item_ix: (-offset.y / ROW) as usize,
                offset_in_item: px(0.),
            }),
        }
    }
}

#[derive(IntoElement)]
pub struct Scrollbar {
    id: SharedString,
    handle: Handle,
    across: bool,
}

impl Scrollbar {
    pub fn new(id: impl Into<SharedString>, handle: impl Into<Handle>) -> Self {
        Self {
            id: id.into(),
            handle: handle.into(),
            across: false,
        }
    }
}

pub trait WithBar {
    fn with_scroll(self, id: &'static str, handle: ScrollHandle) -> Div;
    fn with_bar(self, id: &'static str, handle: &UniformListScrollHandle) -> Div;
}

impl WithBar for AnyElement {
    fn with_scroll(self, id: &'static str, handle: ScrollHandle) -> Div {
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .h_full()
            .child(self)
            .child(Scrollbar::new(id, handle))
    }

    fn with_bar(self, id: &'static str, handle: &UniformListScrollHandle) -> Div {
        let handle = handle.0.borrow().base_handle.clone();
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(self)
            .child(Scrollbar::new(id, handle))
    }
}

fn along(at: gpui::Point<Pixels>, across: bool) -> Pixels {
    if across { at.x } else { at.y }
}

fn move_to(handle: &Handle, wanted: Pixels, across: bool) {
    let (now, most) = (handle.offset(), handle.max_offset());
    handle.set_offset(if across {
        point(wanted.clamp(-most.width, px(0.)), now.y)
    } else {
        point(now.x, wanted.clamp(-most.height, px(0.)))
    });
}

fn thumb(track: Bounds<Pixels>, handle: &Handle, across: bool) -> Option<(Bounds<Pixels>, f32)> {
    let long = |size: gpui::Size<Pixels>| if across { size.width } else { size.height };
    let (most, view) = (long(handle.max_offset()), long(track.size));
    if most <= px(1.) || view <= px(40.) {
        return None;
    }
    let length = (view * (view / (view + most))).max(px(28.));
    let ratio = (view - length) / most;
    let start = (-along(handle.offset(), across)).clamp(px(0.), most) * ratio;
    let area = if across {
        Bounds::new(
            point(track.left() + start, track.bottom() - WIDTH),
            size(length, WIDTH),
        )
    } else {
        Bounds::new(
            point(track.right() - WIDTH, track.top() + start),
            size(WIDTH, length),
        )
    };
    Some((area, ratio))
}

#[derive(IntoElement)]
pub struct Sideways {
    id: SharedString,
    body: AnyElement,
}

impl Sideways {
    pub fn new(id: impl Into<SharedString>, body: impl IntoElement) -> Self {
        Self {
            id: id.into(),
            body: body.into_any_element(),
        }
    }
}

impl RenderOnce for Sideways {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let handle = window
            .use_keyed_state(self.id.clone(), cx, |_, _| ScrollHandle::new())
            .read(cx)
            .clone();
        let mut area = div()
            .id(self.id.clone())
            .w_full()
            .flex()
            .overflow_x_scroll()
            .track_scroll(&handle)
            .child(div().flex_none().min_w_full().child(self.body));
        area.style().restrict_scroll_to_axis = Some(true);
        let wide = handle.max_offset().width > px(1.);
        let seen = handle.clone();
        let check = canvas(
            move |_, window, _| {
                if (seen.max_offset().width > px(1.)) != wide {
                    window.request_animation_frame();
                }
            },
            |_, _, _, _| {},
        );
        div()
            .relative()
            .w_full()
            .when(wide, |this| this.pb(WIDTH))
            .child(area)
            .child(check.absolute().size_0())
            .child(Scrollbar {
                id: format!("{}-bar", self.id).into(),
                handle: handle.into(),
                across: true,
            })
    }
}

impl RenderOnce for Scrollbar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let drag = window.use_keyed_state(self.id, cx, |_, _| None::<(Pixels, Pixels)>);
        let (handle, across) = (self.handle, self.across);
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |track, hitbox, window, cx| {
                let Some((area, ratio)) = thumb(track, &handle, across) else {
                    return;
                };
                let colors = cx.theme().colors;
                let held = drag.read(cx).is_some();
                let strength = if held {
                    0.5
                } else if hitbox.is_hovered(window) {
                    0.42
                } else {
                    0.28
                };
                let shown = if across {
                    area.inset(px(1.)).intersect(&Bounds::new(
                        area.origin + point(px(0.), px(2.)),
                        size(area.size.width, WIDTH - px(4.)),
                    ))
                } else {
                    Bounds::new(
                        area.origin + point(px(2.), px(1.)),
                        size(WIDTH - px(4.), area.size.height - px(2.)),
                    )
                };
                window.paint_quad(fill(shown, colors.text.opacity(strength)).corner_radii(px(3.)));
                let view = window.current_view();
                let (state, scroll) = (drag.clone(), handle.clone());
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture
                        || event.button != MouseButton::Left
                        || !hitbox.is_hovered(window)
                    {
                        return;
                    }
                    cx.stop_propagation();
                    if !area.contains(&event.position) {
                        let half = if across {
                            area.size.width
                        } else {
                            area.size.height
                        } / 2.;
                        move_to(
                            &scroll,
                            -(along(event.position - track.origin, across) - half) / ratio,
                            across,
                        );
                    }
                    state.update(cx, |state, _| {
                        *state = Some((
                            along(event.position, across),
                            along(scroll.offset(), across),
                        ))
                    });
                    cx.notify(view);
                });
                if !held {
                    return;
                }
                let state = drag.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    if let Some((from, offset)) = *state.read(cx) {
                        move_to(
                            &handle,
                            offset - (along(event.position, across) - from) / ratio,
                            across,
                        );
                        cx.stop_propagation();
                        cx.notify(view);
                    }
                });
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        drag.update(cx, |drag, _| *drag = None);
                        cx.notify(view);
                    }
                });
            },
        )
        .absolute()
        .bottom_0()
        .right_0()
        .map(|this| {
            if across {
                this.left_0().h(WIDTH)
            } else {
                this.top_0().w(WIDTH)
            }
        })
    }
}
