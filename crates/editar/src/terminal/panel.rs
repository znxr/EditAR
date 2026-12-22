use std::path::PathBuf;

use gpui::{
    DragMoveEvent, EventEmitter, FocusHandle, Focusable, MouseButton, Subscription, WeakEntity,
};
use ui::{Tab, prelude::*};

use crate::{
    docker,
    terminal::{Profile, TerminalEvent, TerminalView, shells},
    workspace::Workspace,
};

gpui::actions!(
    terminal,
    [
        NewTerminal,
        CloseTerminal,
        SplitRight,
        SplitDown,
        NextPane,
        NextTerminal,
        PreviousTerminal
    ]
);

enum Node {
    Pane(Entity<TerminalView>),
    Split {
        id: usize,
        down: bool,
        ratio: f32,
        parts: Box<[Node; 2]>,
    },
}

impl Node {
    fn panes(&self, out: &mut Vec<Entity<TerminalView>>) {
        match self {
            Self::Pane(view) => out.push(view.clone()),
            Self::Split { parts, .. } => parts.iter().for_each(|part| part.panes(out)),
        }
    }

    fn split(
        self,
        target: &Entity<TerminalView>,
        fresh: &Entity<TerminalView>,
        id: usize,
        down: bool,
    ) -> Self {
        match self {
            Self::Pane(view) if view == *target => Self::Split {
                id,
                down,
                ratio: 0.5,
                parts: Box::new([Self::Pane(view), Self::Pane(fresh.clone())]),
            },
            Self::Split {
                id: own,
                down: axis,
                ratio,
                parts,
            } => {
                let [a, b] = *parts;
                Self::Split {
                    id: own,
                    down: axis,
                    ratio,
                    parts: Box::new([
                        a.split(target, fresh, id, down),
                        b.split(target, fresh, id, down),
                    ]),
                }
            }
            pane => pane,
        }
    }

    fn without(self, target: &Entity<TerminalView>) -> Option<Self> {
        match self {
            Self::Pane(view) => (view != *target).then_some(Self::Pane(view)),
            Self::Split {
                id,
                down,
                ratio,
                parts,
            } => {
                let [a, b] = *parts;
                match (a.without(target), b.without(target)) {
                    (Some(a), Some(b)) => Some(Self::Split {
                        id,
                        down,
                        ratio,
                        parts: Box::new([a, b]),
                    }),
                    (a, b) => a.or(b),
                }
            }
        }
    }

    fn resize(&mut self, wanted: usize, to: f32) {
        if let Self::Split {
            id, ratio, parts, ..
        } = self
        {
            if *id == wanted {
                *ratio = to.clamp(0.1, 0.9);
            }
            parts.iter_mut().for_each(|part| part.resize(wanted, to));
        }
    }
}

struct TabState {
    name: Option<SharedString>,
    node: Option<Node>,
    active: Entity<TerminalView>,
}

pub struct TerminalPanel {
    workspace: WeakEntity<Workspace>,
    pub root: PathBuf,
    tabs: Vec<TabState>,
    active: usize,
    splits: usize,
    pub zoomed: bool,
    focus: FocusHandle,
    subscriptions: Vec<(Entity<TerminalView>, Subscription)>,
}

pub enum PanelEvent {
    Empty,
}

impl EventEmitter<PanelEvent> for TerminalPanel {}

impl Focusable for TerminalPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.tabs
            .get(self.active)
            .map_or(self.focus.clone(), |tab| tab.active.focus_handle(cx))
    }
}

impl TerminalPanel {
    pub fn new(workspace: WeakEntity<Workspace>, root: PathBuf, cx: &mut Context<Self>) -> Self {
        Self {
            workspace,
            root,
            tabs: Vec::new(),
            active: 0,
            splits: 0,
            zoomed: false,
            focus: cx.focus_handle(),
            subscriptions: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn output(&self, lines: usize, cx: &App) -> Option<String> {
        Some(
            self.tabs
                .get(self.active)?
                .active
                .read(cx)
                .last_lines(lines),
        )
    }

    pub fn focused(&self, window: &Window, cx: &App) -> Option<Entity<TerminalView>> {
        self.subscriptions
            .iter()
            .map(|(view, _)| view)
            .find(|view| view.focus_handle(cx).is_focused(window))
            .cloned()
    }

    pub fn busy(&self, cx: &App) -> usize {
        self.subscriptions
            .iter()
            .filter(|(view, _)| view.read(cx).is_busy())
            .count()
    }

    fn spawn(
        &mut self,
        profile: Profile,
        cwd: PathBuf,
        command: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<TerminalView>> {
        let mut issue = None;
        let shell = shells(cx).into_iter().next();
        let view =
            cx.new(
                |cx| match TerminalView::new(profile, cwd.clone(), command, window, cx) {
                    Ok(view) => view,
                    Err(error) => {
                        issue = Some(error);
                        let shell = shell.unwrap_or(Profile {
                            name: "shell".into(),
                            program: if cfg!(windows) { "cmd.exe" } else { "/bin/sh" }.into(),
                            args: Vec::new(),
                        });
                        TerminalView::new(shell, cwd, None, window, cx).expect("a shell can start")
                    }
                },
            );
        if let Some(issue) = issue {
            self.workspace
                .update(cx, |workspace, cx| workspace.toast(issue, true, cx))
                .ok();
        }
        let subscription =
            cx.subscribe_in(&view, window, |this, view, event, window, cx| match event {
                TerminalEvent::Title => cx.notify(),
                TerminalEvent::Closed => this.close_pane(&view.clone(), window, cx),
                TerminalEvent::Focused => {
                    for (ix, tab) in this.tabs.iter_mut().enumerate() {
                        let mut panes = Vec::new();
                        tab.node.iter().for_each(|node| node.panes(&mut panes));
                        if panes.contains(view) {
                            tab.active = view.clone();
                            this.active = ix;
                        }
                    }
                    cx.notify();
                }
            });
        self.subscriptions.push((view.clone(), subscription));
        Some(view)
    }

    pub fn open(
        &mut self,
        name: Option<String>,
        profile: Option<Profile>,
        cwd: Option<PathBuf>,
        command: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(profile) = profile.or_else(|| shells(cx).into_iter().next()) else {
            return;
        };
        let cwd = cwd.unwrap_or(self.root.clone());
        if let Some(view) = self.spawn(profile, cwd, command, window, cx) {
            self.tabs.push(TabState {
                name: name.map(Into::into),
                node: Some(Node::Pane(view.clone())),
                active: view,
            });
            self.show(self.tabs.len() - 1, window, cx);
        }
    }

    fn show(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.active = ix.min(self.tabs.len().saturating_sub(1));
        window.focus(&self.focus_handle(cx));
        cx.notify();
    }

    pub fn split(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.tabs.get(self.active).map(|tab| tab.active.clone()) else {
            return self.open(None, None, None, None, window, cx);
        };
        let (profile, cwd) = (target.read(cx).profile.clone(), target.read(cx).folder());
        let Some(fresh) = self.spawn(profile, cwd, None, window, cx) else {
            return;
        };
        self.splits += 1;
        let id = self.splits;
        let tab = &mut self.tabs[self.active];
        tab.node = tab
            .node
            .take()
            .map(|node| node.split(&target, &fresh, id, down));
        tab.active = fresh;
        self.show(self.active, window, cx);
    }

    fn close_pane(
        &mut self,
        view: &Entity<TerminalView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focused = self.focus_handle(cx).contains_focused(window, cx)
            || view.focus_handle(cx).is_focused(window);
        self.subscriptions.retain(|(other, _)| other != view);
        let mut gone = None;
        for (ix, tab) in self.tabs.iter_mut().enumerate() {
            tab.node = tab.node.take().and_then(|node| node.without(view));
            match &tab.node {
                None => gone = Some(ix),
                Some(node) if tab.active == *view => {
                    let mut panes = Vec::new();
                    node.panes(&mut panes);
                    tab.active = panes[0].clone();
                }
                _ => {}
            }
        }
        if let Some(ix) = gone {
            self.tabs.remove(ix);
            if self.active > ix || self.active >= self.tabs.len() {
                self.active = self.active.saturating_sub(1);
            }
        }
        if self.tabs.is_empty() {
            self.zoomed = false;
            cx.emit(PanelEvent::Empty);
        } else if focused {
            self.show(self.active, window, cx);
        }
        cx.notify();
    }

    fn close_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let mut panes = Vec::new();
        if let Some(node) = self.tabs.get(ix).and_then(|tab| tab.node.as_ref()) {
            node.panes(&mut panes);
        }
        for pane in panes {
            self.close_pane(&pane, window, cx);
        }
    }

    fn step_tab(&mut self, by: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tabs.is_empty() {
            self.show((self.active + by) % self.tabs.len(), window, cx);
        }
    }

    fn next_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        let mut panes = Vec::new();
        tab.node.iter().for_each(|node| node.panes(&mut panes));
        let at = panes
            .iter()
            .position(|pane| *pane == tab.active)
            .unwrap_or(0);
        tab.active = panes[(at + 1) % panes.len()].clone();
        self.show(self.active, window, cx);
    }

    fn profile_menu(
        &self,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let weak = cx.entity().downgrade();
        let own = shells(cx);
        let containers = docker::running_here(&self.root, cx);
        ui::deploy_context_menu(position, window, cx, move |menu, _, _| {
            let add = |menu: ContextMenu, profile: Profile, icon: IconName, default: bool| {
                let weak = weak.clone();
                let label = profile.name.clone();
                let item = ContextMenuItem::new(label).icon(icon);
                let item = if default {
                    item.detail("Default")
                } else {
                    item
                };
                menu.item(item.on_click(move |window, cx| {
                    let profile = profile.clone();
                    let name = (!profile.args.is_empty()).then(|| profile.name.clone());
                    weak.update(cx, |this, cx| {
                        this.open(name, Some(profile), None, None, window, cx)
                    })
                    .ok();
                }))
            };
            let mut menu = menu.header("New terminal");
            for (ix, profile) in own.into_iter().enumerate() {
                menu = add(menu, profile, IconName::Terminal, ix == 0);
            }
            if !containers.is_empty() {
                menu = menu.separator().header("Inside a container");
                for name in containers {
                    menu = add(menu, docker::shell_profile(&name), IconName::Layers, false);
                }
            }
            menu
        });
    }

    fn render_node(
        &self,
        node: &Node,
        many: bool,
        current: &Entity<TerminalView>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match node {
            Node::Pane(view) => div()
                .size_full()
                .when(many && view != current, |this| this.opacity(0.72))
                .child(
                    gpui::AnyView::from(view.clone())
                        .cached(gpui::StyleRefinement::default().size_full()),
                )
                .into_any_element(),
            Node::Split {
                id,
                down,
                ratio,
                parts,
            } => {
                let (wanted, down) = (*id, *down);
                let key = format!("term-split-{wanted}");
                let handle = if down {
                    ResizeHandle::horizontal(key.clone())
                } else {
                    ResizeHandle::vertical(key.clone())
                };
                let first = div()
                    .flex_none()
                    .overflow_hidden()
                    .child(self.render_node(&parts[0], many, current, cx));
                div()
                    .flex()
                    .size_full()
                    .when(down, |this| this.flex_col())
                    .on_drag_move(cx.listener(
                        move |this, event: &DragMoveEvent<DraggedResize>, _, cx| {
                            if event.drag(cx).id.as_ref() == key {
                                let (position, bounds) = (event.event.position, event.bounds);
                                let to = if down {
                                    (position.y - bounds.top()) / bounds.size.height
                                } else {
                                    (position.x - bounds.left()) / bounds.size.width
                                };
                                for tab in &mut this.tabs {
                                    tab.node.iter_mut().for_each(|node| node.resize(wanted, to));
                                }
                                cx.notify();
                            }
                        },
                    ))
                    .child(if down {
                        first.w_full().h(relative(*ratio))
                    } else {
                        first.h_full().w(relative(*ratio))
                    })
                    .child(handle)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .overflow_hidden()
                            .child(self.render_node(&parts[1], many, current, cx)),
                    )
                    .into_any_element()
            }
        }
    }
}

impl Render for TerminalPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let tabs = self.tabs.iter().enumerate().map(|(ix, tab)| {
            let view = tab.active.read(cx);
            let title = tab.name.clone().unwrap_or_else(|| view.title.clone());
            let title: SharedString = if title.chars().count() > 32 {
                format!(
                    "…{}",
                    title
                        .chars()
                        .skip(title.chars().count() - 31)
                        .collect::<String>()
                )
                .into()
            } else {
                title
            };
            div()
                .id(("terminal-slot", ix))
                .h_full()
                .flex_none()
                .on_mouse_up(
                    MouseButton::Middle,
                    cx.listener(move |this, _, window, cx| this.close_tab(ix, window, cx)),
                )
                .child(
                    Tab::new(("terminal-tab", ix), title)
                        .icon(
                            IconName::Terminal,
                            if ix == self.active {
                                Color::Accent
                            } else {
                                Color::Muted
                            },
                        )
                        .active(ix == self.active)
                        .on_click(cx.listener(move |this, _, window, cx| this.show(ix, window, cx)))
                        .on_close(
                            cx.listener(move |this, _, window, cx| this.close_tab(ix, window, cx)),
                        ),
                )
        });
        let tabs: Vec<_> = tabs.collect();
        let button =
            |id: &'static str, icon: IconName| IconButton::new(id, icon).size(ButtonSize::Compact);
        let current = self.tabs.get(self.active);
        let body = current.and_then(|tab| {
            let node = tab.node.as_ref()?;
            Some(self.render_node(node, matches!(node, Node::Split { .. }), &tab.active, cx))
        });
        v_flex()
            .size_full()
            .key_context("TerminalPanel")
            .track_focus(&self.focus)
            .bg(colors.editor)
            .on_action(cx.listener(|this, _: &CloseTerminal, window, cx| {
                if let Some(view) = this.tabs.get(this.active).map(|tab| tab.active.clone()) {
                    this.close_pane(&view, window, cx);
                }
            }))
            .on_action(
                cx.listener(|this, _: &SplitRight, window, cx| this.split(false, window, cx)),
            )
            .on_action(cx.listener(|this, _: &SplitDown, window, cx| this.split(true, window, cx)))
            .on_action(cx.listener(|this, _: &NextPane, window, cx| this.next_pane(window, cx)))
            .on_action(
                cx.listener(|this, _: &NextTerminal, window, cx| this.step_tab(1, window, cx)),
            )
            .on_action(cx.listener(|this, _: &PreviousTerminal, window, cx| {
                this.step_tab(this.tabs.len().max(1) - 1, window, cx)
            }))
            .child(
                h_flex()
                    .flex_none()
                    .w_full()
                    .h(ui::toolbar_height(cx))
                    .bg(colors.tab_bar)
                    .border_b_1()
                    .border_color(colors.border_variant)
                    .child(crate::language::problems::dock_tabs(
                        crate::language::problems::Dock::Terminal,
                        cx,
                    ))
                    .child(
                        h_flex()
                            .id("terminal-tabs")
                            .min_w_0()
                            .h_full()
                            .overflow_x_scroll()
                            .children(tabs),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .px_1()
                            .child(
                                button("terminal-new", IconName::Plus)
                                    .tooltip_with_action("New terminal", &NewTerminal, cx)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open(None, None, None, None, window, cx)
                                    })),
                            )
                            .child(
                                button("terminal-profiles", IconName::ChevronDown)
                                    .tooltip("Choose a shell or container")
                                    .on_click(cx.listener(
                                        |this, event: &ClickEvent, window, cx| {
                                            this.profile_menu(event.position(), window, cx)
                                        },
                                    )),
                            ),
                    )
                    .child(div().flex_1())
                    .child(
                        h_flex()
                            .flex_none()
                            .px_2()
                            .gap_0p5()
                            .child(
                                button("terminal-right", IconName::Columns2)
                                    .tooltip_with_action("Split right", &SplitRight, cx)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.split(false, window, cx)
                                    })),
                            )
                            .child(
                                button("terminal-down", IconName::PanelBottom)
                                    .tooltip_with_action("Split down", &SplitDown, cx)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.split(true, window, cx)
                                    })),
                            )
                            .child(
                                button(
                                    "terminal-zoom",
                                    if self.zoomed {
                                        IconName::Minimize2
                                    } else {
                                        IconName::Maximize2
                                    },
                                )
                                .tooltip(if self.zoomed {
                                    "Restore"
                                } else {
                                    "Fill the window"
                                })
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.zoomed = !this.zoomed;
                                        this.workspace.update(cx, |_, cx| cx.notify()).ok();
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                button("terminal-hide", IconName::Close)
                                    .tooltip_with_action(
                                        "Hide, terminals keep running",
                                        &crate::workspace::ToggleTerminal,
                                        cx,
                                    )
                                    .on_click(|_, window, cx| {
                                        crate::workspace::act(
                                            window,
                                            cx,
                                            |workspace, window, cx| {
                                                workspace.hide_terminal(window, cx)
                                            },
                                        )
                                    }),
                            ),
                    ),
            )
            .child(div().flex_1().min_h_0().w_full().children(body))
    }
}
