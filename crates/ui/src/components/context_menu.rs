use std::cell::Cell;
use std::rc::Rc;

use crate::menu::{Cancel, Confirm, SelectFirst, SelectLast, SelectNext, SelectPrevious};
use gpui::{
    Action, AnyElement, App, AppContext, Bounds, Context, Corner, DismissEvent, Entity,
    EventEmitter, FocusHandle, Focusable, FontWeight, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, ParentElement, Pixels, Point, Rems, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, WeakEntity, Window, canvas, div, prelude::FluentBuilder,
    px,
};
use theme::ActiveTheme;

use super::{DISABLED_OPACITY, key_binding_text::platform_keys};
use crate::overlay::{dismiss_overlay_view, show_overlay};
use crate::{
    Color, EdgeFade, Icon, IconName, IconSize, StyledExt, h_flex, key_binding_text,
    menu_row_height, rems_from_px, styles::menu_row_px, v_flex,
};

gpui::actions!(context_menu, [OpenSubmenu, CloseSubmenu]);

const MENU_MIN_WIDTH: Pixels = px(220.);
const MENU_MAX_WIDTH: Rems = rems_from_px(480.);
const MENU_MAX_HEIGHT: Rems = rems_from_px(560.);
const HEADER_HEIGHT: f32 = 28.;
const SEPARATOR_HEIGHT: f32 = 9.;
const MENU_CHROME: f32 = 10.;
const SUBMENU_GAP: Pixels = px(2.);
const SUBMENU_INSET: Pixels = px(5.);
const WINDOW_MARGIN: Pixels = px(8.);

pub type ContextMenuBuilder =
    Rc<dyn Fn(ContextMenu, &mut Window, &mut Context<ContextMenu>) -> ContextMenu>;

type MenuHandler = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct ContextMenuItem {
    label: SharedString,
    icon: Option<IconName>,
    key: Option<SharedString>,
    detail: Option<SharedString>,
    danger: bool,
    disabled: bool,
    checked: bool,
    handler: Option<MenuHandler>,
    action: Option<Box<dyn Action>>,
    submenu: Option<ContextMenuBuilder>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
}

impl ContextMenuItem {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            key: None,
            detail: None,
            danger: false,
            disabled: false,
            checked: false,
            handler: None,
            action: None,
            submenu: None,
            bounds: Rc::default(),
        }
    }

    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn key(mut self, key: impl Into<SharedString>) -> Self {
        self.key = Some(platform_keys(key.into())).filter(|key| !key.is_empty());
        self
    }

    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.handler = Some(Rc::new(handler));
        self
    }

    pub fn action(mut self, action: Box<dyn Action>) -> Self {
        self.action = Some(action);
        self
    }

    pub fn submenu(
        mut self,
        builder: impl Fn(ContextMenu, &mut Window, &mut Context<ContextMenu>) -> ContextMenu + 'static,
    ) -> Self {
        self.submenu = Some(Rc::new(builder));
        self
    }

    fn selectable(&self) -> bool {
        !self.disabled
    }
}

enum ContextMenuEntry {
    Header(SharedString),
    Separator,
    Item(ContextMenuItem),
}

impl ContextMenuEntry {
    fn selectable(&self) -> bool {
        matches!(self, Self::Item(item) if item.selectable())
    }

    fn design_height(&self, row_height: f32) -> f32 {
        match self {
            Self::Header(_) => HEADER_HEIGHT,
            Self::Separator => SEPARATOR_HEIGHT,
            Self::Item(_) => row_height,
        }
    }
}

struct ActiveSubmenu {
    ix: usize,
    menu: Entity<ContextMenu>,
}

pub struct ContextMenu {
    entries: Vec<ContextMenuEntry>,
    selected: Option<usize>,
    focus_handle: FocusHandle,
    min_width: Pixels,
    previous_focus: Option<FocusHandle>,
    parent: Option<WeakEntity<ContextMenu>>,
    submenu: Option<ActiveSubmenu>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    scroll: ScrollHandle,
}

impl ContextMenu {
    pub fn build(
        window: &mut Window,
        cx: &mut App,
        f: impl FnOnce(ContextMenu, &mut Window, &mut Context<ContextMenu>) -> ContextMenu,
    ) -> Entity<ContextMenu> {
        let previous_focus = window.focused(cx);
        Self::build_nested(previous_focus, None, window, cx, f)
    }

    fn build_nested(
        previous_focus: Option<FocusHandle>,
        parent: Option<WeakEntity<ContextMenu>>,
        window: &mut Window,
        cx: &mut App,
        f: impl FnOnce(ContextMenu, &mut Window, &mut Context<ContextMenu>) -> ContextMenu,
    ) -> Entity<ContextMenu> {
        cx.new(|cx| {
            let menu = ContextMenu {
                entries: Vec::new(),
                selected: None,
                focus_handle: cx.focus_handle(),
                min_width: MENU_MIN_WIDTH,
                previous_focus,
                parent,
                submenu: None,
                bounds: Rc::default(),
                scroll: ScrollHandle::new(),
            };
            let mut menu = f(menu, window, cx);
            menu.resolve_key_hints(window);
            menu
        })
    }

    pub fn header(mut self, title: impl Into<SharedString>) -> Self {
        self.entries.push(ContextMenuEntry::Header(title.into()));
        self
    }

    pub fn separator(mut self) -> Self {
        self.entries.push(ContextMenuEntry::Separator);
        self
    }

    pub fn entry(
        self,
        label: impl Into<SharedString>,
        icon: Option<IconName>,
        handler: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        let item = ContextMenuItem::new(label).on_click(handler);
        self.item(with_icon(item, icon))
    }

    pub fn action(
        self,
        label: impl Into<SharedString>,
        icon: Option<IconName>,
        action: Box<dyn Action>,
    ) -> Self {
        let item = ContextMenuItem::new(label).action(action);
        self.item(with_icon(item, icon))
    }

    pub fn submenu(
        self,
        label: impl Into<SharedString>,
        icon: Option<IconName>,
        builder: impl Fn(ContextMenu, &mut Window, &mut Context<ContextMenu>) -> ContextMenu + 'static,
    ) -> Self {
        let item = ContextMenuItem::new(label).submenu(builder);
        self.item(with_icon(item, icon))
    }

    pub fn item(mut self, item: ContextMenuItem) -> Self {
        self.entries.push(ContextMenuEntry::Item(item));
        self
    }

    pub fn min_width(mut self, width: Pixels) -> Self {
        self.min_width = width;
        self
    }

    fn resolve_key_hints(&mut self, window: &Window) {
        let previous_focus = self.previous_focus.as_ref();
        for entry in &mut self.entries {
            let ContextMenuEntry::Item(item) = entry else {
                continue;
            };
            if item.key.is_some() || item.submenu.is_some() {
                continue;
            }
            let Some(action) = item.action.as_deref() else {
                continue;
            };
            let binding = previous_focus
                .and_then(|focus| window.highest_precedence_binding_for_action_in(action, focus))
                .or_else(|| window.highest_precedence_binding_for_action(action));
            item.key = binding.as_ref().map(key_binding_text);
        }
    }

    fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        let start = self.selected.map_or(0, |ix| ix + 1);
        let next = (start..self.entries.len())
            .chain(0..start)
            .find(|&ix| self.entries[ix].selectable());
        self.set_selected(next, cx);
        self.reveal();
    }

    fn select_previous(&mut self, _: &SelectPrevious, _: &mut Window, cx: &mut Context<Self>) {
        let len = self.entries.len();
        let start = self.selected.unwrap_or(len);
        let previous = (0..start)
            .rev()
            .chain((start..len).rev())
            .find(|&ix| self.entries[ix].selectable());
        self.set_selected(previous, cx);
        self.reveal();
    }

    fn select_first(&mut self, _: &SelectFirst, _: &mut Window, cx: &mut Context<Self>) {
        let first = self.entries.iter().position(ContextMenuEntry::selectable);
        self.set_selected(first, cx);
        self.reveal();
    }

    fn select_last(&mut self, _: &SelectLast, _: &mut Window, cx: &mut Context<Self>) {
        let last = self.entries.iter().rposition(ContextMenuEntry::selectable);
        self.set_selected(last, cx);
        self.reveal();
    }

    fn confirm(&mut self, _: &Confirm, window: &mut Window, cx: &mut Context<Self>) {
        match self.selected {
            Some(ix) => self.confirm_entry(ix, window, cx),
            None => self.dismiss(window, cx),
        }
    }

    fn cancel(&mut self, _: &Cancel, window: &mut Window, cx: &mut Context<Self>) {
        if self.parent.is_some() {
            self.close_from_parent(window, cx);
        } else {
            self.dismiss(window, cx);
        }
    }

    fn open_selected_submenu(
        &mut self,
        _: &OpenSubmenu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ix) = self.selected.filter(|&ix| self.has_submenu(ix)) {
            self.open_submenu(ix, true, window, cx);
        }
    }

    fn close_submenu_action(
        &mut self,
        _: &CloseSubmenu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.parent.is_some() {
            self.close_from_parent(window, cx);
        } else {
            self.close_submenu(cx);
        }
    }

    fn close_from_parent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(parent) = self.parent.as_ref().and_then(WeakEntity::upgrade) else {
            return;
        };
        parent.update(cx, |parent, cx| {
            parent.close_submenu(cx);
            window.focus(&parent.focus_handle);
        });
    }

    fn reveal(&self) {
        if let Some(ix) = self.selected {
            self.scroll.scroll_to_item(ix);
        }
    }

    fn set_selected(&mut self, selected: Option<usize>, cx: &mut Context<Self>) {
        if self.selected != selected {
            self.selected = selected;
            if self.submenu.as_ref().map(|submenu| submenu.ix) != selected {
                self.close_submenu(cx);
            }
            cx.notify();
        }
    }

    fn has_submenu(&self, ix: usize) -> bool {
        matches!(self.entries.get(ix), Some(ContextMenuEntry::Item(item)) if item.submenu.is_some() && !item.disabled)
    }

    fn open_submenu(
        &mut self,
        ix: usize,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open = self.submenu.as_ref().filter(|submenu| submenu.ix == ix);
        let menu = match open {
            Some(submenu) => submenu.menu.clone(),
            None => {
                let Some(ContextMenuEntry::Item(item)) = self.entries.get(ix) else {
                    return;
                };
                let Some(builder) = item.submenu.clone() else {
                    return;
                };
                let parent = Some(cx.entity().downgrade());
                let menu = Self::build_nested(
                    self.previous_focus.clone(),
                    parent,
                    window,
                    cx,
                    move |menu, window, cx| builder(menu, window, cx),
                );
                self.submenu = Some(ActiveSubmenu {
                    ix,
                    menu: menu.clone(),
                });
                cx.notify();
                menu
            }
        };
        if focus {
            menu.update(cx, |menu, cx| menu.focus_first(window, cx));
        }
    }

    fn focus_first(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle);
        if self.selected.is_none() {
            let first = self.entries.iter().position(ContextMenuEntry::selectable);
            self.set_selected(first, cx);
            self.reveal();
        }
    }

    fn close_submenu(&mut self, cx: &mut Context<Self>) {
        if self.submenu.take().is_some() {
            cx.notify();
        }
    }

    fn submenu_contains(&self, position: Point<Pixels>, cx: &App) -> bool {
        self.submenu.as_ref().is_some_and(|submenu| {
            let menu = submenu.menu.read(cx);
            menu.bounds.get().contains(&position) || menu.submenu_contains(position, cx)
        })
    }

    fn hover_entry(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.set_selected(Some(ix), cx);
        if !self.focus_handle.is_focused(window) && self.submenu.is_none() {
            window.focus(&self.focus_handle);
        }
        if self.has_submenu(ix) {
            self.open_submenu(ix, false, window, cx);
        }
    }

    fn confirm_entry(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ContextMenuEntry::Item(item)) = self.entries.get(ix) else {
            return;
        };
        if item.disabled {
            return;
        }
        if item.submenu.is_some() {
            self.open_submenu(ix, true, window, cx);
            return;
        }
        let handler = item.handler.clone();
        let action = item.action.as_ref().map(|action| action.boxed_clone());
        self.dismiss(window, cx);
        if let Some(handler) = handler {
            handler(window, cx);
        }
        if let Some(action) = action {
            window.dispatch_action(action, cx);
        }
    }

    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.submenu = None;
        if let Some(parent) = self.parent.as_ref().and_then(WeakEntity::upgrade) {
            parent.update(cx, |parent, cx| parent.dismiss(window, cx));
            return;
        }
        dismiss_overlay_view(cx.entity_id(), window, cx);
        cx.emit(DismissEvent);
    }

    fn render_submenu(&self, window: &Window, cx: &App) -> Option<AnyElement> {
        let submenu = self.submenu.as_ref()?;
        let Some(ContextMenuEntry::Item(item)) = self.entries.get(submenu.ix) else {
            return None;
        };
        let row = item.bounds.get();
        let own = self.bounds.get();
        let child = submenu.menu.read(cx);
        let measured = child.bounds.get().size;
        let rem_size = window.rem_size();
        let width = if measured.width > px(0.) {
            measured.width
        } else {
            rems_from_px(f32::from(child.min_width)).to_pixels(rem_size)
        };
        let height = child.estimated_height(window, cx);
        let viewport = window.viewport_size();
        let max_top = (viewport.height - WINDOW_MARGIN - height).max(WINDOW_MARGIN);
        let top = (row.top() - SUBMENU_INSET).min(max_top).max(WINDOW_MARGIN) - own.top();
        let fits_right = own.right() + SUBMENU_GAP + width + WINDOW_MARGIN <= viewport.width;
        let fits_left = own.left() - SUBMENU_GAP - width >= WINDOW_MARGIN;
        let offset = own.size.width + SUBMENU_GAP;

        Some(
            div()
                .absolute()
                .top(top)
                .map(|this| {
                    if fits_right || !fits_left {
                        this.left(offset)
                    } else {
                        this.right(offset)
                    }
                })
                .child(submenu.menu.clone())
                .into_any_element(),
        )
    }

    fn most(&self, window: &Window) -> Pixels {
        MENU_MAX_HEIGHT
            .to_pixels(window.rem_size())
            .min(window.viewport_size().height - WINDOW_MARGIN * 2.)
    }

    fn estimated_height(&self, window: &Window, cx: &App) -> Pixels {
        let rem_size = window.rem_size();
        let row_height = menu_row_px(cx);
        let content: f32 = self
            .entries
            .iter()
            .map(|entry| entry.design_height(row_height))
            .sum();
        rems_from_px(content + MENU_CHROME)
            .to_pixels(rem_size)
            .min(self.most(window))
    }

    fn render_entry(&self, ix: usize, entry: &ContextMenuEntry, cx: &Context<Self>) -> AnyElement {
        let colors = &cx.theme().colors;
        match entry {
            ContextMenuEntry::Header(title) => div()
                .px_2()
                .pt_1p5()
                .pb_1()
                .text_size(rems_from_px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(colors.text_muted)
                .child(title.clone())
                .into_any_element(),
            ContextMenuEntry::Separator => div()
                .my_1()
                .mx_neg_1()
                .h(px(1.))
                .bg(colors.border_variant)
                .into_any_element(),
            ContextMenuEntry::Item(item) => self.render_item(ix, item, cx),
        }
    }

    fn render_item(&self, ix: usize, item: &ContextMenuItem, cx: &Context<Self>) -> AnyElement {
        let colors = &cx.theme().colors;
        let submenu_open = self
            .submenu
            .as_ref()
            .is_some_and(|submenu| submenu.ix == ix);
        let selected = (self.selected == Some(ix) || submenu_open) && !item.disabled;
        let bounds = item.submenu.is_some().then(|| item.bounds.clone());
        let (label_color, icon_color) = if item.danger {
            (Color::Danger, Color::Danger)
        } else {
            (Color::Default, Color::IconMuted)
        };

        h_flex()
            .id(("context-menu-item", ix))
            .h(menu_row_height(cx))
            .flex_none()
            .px_2()
            .gap_2()
            .rounded_md()
            .text_size(rems_from_px(13.))
            .text_color(label_color.hsla(cx))
            .when(selected, |this| this.bg(colors.element_hover))
            .when(item.disabled, |this| this.opacity(DISABLED_OPACITY))
            .when_some(bounds, |this, bounds| {
                this.relative().child(
                    canvas(move |row, _, _| bounds.set(row), |_, _, _, _| {})
                        .absolute()
                        .size_full(),
                )
            })
            .when(!item.disabled, |this| {
                this.cursor_pointer()
                    .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                        if *hovered {
                            this.hover_entry(ix, window, cx);
                        }
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.confirm_entry(ix, window, cx);
                    }))
            })
            .child(match item.icon {
                Some(icon) => Icon::new(icon)
                    .size(IconSize::Small)
                    .color(icon_color)
                    .into_any_element(),
                None => div().w(IconSize::Small.px()).flex_none().into_any_element(),
            })
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .child(
                        div()
                            .when(item.detail.is_some(), |this| this.flex_none())
                            .min_w_0()
                            .ellipsis()
                            .child(item.label.clone()),
                    )
                    .when_some(item.detail.clone(), |this, detail| {
                        this.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .ellipsis()
                                .text_size(rems_from_px(12.))
                                .text_color(colors.text_placeholder)
                                .child(detail),
                        )
                    }),
            )
            .when(item.checked, |this| {
                this.child(
                    Icon::new(IconName::Check)
                        .size(IconSize::Small)
                        .color(Color::Accent),
                )
            })
            .when_some(item.key.clone(), |this, key| {
                this.child(
                    div()
                        .flex_none()
                        .pl_2()
                        .font_mono(cx)
                        .text_size(rems_from_px(11.))
                        .text_color(colors.text_placeholder)
                        .whitespace_nowrap()
                        .child(key),
                )
            })
            .when(item.submenu.is_some(), |this| {
                this.child(
                    Icon::new(IconName::ChevronRight)
                        .size(IconSize::XSmall)
                        .color(icon_color),
                )
            })
            .into_any_element()
    }
}

impl EventEmitter<DismissEvent> for ContextMenu {}

impl Focusable for ContextMenu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ContextMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entries: Vec<AnyElement> = self
            .entries
            .iter()
            .enumerate()
            .map(|(ix, entry)| self.render_entry(ix, entry, cx))
            .collect();
        let submenu = self.render_submenu(window, cx);
        let bounds = self.bounds.clone();
        let root = self.parent.is_none();

        div()
            .id("context-menu")
            .key_context("ContextMenu")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::select_previous))
            .on_action(cx.listener(Self::select_first))
            .on_action(cx.listener(Self::select_last))
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(Self::open_selected_submenu))
            .on_action(cx.listener(Self::close_submenu_action))
            .when(root, |this| {
                this.on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    if !this.submenu_contains(event.position, cx) {
                        this.dismiss(window, cx);
                    }
                }))
            })
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .relative()
            .font_ui(cx)
            .child(
                canvas(move |own, _, _| bounds.set(own), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(
                div()
                    .relative()
                    .occlude()
                    .elevation_1(cx)
                    .child(
                        v_flex()
                            .id("context-menu-entries")
                            .min_w(rems_from_px(f32::from(self.min_width)))
                            .max_w(MENU_MAX_WIDTH)
                            .max_h(self.most(window))
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .py_1()
                            .px_1()
                            .children(entries),
                    )
                    .child(EdgeFade::new(&self.scroll)),
            )
            .children(submenu)
    }
}

pub fn deploy_context_menu(
    position: Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
    f: impl FnOnce(ContextMenu, &mut Window, &mut Context<ContextMenu>) -> ContextMenu,
) {
    let menu = ContextMenu::build(window, cx, f);
    show_overlay(menu, position, Corner::TopLeft, window, cx);
}

pub trait ContextMenuExt: InteractiveElement + Sized {
    fn context_menu(
        self,
        f: impl Fn(ContextMenu, &mut Window, &mut Context<ContextMenu>) -> ContextMenu + 'static,
    ) -> Self {
        self.on_mouse_down(MouseButton::Right, move |event, window, cx| {
            cx.stop_propagation();
            deploy_context_menu(event.position, window, cx, |menu, window, cx| {
                f(menu, window, cx)
            });
        })
    }
}

impl<E: InteractiveElement> ContextMenuExt for E {}

fn with_icon(item: ContextMenuItem, icon: Option<IconName>) -> ContextMenuItem {
    match icon {
        Some(icon) => item.icon(icon),
        None => item,
    }
}
