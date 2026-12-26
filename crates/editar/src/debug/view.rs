use std::ops::Range;

use gpui::{Focusable, ScrollStrategy, uniform_list};
use ui::{
    EmptyState, ListItem, WithBar,
    menu::{Cancel, Confirm, SelectNext, SelectPrevious},
    prelude::*,
};

use super::*;
use crate::{
    explorer::{Collapse, DeletePath, Expand},
    language::problems::{Dock, dock_tabs},
    workspace::{
        DebugProject, RestartDebugger, ShowDebugger, StepInto, StepOut, StepOver, StopDebugger,
        Target, act,
    },
};

gpui::actions!(debugger, [ToggleItem, AddWatch]);

#[derive(Clone, PartialEq)]
enum Row {
    Head(&'static str),
    Thread(usize),
    Frame(usize),
    Filter(usize),
    Break(PathBuf, usize),
}

pub fn controls(debugger: &Debugger, id: &'static str, cx: &App) -> Vec<AnyElement> {
    let Some(phase) = debugger.phase() else {
        return Vec::new();
    };
    let (stopped, running) = (debugger.is_stopped(), *phase == Phase::Running);
    let button = |ix: usize,
                  icon: IconName,
                  title: &'static str,
                  color: Color,
                  on: bool,
                  action: Box<dyn gpui::Action>| {
        IconButton::new((id, ix), icon)
            .icon_color(color)
            .disabled(!on)
            .tooltip_with_action(title, action.as_ref(), cx)
            .on_click(move |_, window, cx| window.dispatch_action(action.boxed_clone(), cx))
            .into_any_element()
    };
    let (icon, title) = if running {
        (IconName::Pause, "Pause")
    } else {
        (IconName::Play, "Continue")
    };
    vec![
        button(
            0,
            icon,
            title,
            Color::Success,
            stopped || running,
            Box::new(DebugProject),
        ),
        button(
            1,
            IconName::StepOver,
            "Step over",
            Color::Info,
            stopped,
            Box::new(StepOver),
        ),
        button(
            2,
            IconName::StepInto,
            "Step into",
            Color::Info,
            stopped,
            Box::new(StepInto),
        ),
        button(
            3,
            IconName::StepOut,
            "Step out",
            Color::Info,
            stopped,
            Box::new(StepOut),
        ),
        button(
            4,
            IconName::Refresh,
            "Restart",
            Color::Default,
            true,
            Box::new(RestartDebugger),
        ),
        button(
            5,
            IconName::Stop,
            "Stop",
            Color::Danger,
            true,
            Box::new(StopDebugger),
        ),
    ]
}

impl Focusable for Debugger {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus[1].clone()
    }
}

impl Debugger {
    fn rows(&self) -> Vec<Row> {
        let mut out = Vec::new();
        if let Some(session) = &self.session {
            if !session.frames.is_empty() {
                out.push(Row::Head("Call stack"));
            }
            for (ix, (id, _)) in session.threads.iter().enumerate() {
                if session.threads.len() > 1 {
                    out.push(Row::Thread(ix));
                }
                if *id == session.thread {
                    out.extend((0..session.frames.len()).map(Row::Frame));
                }
            }
        }
        out.push(Row::Head("Breakpoints"));
        if let Some(session) = &self.session {
            out.extend((0..session.filters.len()).map(Row::Filter));
        }
        for (path, list) in &self.breaks {
            out.extend((0..list.len()).map(|ix| Row::Break(path.clone(), ix)));
        }
        out
    }

    fn count(&self, list: usize) -> usize {
        if list == 0 {
            self.rows().len()
        } else {
            self.nodes.len()
        }
    }

    fn step(&mut self, list: usize, by: isize, cx: &mut Context<Self>) {
        let last = self.count(list).saturating_sub(1);
        self.selected[list] = self.selected[list].saturating_add_signed(by).min(last);
        self.scrolls[list].scroll_to_item(self.selected[list], ScrollStrategy::Center);
        cx.notify();
    }

    fn row(&self) -> Option<Row> {
        self.rows().get(self.selected[0]).cloned()
    }

    fn activate_row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.selected[0] = ix;
        match self.row() {
            Some(Row::Thread(ix)) => {
                if let Some((id, _)) = self.session.as_ref().and_then(|one| one.threads.get(ix)) {
                    self.select_thread(*id, cx)
                }
            }
            Some(Row::Frame(ix)) => self.select_frame(ix, cx),
            Some(Row::Filter(ix)) => self.flip_filter(ix, cx),
            Some(Row::Break(path, ix)) => {
                let line = self.breaks_in(&path)[ix].line + 1;
                act(window, cx, move |workspace, window, cx| {
                    workspace.open(path, Some(Target::Line(line, 1)), window, cx)
                });
            }
            _ => {}
        }
        cx.notify();
    }

    fn flip_row(&mut self, cx: &mut Context<Self>) {
        match self.row() {
            Some(Row::Break(path, ix)) => {
                let line = self.breaks_in(&path)[ix].line;
                self.change_break(&path, line, |one| one.off = !one.off, cx);
            }
            Some(Row::Filter(ix)) => self.flip_filter(ix, cx),
            _ => {}
        }
    }

    fn activate_node(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.selected[1] = ix;
        cx.notify();
        let Some(node) = self.nodes.get(ix) else {
            return;
        };
        if node.reference > 0 {
            return self.toggle(ix, cx);
        }
        if !self.can_set(ix) {
            return;
        }
        let (name, value) = (node.name.to_string(), node.value.to_string());
        let trail = node.trail.clone();
        let this = cx.entity();
        act(window, cx, move |workspace, window, cx| {
            workspace.ask(
                &format!("New value of {name}"),
                &value,
                window,
                cx,
                move |text, _, _, cx| {
                    this.update(cx, |this, cx| {
                        if let Some(ix) = this.nodes.iter().position(|node| node.trail == trail) {
                            this.set_value(ix, text, cx)
                        }
                    })
                },
            )
        });
    }

    fn ask_watch(window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity();
        act(window, cx, move |workspace, window, cx| {
            workspace.ask(
                "Expression to watch",
                "",
                window,
                cx,
                move |text, _, _, cx| this.update(cx, |this, cx| this.watch(text, cx)),
            )
        });
    }

    fn remove(&mut self, list: usize, cx: &mut Context<Self>) {
        if list == 0 {
            if let Some(Row::Break(path, ix)) = self.row() {
                let line = self.breaks_in(&path)[ix].line;
                self.toggle_break(&path, line, cx);
                self.step(0, 0, cx);
            }
        } else if let Some(What::Watch(ix)) = self.nodes.get(self.selected[1]).map(|node| node.what)
        {
            self.unwatch(ix, cx);
        }
    }

    fn render_row(&self, ix: usize, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let item = ListItem::new(("debug-row", ix))
            .skip_focus()
            .selected(ix == self.selected[0])
            .in_list(&self.focus[0]);
        let small = |text: SharedString| Label::new(text).size(LabelSize::Small).truncate();
        let place = |path: &Path, line: usize| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            Label::new(format!("{name}:{line}"))
                .size(LabelSize::XSmall)
                .color(Color::Placeholder)
                .mono()
        };
        let session = self.session.as_ref();
        let item = match (row, session) {
            (Row::Head(title), _) => return heading(title).into_any_element(),
            (Row::Thread(at), Some(session)) => {
                let (id, name) = &session.threads[*at];
                item.start_slot(Icon::new(IconName::Layers).size(IconSize::XSmall).color(
                    if *id == session.thread {
                        Color::Accent
                    } else {
                        Color::Muted
                    },
                ))
                .child(small(name.clone()))
            }
            (Row::Frame(at), Some(session)) => {
                let frame = &session.frames[*at];
                item.start_slot(
                    Icon::new(IconName::ArrowRight)
                        .size(IconSize::XSmall)
                        .color(if *at == session.frame {
                            Color::Warning
                        } else {
                            Color::Custom(gpui::transparent_black())
                        }),
                )
                .child(small(frame.name.clone()).color(if frame.faint {
                    Color::Placeholder
                } else {
                    Color::Default
                }))
                .end_slot(
                    div()
                        .flex_none()
                        .children(frame.path.as_ref().map(|path| place(path, frame.line))),
                )
            }
            (Row::Filter(at), Some(session)) => {
                let (_, label, on) = &session.filters[*at];
                item.start_slot(
                    Icon::new(IconName::AlertTriangle)
                        .size(IconSize::XSmall)
                        .color(if *on {
                            Color::Danger
                        } else {
                            Color::Placeholder
                        }),
                )
                .child(small(format!("Stop on: {label}").into()).color(if *on {
                    Color::Default
                } else {
                    Color::Placeholder
                }))
            }
            (Row::Break(path, at), _) => {
                let one = &self.breaks_in(path)[*at];
                let about = if !one.log.is_empty() {
                    format!("Writes “{}”", one.log)
                } else if !one.condition.is_empty() {
                    format!("When {}", one.condition)
                } else if one.off {
                    "Turned off".into()
                } else if one.refused && session.is_some() {
                    "The program has no code here yet".into()
                } else {
                    String::new()
                };
                let (path, line) = (path.clone(), one.line);
                let menu = cx.entity();
                item.start_slot(dot(one, session.is_some(), cx))
                    .child(place(&path, line + 1).color(if one.off {
                        Color::Placeholder
                    } else {
                        Color::Default
                    }))
                    .child(small(about.into()).color(Color::Muted))
                    .context_menu(move |list, _, cx| break_menu(list, &menu, &path, line, cx))
            }
            _ => item,
        };
        item.on_click(cx.listener(move |this, _, window, cx| {
            window.focus(&this.focus[0]);
            this.activate_row(ix, window, cx)
        }))
        .into_any_element()
    }

    fn render_node(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let node = &self.nodes[ix];
        let watch = match node.what {
            What::Watch(at) => Some(at),
            _ => None,
        };
        let (name, value) = (node.name.to_string(), node.value.to_string());
        let expression = node.expression.clone().unwrap_or(name.clone());
        let this = cx.entity();
        ListItem::new(("debug-node", ix))
            .skip_focus()
            .depth(node.depth)
            .selected(ix == self.selected[1])
            .in_list(&self.focus[1])
            .toggle((node.reference > 0).then_some(node.open))
            .when(watch.is_some(), |item| {
                item.start_slot(
                    Icon::new(IconName::Eye)
                        .size(IconSize::XSmall)
                        .color(Color::Accent),
                )
            })
            .child(
                h_flex()
                    .min_w_0()
                    .gap_2()
                    .child(
                        Label::new(node.name.clone())
                            .size(LabelSize::Small)
                            .color(if matches!(node.what, What::Scope(_)) {
                                Color::Default
                            } else {
                                Color::Info
                            })
                            .mono(),
                    )
                    .child(
                        Label::new(node.value.clone())
                            .size(LabelSize::Small)
                            .mono()
                            .truncate(),
                    ),
            )
            .end_slot(
                div().flex_none().max_w(rems_from_px(160.)).child(
                    Label::new(node.kind.clone())
                        .size(LabelSize::XSmall)
                        .color(Color::Placeholder)
                        .truncate(),
                ),
            )
            .context_menu(move |menu, _, _| {
                let (value, expression, this) = (value.clone(), expression.clone(), this.clone());
                let menu = menu.entry("Copy value", Some(IconName::Copy), move |_, cx| {
                    crate::actions::copy(value.clone(), cx)
                });
                match watch {
                    Some(at) => menu.entry("Stop watching", Some(IconName::Close), move |_, cx| {
                        this.update(cx, |this, cx| this.unwatch(at, cx))
                    }),
                    None => menu.entry("Watch", Some(IconName::Eye), move |_, cx| {
                        this.update(cx, |this, cx| this.watch(expression.clone(), cx))
                    }),
                }
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                window.focus(&this.focus[1]);
                this.activate_node(ix, window, cx)
            }))
            .into_any_element()
    }

    fn render_line(&self, ix: usize) -> AnyElement {
        let line = &self.lines[ix];
        div()
            .px_2()
            .child(
                Label::new(line.text.clone())
                    .size(LabelSize::Small)
                    .mono()
                    .truncate()
                    .color(match line.tone {
                        Tone::Plain => Color::Default,
                        Tone::Error => Color::Danger,
                        Tone::Note => Color::Muted,
                        Tone::Input => Color::Accent,
                    }),
            )
            .into_any_element()
    }

    fn keys(&self, list: usize, cx: &mut Context<Self>) -> Div {
        v_flex()
            .key_context("DebugPanel")
            .track_focus(&self.focus[list])
            .on_action(cx.listener(move |this, _: &SelectNext, _, cx| this.step(list, 1, cx)))
            .on_action(cx.listener(move |this, _: &SelectPrevious, _, cx| this.step(list, -1, cx)))
            .on_action(cx.listener(move |this, _: &Confirm, window, cx| {
                let ix = this.selected[list];
                if list == 0 {
                    this.activate_row(ix, window, cx)
                } else {
                    this.activate_node(ix, window, cx)
                }
            }))
            .on_action(cx.listener(move |this, _: &Expand, _, cx| {
                let ix = this.selected[1];
                match this.nodes.get(ix).filter(|_| list == 1) {
                    Some(node) if node.reference > 0 && !node.open => this.toggle(ix, cx),
                    _ => this.step(list, 1, cx),
                }
            }))
            .on_action(cx.listener(move |this, _: &Collapse, _, cx| {
                let ix = this.selected[1];
                match this.nodes.get(ix).filter(|_| list == 1) {
                    Some(node) if node.open => this.toggle(ix, cx),
                    Some(node) => {
                        let depth = node.depth;
                        let above = this.nodes[..ix].iter().rposition(|node| node.depth < depth);
                        this.selected[1] = above.unwrap_or(ix);
                        this.step(1, 0, cx)
                    }
                    None => this.step(list, -1, cx),
                }
            }))
            .on_action(cx.listener(move |this, _: &ToggleItem, _, cx| {
                if list == 0 {
                    this.flip_row(cx)
                } else {
                    this.toggle(this.selected[1], cx)
                }
            }))
            .on_action(cx.listener(move |this, _: &DeletePath, _, cx| this.remove(list, cx)))
            .on_action(cx.listener(|_, _: &AddWatch, window, cx| Self::ask_watch(window, cx)))
    }
}

fn heading(title: &str) -> Div {
    h_flex().h(rems_from_px(24.)).px_2().child(
        Label::new(title.to_uppercase())
            .size(LabelSize::XSmall)
            .color(Color::Muted)
            .medium(),
    )
}

fn dot(one: &Break, active: bool, cx: &App) -> Div {
    let color = break_color(one, active).hsla(cx);
    div()
        .size(px(9.))
        .rounded_full()
        .border_1()
        .border_color(color)
        .when(!one.off && !(one.refused && active), |this| this.bg(color))
}

pub fn break_color(one: &Break, active: bool) -> Color {
    if one.off || one.refused && active {
        Color::Placeholder
    } else if !one.log.is_empty() {
        Color::Info
    } else if !one.condition.is_empty() {
        Color::Warning
    } else {
        Color::Danger
    }
}

pub fn break_menu(
    menu: ui::ContextMenu,
    debugger: &Entity<Debugger>,
    path: &Path,
    line: usize,
    cx: &App,
) -> ui::ContextMenu {
    let one = debugger
        .read(cx)
        .breaks_in(path)
        .iter()
        .find(|one| one.line == line)
        .cloned();
    let exists = one.is_some();
    let one = one.unwrap_or_default();
    let place = (debugger.clone(), path.to_path_buf());
    let ask = |log: bool, text: String| {
        let place = place.clone();
        move |window: &mut Window, cx: &mut App| {
            let ((debugger, path), text) = (place.clone(), text.clone());
            act(window, cx, move |workspace, window, cx| {
                workspace.ask(
                    if log {
                        "Message to write instead of stopping. {name} writes a value"
                    } else {
                        "Stop only when this is true"
                    },
                    &text,
                    window,
                    cx,
                    move |text, _, _, cx| {
                        debugger.update(cx, |debugger, cx| {
                            debugger.change_break(
                                &path,
                                line,
                                |one| {
                                    *(if log {
                                        &mut one.log
                                    } else {
                                        &mut one.condition
                                    }) = text
                                },
                                cx,
                            )
                        })
                    },
                )
            })
        }
    };
    let toggle = place.clone();
    let turn = place.clone();
    let until = place.clone();
    let stopped = debugger.read(cx).is_stopped();
    let mut menu = menu
        .entry(
            if exists {
                "Remove breakpoint"
            } else {
                "Add breakpoint"
            },
            Some(IconName::Stop),
            move |_, cx| {
                toggle
                    .0
                    .update(cx, |this, cx| this.toggle_break(&toggle.1, line, cx))
            },
        )
        .entry(
            "Condition…",
            Some(IconName::Filter),
            ask(false, one.condition.clone()),
        )
        .entry(
            "Write a message…",
            Some(IconName::MessageSquare),
            ask(true, one.log.clone()),
        );
    if exists {
        menu = menu.entry(
            if one.off { "Turn on" } else { "Turn off" },
            Some(IconName::Power),
            move |_, cx| {
                turn.0.update(cx, |this, cx| {
                    this.change_break(&turn.1, line, |one| one.off = !one.off, cx)
                })
            },
        );
    }
    if stopped {
        menu = menu.entry("Run to this line", Some(IconName::Play), move |_, cx| {
            until
                .0
                .update(cx, |this, cx| this.run_to(&until.1, line, cx))
        });
    }
    menu
}

impl Render for Debugger {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let this = cx.entity();
        let beside = settings::text("terminal_side", cx) == "Right";
        let rows = self.rows();
        self.selected[0] = self.selected[0].min(rows.len().saturating_sub(1));
        let bare = self.breaks.is_empty() && self.session.is_none();
        let row_count = rows.len();
        let left = if bare {
            EmptyState::new(
                IconName::Bug,
                "No breakpoints",
                "Click left of a line number, or press F9, to stop the program there.",
            )
            .into_any_element()
        } else {
            uniform_list(
                "debug-rows",
                row_count,
                cx.processor(move |this, range: Range<usize>, _, cx| {
                    range.map(|ix| this.render_row(ix, &rows[ix], cx)).collect()
                }),
            )
            .track_scroll(self.scrolls[0].clone())
            .size_full()
            .px_1p5()
            .into_any_element()
            .with_bar("debug-rows-bar", &self.scrolls[0])
            .into_any_element()
        };
        let middle = if self.nodes.is_empty() {
            EmptyState::new(
                IconName::Eye,
                "No values yet",
                "The variables appear here when the program stops.",
            )
            .into_any_element()
        } else {
            uniform_list(
                "debug-nodes",
                self.nodes.len(),
                cx.processor(|this, range: Range<usize>, _, cx| {
                    range
                        .filter(|ix| *ix < this.nodes.len())
                        .map(|ix| this.render_node(ix, cx))
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(self.scrolls[1].clone())
            .size_full()
            .px_1p5()
            .into_any_element()
            .with_bar("debug-nodes-bar", &self.scrolls[1])
            .into_any_element()
        };
        let console = uniform_list(
            "debug-lines",
            self.lines.len(),
            cx.processor(|this, range: Range<usize>, _, _| {
                range
                    .filter(|ix| *ix < this.lines.len())
                    .map(|ix| this.render_line(ix))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(self.scrolls[2].clone())
        .size_full()
        .into_any_element()
        .with_bar("debug-lines-bar", &self.scrolls[2]);
        let state = match self.phase() {
            None => "Not running".into(),
            Some(Phase::Starting(what)) => SharedString::from(*what),
            Some(Phase::Running) => "Running".into(),
            Some(Phase::Stopped(why)) => why.clone(),
        };
        let column = |title: &'static str, extra: Option<AnyElement>| {
            v_flex()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .border_color(colors.border_variant)
                .child(
                    h_flex()
                        .flex_none()
                        .justify_between()
                        .pr_1()
                        .child(heading(title))
                        .children(extra),
                )
        };
        let line = |this: Div| {
            if beside {
                this.border_b_1()
            } else {
                this.border_r_1()
            }
        };
        let add = IconButton::new("debug-watch", IconName::Plus)
            .size(ButtonSize::Compact)
            .tooltip_with_action("Watch an expression", &AddWatch, cx)
            .on_click(cx.listener(|_, _, window, cx| Self::ask_watch(window, cx)));
        let clear = (!self.breaks.is_empty()).then(|| {
            IconButton::new("debug-clear", IconName::Trash)
                .size(ButtonSize::Compact)
                .tooltip("Remove every breakpoint")
                .on_click(cx.listener(|this, _, _, cx| this.clear_breaks(cx)))
                .into_any_element()
        });
        let empty = IconButton::new("debug-empty", IconName::Trash)
            .size(ButtonSize::Compact)
            .tooltip("Clear")
            .on_click(cx.listener(|this, _, _, cx| {
                this.lines.clear();
                cx.notify()
            }));
        v_flex()
            .size_full()
            .key_context("Debugger")
            .bg(colors.editor)
            .on_action(|_: &Cancel, window, cx| {
                act(window, cx, |workspace, window, cx| {
                    workspace.hide_terminal(window, cx)
                })
            })
            .child(
                h_flex()
                    .flex_none()
                    .w_full()
                    .h(ui::toolbar_height(cx))
                    .bg(colors.tab_bar)
                    .border_b_1()
                    .border_color(colors.border_variant)
                    .child(dock_tabs(Dock::Debug, cx))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .px_3()
                            .gap_2()
                            .child(
                                Label::new(self.title().unwrap_or("Debugger").to_string())
                                    .size(LabelSize::Small)
                                    .medium(),
                            )
                            .child(
                                div().flex_1().min_w_0().child(
                                    Label::new(state)
                                        .size(LabelSize::Small)
                                        .color(if self.is_stopped() {
                                            Color::Warning
                                        } else {
                                            Color::Muted
                                        })
                                        .truncate(),
                                ),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .px_2()
                            .gap_0p5()
                            .children(controls(self, "debug-step", cx))
                            .child(
                                IconButton::new("debug-hide", IconName::Close)
                                    .size(ButtonSize::Compact)
                                    .tooltip_with_action("Hide", &ShowDebugger, cx)
                                    .on_click(|_, window, cx| {
                                        act(window, cx, |workspace, window, cx| {
                                            workspace.hide_terminal(window, cx)
                                        })
                                    }),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .when(beside, |this| this.flex_col())
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        line(column("Where", clear))
                            .child(self.keys(0, cx).flex_1().min_h_0().child(left)),
                    )
                    .child(
                        line(column("Values", Some(add.into_any_element())))
                            .child(self.keys(1, cx).flex_1().min_h_0().child(middle)),
                    )
                    .child(
                        column("Console", Some(empty.into_any_element()))
                            .child(v_flex().flex_1().min_h_0().child(console).context_menu(
                                move |menu, _, _| {
                                    let this = this.clone();
                                    menu.entry(
                                        "Copy everything",
                                        Some(IconName::Copy),
                                        move |_, cx| {
                                            let lines = &this.read(cx).lines;
                                            let all: Vec<_> = lines
                                                .iter()
                                                .map(|line| line.text.as_ref())
                                                .collect();
                                            crate::actions::copy(all.join("\n"), cx)
                                        },
                                    )
                                },
                            ))
                            .child(
                                div()
                                    .flex_none()
                                    .border_t_1()
                                    .border_color(colors.border_variant)
                                    .px_2()
                                    .child(self.input.clone()),
                            ),
                    ),
            )
    }
}
