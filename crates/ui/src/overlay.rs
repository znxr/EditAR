use gpui::{
    AnyElement, AnyView, App, Corner, DismissEvent, Entity, EntityId, FocusHandle, Global,
    IntoElement, ParentElement, Pixels, Point, Subscription, Window, WindowId, anchored, deferred,
    px,
};

pub use gpui::ManagedView;

const OVERLAY_PRIORITY: usize = 1;
const WINDOW_MARGIN: Pixels = px(8.);

struct ActiveOverlay {
    view: AnyView,
    view_id: EntityId,
    window_id: WindowId,
    position: Point<Pixels>,
    anchor: Corner,
    focus_handle: FocusHandle,
    previous_focus: Option<FocusHandle>,
    _dismiss_subscription: Subscription,
}

#[derive(Default)]
struct OverlayState {
    active: Option<ActiveOverlay>,
}

impl Global for OverlayState {}

pub fn show_overlay<V: ManagedView>(
    view: Entity<V>,
    position: Point<Pixels>,
    anchor: Corner,
    window: &mut Window,
    cx: &mut App,
) {
    let inherited_focus = take_active(cx).and_then(|overlay| overlay.previous_focus);
    let previous_focus = inherited_focus.or_else(|| window.focused(cx));
    let view_id = view.entity_id();
    let dismiss_subscription =
        window.subscribe(&view, cx, move |_, _: &DismissEvent, window, cx| {
            dismiss_overlay_view(view_id, window, cx);
        });
    let focus_handle = view.read(cx).focus_handle(cx);

    cx.default_global::<OverlayState>().active = Some(ActiveOverlay {
        view: view.into(),
        view_id,
        window_id: window.window_handle().window_id(),
        position,
        anchor,
        focus_handle: focus_handle.clone(),
        previous_focus,
        _dismiss_subscription: dismiss_subscription,
    });

    window.focus(&focus_handle);
    window.refresh();
}

pub fn dismiss_overlay(window: &mut Window, cx: &mut App) {
    if let Some(overlay) = take_active(cx) {
        restore_focus(overlay, window, cx);
    }
}

pub fn is_overlay_view_open(view_id: EntityId, cx: &App) -> bool {
    active_view_id(cx) == Some(view_id)
}

pub fn overlay_layer(window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let window_id = window.window_handle().window_id();
    let overlay = cx.try_global::<OverlayState>()?.active.as_ref()?;
    if overlay.window_id != window_id {
        return None;
    }

    Some(
        deferred(
            anchored()
                .position(overlay.position)
                .anchor(overlay.anchor)
                .snap_to_window_with_margin(WINDOW_MARGIN)
                .child(overlay.view.clone()),
        )
        .with_priority(OVERLAY_PRIORITY)
        .into_any_element(),
    )
}

pub(crate) fn dismiss_overlay_view(view_id: EntityId, window: &mut Window, cx: &mut App) {
    if active_view_id(cx) == Some(view_id) {
        dismiss_overlay(window, cx);
    }
}

fn active_view_id(cx: &App) -> Option<EntityId> {
    cx.try_global::<OverlayState>()?
        .active
        .as_ref()
        .map(|overlay| overlay.view_id)
}

fn take_active(cx: &mut App) -> Option<ActiveOverlay> {
    if !cx.has_global::<OverlayState>() {
        return None;
    }
    cx.global_mut::<OverlayState>().active.take()
}

fn restore_focus(overlay: ActiveOverlay, window: &mut Window, cx: &App) {
    let focus_inside_overlay =
        overlay.focus_handle.contains_focused(window, cx) || window.focused(cx).is_none();
    if focus_inside_overlay && let Some(previous_focus) = overlay.previous_focus {
        window.focus(&previous_focus);
    }
    window.refresh();
}
