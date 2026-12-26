use std::{
    collections::HashSet,
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
};

use gpui::{
    ClipboardItem, FocusHandle, Focusable, ScrollStrategy, Subscription, UniformListScrollHandle,
    uniform_list,
};
use serde_json::Value;
use ui::{
    CountBadge, EmptyState, ListItem, WithBar,
    menu::{Cancel, Confirm, SelectNext, SelectPrevious},
    prelude::*,
};

use crate::{
    editor::view::severity_color,
    explorer::file_icon,
    language::lsp::{Lsp, LspEvent},
    settings,
    workspace::{ShowDebugger, ShowProblems, ShowTests, Target, ToggleTerminal, act},
};

struct Problem {
    range: Value,
    severity: u64,
    message: SharedString,
    source: SharedString,
}

struct File {
    path: PathBuf,
    shown: SharedString,
    problems: Vec<Problem>,
}

#[derive(Clone, Copy, PartialEq)]
enum Row {
    File(usize),
    Problem(usize, usize),
}

pub struct ProblemsPanel {
    servers: Vec<(String, Entity<Lsp>)>,
    current: Option<PathBuf>,
    files: Vec<File>,
    rows: Rc<Vec<Row>>,
    closed: HashSet<PathBuf>,
    hidden: [bool; 3],
    counts: [usize; 3],
    only_here: bool,
    selected: usize,
    search: Entity<TextInput>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    _search: Subscription,
    _servers: Vec<Subscription>,
}

impl Focusable for ProblemsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn level(severity: u64) -> usize {
    match severity {
        1 => 0,
        2 => 1,
        _ => 2,
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Dock {
    Terminal,
    Problems,
    Debug,
    Tests,
}

pub fn dock_tabs(shown: Dock, cx: &App) -> Div {
    let tab = |id: &'static str,
               icon: IconName,
               title: &'static str,
               on: bool,
               action: Box<dyn gpui::Action>| {
        let dispatch = action.boxed_clone();
        IconButton::new(id, icon)
            .size(ButtonSize::Compact)
            .selected(on)
            .tooltip_with_action(title, action.as_ref(), cx)
            .on_click(move |_, window, cx| {
                if !on {
                    window.dispatch_action(dispatch.boxed_clone(), cx)
                }
            })
    };
    h_flex()
        .flex_none()
        .h_full()
        .px_1p5()
        .gap_0p5()
        .border_r_1()
        .border_color(cx.theme().colors.border_variant)
        .child(tab(
            "dock-problems",
            IconName::AlertCircle,
            "Problems",
            shown == Dock::Problems,
            Box::new(ShowProblems),
        ))
        .child(tab(
            "dock-terminal",
            IconName::Terminal,
            "Terminal",
            shown == Dock::Terminal,
            Box::new(ToggleTerminal),
        ))
        .child(tab(
            "dock-debug",
            IconName::Bug,
            "Debugger",
            shown == Dock::Debug,
            Box::new(ShowDebugger),
        ))
        .child(tab(
            "dock-tests",
            IconName::Flask,
            "Tests",
            shown == Dock::Tests,
            Box::new(ShowTests),
        ))
}

impl ProblemsPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("Filter by message, file or tool")
                .icon(IconName::Filter)
                .compact()
        });
        let subscription = cx.subscribe(&search, |this, _, _, cx| this.load(cx));
        Self {
            servers: Vec::new(),
            current: None,
            files: Vec::new(),
            rows: Rc::default(),
            closed: HashSet::new(),
            hidden: [false; 3],
            counts: [0; 3],
            only_here: false,
            selected: 0,
            search,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle().tab_stop(true),
            _search: subscription,
            _servers: Vec::new(),
        }
    }

    pub fn set_servers(&mut self, servers: Vec<(String, Entity<Lsp>)>, cx: &mut Context<Self>) {
        self._servers = servers
            .iter()
            .map(|(_, lsp)| {
                cx.subscribe(lsp, |this, _, event, cx| {
                    if matches!(event, LspEvent::Diagnostics) {
                        this.load(cx);
                    }
                })
            })
            .collect();
        self.servers = servers;
        self.load(cx);
    }

    pub fn set_current(&mut self, path: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.current != path {
            self.current = path;
            self.load(cx);
        }
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).text().trim().to_lowercase();
        let mut files: Vec<File> = Vec::new();
        self.counts = [0; 3];
        let all = self
            .servers
            .iter()
            .map(|(label, lsp)| (label, lsp.read(cx)));
        for (label, lsp, path, item) in all.flat_map(|(label, lsp)| {
            lsp.all_diagnostics()
                .into_iter()
                .map(move |(path, item)| (label, lsp, path, item))
        }) {
            if self.only_here && Some(path) != self.current.as_ref() {
                continue;
            }
            let shown = crate::os::slashed(
                &Path::new(label).join(path.strip_prefix(&lsp.root).unwrap_or(path)),
            );
            if !query.split_whitespace().all(|word| {
                [item.message.as_ref(), &shown, &item.source]
                    .iter()
                    .any(|text| text.to_lowercase().contains(word))
            }) {
                continue;
            }
            self.counts[level(item.severity)] += 1;
            if self.hidden[level(item.severity)] {
                continue;
            }
            let ix = files
                .iter()
                .position(|file| file.path == *path)
                .unwrap_or_else(|| {
                    files.push(File {
                        path: path.clone(),
                        shown: shown.into(),
                        problems: Vec::new(),
                    });
                    files.len() - 1
                });
            let message = item
                .message
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .into();
            files[ix].problems.push(Problem {
                range: item.range.clone(),
                severity: item.severity,
                message,
                source: item.source.clone(),
            });
        }
        for file in &mut files {
            file.problems
                .sort_by_key(|item| (item.range["start"]["line"].as_u64(), item.severity));
        }
        files.sort_by_key(|file| {
            (
                Some(&file.path) != self.current.as_ref(),
                file.shown.clone(),
            )
        });
        self.files = files;
        self.lay_out(cx);
    }

    fn lay_out(&mut self, cx: &mut Context<Self>) {
        let rows = self.files.iter().enumerate().flat_map(|(ix, file)| {
            let count = if self.closed.contains(&file.path) {
                0
            } else {
                file.problems.len()
            };
            std::iter::once(Row::File(ix)).chain((0..count).map(move |at| Row::Problem(ix, at)))
        });
        self.rows = Rc::new(rows.collect());
        self.selected = self.selected.min(self.rows.len().saturating_sub(1));
        cx.notify();
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        if !self.rows.is_empty() {
            self.selected = self
                .selected
                .saturating_add_signed(by)
                .min(self.rows.len() - 1);
            self.scroll
                .scroll_to_item(self.selected, ScrollStrategy::Center);
            cx.notify();
        }
    }

    fn activate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = ix;
        match self.rows.get(ix) {
            Some(Row::File(file)) => {
                let path = self.files[*file].path.clone();
                if !self.closed.remove(&path) {
                    self.closed.insert(path);
                }
                self.lay_out(cx);
            }
            Some(Row::Problem(file, at)) => {
                let file = &self.files[*file];
                let (path, range) = (file.path.clone(), file.problems[*at].range.clone());
                act(window, cx, move |workspace, window, cx| {
                    workspace.open(path, Some(Target::Range(range)), window, cx)
                });
                cx.notify();
            }
            None => {}
        }
    }

    fn render_row(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        let selected = ix == self.selected;
        match self.rows[ix] {
            Row::File(at) => {
                let file = &self.files[at];
                let path = Path::new(file.shown.as_ref());
                let name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                let folder = path.parent().unwrap_or(path).to_string_lossy().into_owned();
                let (icon, color) = file_icon(&name);
                ListItem::new(("problem-file", ix))
                    .skip_focus()
                    .toggle(Some(!self.closed.contains(&file.path)))
                    .selected(selected)
                    .start_slot(Icon::new(icon).size(IconSize::Small).color(color))
                    .child(Label::new(name).medium())
                    .child(
                        Label::new(folder)
                            .size(LabelSize::XSmall)
                            .color(Color::Placeholder)
                            .truncate(),
                    )
                    .end_slot(CountBadge::new(file.problems.len()).color(Color::Muted))
                    .on_click(cx.listener(move |this, _, window, cx| this.activate(ix, window, cx)))
                    .into_any_element()
            }
            Row::Problem(at, item) => {
                let file = &self.files[at];
                let problem = &file.problems[item];
                let (line, column) = (
                    problem.range["start"]["line"].as_u64().unwrap_or(0) + 1,
                    problem.range["start"]["character"].as_u64().unwrap_or(0) + 1,
                );
                let icon = match problem.severity {
                    1 => IconName::XCircle,
                    2 => IconName::AlertTriangle,
                    _ => IconName::Info,
                };
                let (message, place) = (
                    problem.message.to_string(),
                    format!("{}:{line}", file.shown),
                );
                let about = format!("{} reports in {place}:\n{message}", problem.source);
                ListItem::new(("problem", ix))
                    .skip_focus()
                    .depth(1)
                    .selected(selected)
                    .in_list(&self.focus)
                    .start_slot(
                        Icon::new(icon)
                            .size(IconSize::Small)
                            .color(severity_color(problem.severity)),
                    )
                    .child(
                        div()
                            .id(("problem-text", ix))
                            .min_w_0()
                            .child(
                                Label::new(problem.message.clone())
                                    .size(LabelSize::Small)
                                    .truncate(),
                            )
                            .when(problem.message.len() > 90, |this| {
                                this.tooltip(Tooltip::text(problem.message.clone()))
                            }),
                    )
                    .end_slot(
                        h_flex()
                            .flex_none()
                            .gap_2()
                            .child(
                                div().px_1p5().rounded_md().bg(colors.element).child(
                                    Label::new(problem.source.clone())
                                        .size(LabelSize::XSmall)
                                        .color(Color::Muted),
                                ),
                            )
                            .child(
                                Label::new(format!("{line}:{column}"))
                                    .size(LabelSize::XSmall)
                                    .color(Color::Placeholder)
                                    .mono(),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| this.activate(ix, window, cx)))
                    .context_menu(move |menu, _, cx| {
                        let (about, message, place) =
                            (about.clone(), message.clone(), place.clone());
                        let menu = menu
                            .entry("Copy message", Some(IconName::Copy), move |_, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(message.clone()))
                            })
                            .entry("Copy location", Some(IconName::Link), move |_, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(place.clone()))
                            });
                        if !settings::flag("ai", cx) {
                            return menu;
                        }
                        menu.separator().entry(
                            "Fix with agent",
                            Some(IconName::Sparkles),
                            move |window, cx| {
                                let text = format!("Fix this problem. {about}");
                                act(window, cx, move |workspace, window, cx| {
                                    workspace.draft_for_agent(text, window, cx)
                                })
                            },
                        )
                    })
                    .into_any_element()
            }
        }
    }
}

impl Render for ProblemsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let count = self.rows.len();
        let total: usize = self.counts.iter().sum();
        let kinds = [
            ("Errors", IconName::XCircle, Color::Danger),
            ("Warnings", IconName::AlertTriangle, Color::Warning),
            ("Notes", IconName::Info, Color::Info),
        ];
        let filters: Vec<_> = kinds
            .into_iter()
            .enumerate()
            .map(|(ix, (title, icon, color))| {
                let off = self.hidden[ix];
                h_flex()
                    .id(("problem-kind", ix))
                    .h(ui::fit(22., 20.))
                    .px_1p5()
                    .gap_1()
                    .rounded_md()
                    .cursor_pointer()
                    .when(!off, |this| this.bg(colors.element))
                    .hover(|style| style.bg(colors.element_hover))
                    .child(Icon::new(icon).size(IconSize::XSmall).color(
                        if off || self.counts[ix] == 0 {
                            Color::Placeholder
                        } else {
                            color
                        },
                    ))
                    .child(
                        Label::new(self.counts[ix].to_string())
                            .size(LabelSize::XSmall)
                            .color(if off {
                                Color::Placeholder
                            } else {
                                Color::Default
                            }),
                    )
                    .tooltip(Tooltip::text(format!(
                        "{} {}",
                        if off { "Show" } else { "Hide" },
                        title.to_lowercase()
                    )))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.hidden[ix] = !this.hidden[ix];
                        this.load(cx);
                    }))
            })
            .collect();
        let rows = self.rows.clone();
        let working: Vec<_> = self
            .servers
            .iter()
            .flat_map(|(_, lsp)| lsp.read(cx).progress())
            .collect();
        let body = if count > 0 {
            uniform_list(
                "problem-rows",
                count,
                cx.processor(move |this, range: Range<usize>, _, cx| {
                    range
                        .filter(|ix| *ix < rows.len().min(this.rows.len()))
                        .map(|ix| this.render_row(ix, cx))
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(self.scroll.clone())
            .size_full()
            .px_1p5()
            .py_1()
            .into_any_element()
            .with_bar("problems-bar", &self.scroll)
            .into_any_element()
        } else if total > 0 || !self.search.read(cx).text().is_empty() {
            EmptyState::new(
                IconName::Filter,
                "Nothing matches these filters",
                "Change the text or turn a kind of problem back on.",
            )
            .into_any_element()
        } else if let Some(one) = working.first() {
            EmptyState::new(
                IconName::Clock,
                "Still checking…",
                format!(
                    "{} is working. Problems show up here on their own.",
                    one.server
                ),
            )
            .into_any_element()
        } else {
            EmptyState::new(
                IconName::CheckCircle,
                "No problems",
                if self.only_here {
                    "This file is clean."
                } else {
                    "Nothing to fix in the files checked so far."
                },
            )
            .into_any_element()
        };
        v_flex()
            .size_full()
            .key_context("Problems")
            .track_focus(&self.focus)
            .bg(colors.editor)
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.step(-1, cx)))
            .on_action(
                cx.listener(|this, _: &Confirm, window, cx| {
                    this.activate(this.selected, window, cx)
                }),
            )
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
                    .child(dock_tabs(Dock::Problems, cx))
                    .child(
                        div()
                            .px_3()
                            .child(Label::new("Problems").size(LabelSize::Small).medium()),
                    )
                    .child(h_flex().flex_none().gap_1().children(filters))
                    .child(div().flex_1())
                    .child(
                        h_flex()
                            .flex_none()
                            .px_2()
                            .gap_2()
                            .child(
                                Button::new("problems-here", "This file")
                                    .size(ButtonSize::Compact)
                                    .selected(self.only_here)
                                    .style(ButtonStyle::Ghost)
                                    .tooltip("Only the open file")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.only_here = !this.only_here;
                                        this.load(cx);
                                    })),
                            )
                            .child(div().w(rems_from_px(240.)).child(self.search.clone()))
                            .child(
                                IconButton::new("problems-hide", IconName::Close)
                                    .size(ButtonSize::Compact)
                                    .tooltip_with_action("Hide", &ShowProblems, cx)
                                    .on_click(|_, window, cx| {
                                        act(window, cx, |workspace, window, cx| {
                                            workspace.hide_terminal(window, cx)
                                        })
                                    }),
                            ),
                    ),
            )
            .child(v_flex().flex_1().min_h_0().w_full().child(body))
    }
}
