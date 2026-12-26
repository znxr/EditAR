use std::{cell::Cell, rc::Rc};

use gpui::{
    App, Bounds, ClickEvent, Div, ElementId, FocusHandle, Global, InteractiveElement, IntoElement,
    KeyboardButton, KeyboardClickEvent, ParentElement, Pixels, Point, Styled, WeakFocusHandle,
    Window, canvas, div, px,
};
use theme::ActiveTheme;

use crate::{ContextMenuBuilder, deploy_context_menu};

gpui::actions!(focus, [FocusNext, FocusPrevious, Press]);

#[derive(Default)]
struct MenuSpots(Vec<(WeakFocusHandle, Point<Pixels>, ContextMenuBuilder)>);

impl Global for MenuSpots {}

pub fn menu_spot(handle: &FocusHandle, menu: ContextMenuBuilder) -> impl IntoElement + use<> {
    let handle = handle.downgrade();
    canvas(
        move |bounds, _, cx| {
            let spots = &mut cx.default_global::<MenuSpots>().0;
            spots.retain(|(one, ..)| *one != handle && one.upgrade().is_some());
            spots.push((handle, bounds.origin, menu));
        },
        |_, _, _, _| {},
    )
    .absolute()
    .left_0()
    .bottom_0()
    .size_0()
}

pub fn open_focused_menu(window: &mut Window, cx: &mut App) -> bool {
    let spot = window.focused(cx).and_then(|focused| {
        let spots = &cx.try_global::<MenuSpots>()?.0;
        let spot = spots.iter().find(|(one, ..)| *one == focused)?;
        Some((spot.1, spot.2.clone()))
    });
    let Some((at, menu)) = spot else {
        return false;
    };
    let at = at + gpui::point(px(12.), px(0.));
    deploy_context_menu(at, window, cx, |list, window, cx| menu(list, window, cx));
    true
}

pub struct FocusStop {
    pub focused: bool,
    element: Div,
}

impl FocusStop {
    pub fn new(
        id: &ElementId,
        press: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let state = window.use_keyed_state((id.clone(), "focus"), cx, |_, cx| {
            (
                cx.focus_handle().tab_stop(true),
                Rc::new(Cell::new(Bounds::<Pixels>::default())),
            )
        });
        let (handle, bounds) = state.read(cx).clone();
        let probe = bounds.clone();
        let element = div()
            .absolute()
            .left_0()
            .bottom_0()
            .size_0()
            .key_context("Button")
            .track_focus(&handle)
            .on_action(move |_: &Press, window, cx| {
                let event = KeyboardClickEvent {
                    button: KeyboardButton::Enter,
                    bounds: bounds.get(),
                };
                press(&ClickEvent::Keyboard(event), window, cx)
            })
            .child(canvas(move |bounds, _, _| probe.set(bounds), |_, _, _, _| {}).size_0());
        Self {
            focused: handle.is_focused(window),
            element,
        }
    }

    pub fn on_key(mut self, handler: impl Fn(&str, &mut Window, &mut App) + 'static) -> Self {
        self.element = self
            .element
            .on_key_down(move |event, window, cx| handler(&event.keystroke.key, window, cx));
        self
    }

    pub fn attach<E: Styled + ParentElement>(self, element: E, cx: &App) -> E {
        self.ring(element, px(-3.), cx)
    }

    pub fn ring<E: Styled + ParentElement>(self, element: E, gap: Pixels, cx: &App) -> E {
        let element = element.child(self.element);
        if !self.focused {
            return element;
        }
        element.child(
            div()
                .absolute()
                .top(gap)
                .bottom(gap)
                .left(gap)
                .right(gap)
                .rounded_lg()
                .border_2()
                .border_color(cx.theme().colors.accent),
        )
    }
}

pub fn move_focus(forward: bool, within: &FocusHandle, window: &mut Window, cx: &App) {
    let start = window.focused(cx);
    for _ in 0..1_000 {
        if forward {
            window.focus_next();
        } else {
            window.focus_prev();
        }
        let now = window.focused(cx);
        if now == start || now.is_some_and(|now| now != *within && within.contains(&now, window)) {
            return;
        }
    }
    if let Some(start) = start {
        window.focus(&start);
    }
}

pub fn focus_scope<E: InteractiveElement>(element: E, within: &FocusHandle) -> E {
    let (next, previous) = (within.clone(), within.clone());
    element
        .on_action(move |_: &FocusNext, window, cx| move_focus(true, &next, window, cx))
        .on_action(move |_: &FocusPrevious, window, cx| move_focus(false, &previous, window, cx))
}
