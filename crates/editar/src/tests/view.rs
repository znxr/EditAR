use std::ops::Range;

use gpui::{Focusable, ScrollStrategy, uniform_list};
use ui::{
    ContextMenu, CountBadge, EmptyState, ListItem, Spinner, WithBar,
    menu::{Cancel, Confirm, SelectNext, SelectPrevious},
    prelude::*,
};

use super::*;
use crate::{
    explorer::{Collapse, Expand, file_icon},
    language::problems::{Dock, dock_tabs},
    workspace::{CoverTests, RunAllTests, RunFailedTests, ShowTests, StopTests, Target, act},
};

gpui::actions!(tests, [RunSelected]);

pub fn state_icon(state: State) -> (IconName, Color) {
    match state {
        State::Idle => (IconName::Play, Color::Placeholder),
        State::Waiting => (IconName::Loader, Color::Info),
        State::Passed => (IconName::CheckCircle, Color::Success),
        State::Skipped => (IconName::Minus, Color::Warning),
        State::Failed => (IconName::XCircle, Color::Danger),
    }
}

fn time(seconds: f64) -> String {
    match seconds {
        ..0.0005 => String::new(),
        ..1. => format!("{:.0} ms", seconds * 1000.),
        ..60. => format!("{seconds:.1} s"),
        _ => format!("{:.0} min {:.0} s", (seconds / 60.).floor(), seconds % 60.),
    }
}

fn share(lines: &Lines) -> f32 {
    lines.values().filter(|hit| **hit).count() as f32 / lines.len().max(1) as f32
}

fn share_color(share: f32) -> Color {
    match share {
        0.8.. => Color::Success,
        0.5.. => Color::Warning,
        _ => Color::Danger,
    }
}

impl Focusable for Tests {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

pub fn test_menu(
    menu: ContextMenu,
    tests: &Entity<Tests>,
    path: &Path,
    group: String,
    name: String,
) -> ContextMenu {
    let (run, debug, hunt) = (tests.clone(), tests.clone(), tests.clone());
    let one = (path.to_path_buf(), group, name);
    let (two, three) = (one.clone(), one.clone());
    menu.entry("Run this test", Some(IconName::Play), move |_, cx| {
        let (path, group, name) = one.clone();
        run.update(cx, |tests, cx| {
            tests.start(Scope::Test(path, group, name), false, cx)
        })
    })
    .entry("Debug this test", Some(IconName::Bug), move |_, cx| {
        let (path, group, name) = &two;
        debug.update(cx, |tests, cx| tests.launch(path, group, name, cx))
    })
    .entry(
        "When did it break?",
        Some(IconName::History),
        move |_, cx| {
            let (path, group, name) = &three;
            hunt.update(cx, |tests, cx| tests.hunt(path, group, name, cx))
        },
    )
}

impl Tests {
    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        self.pick(self.selected.saturating_add_signed(by), cx);
    }

    pub(super) fn pick(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.selected = ix.min(self.rows.len().saturating_sub(1));
        self.scrolls[0].scroll_to_item(self.selected, ScrollStrategy::Center);
        self.scrolls[1].scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    fn fold(&mut self, open: bool, cx: &mut Context<Self>) {
        let Some((file, test)) = self.rows.get(self.selected).copied() else {
            return;
        };
        let path = &self.files[file].path;
        if open {
            if !self.closed.remove(path) {
                return self.step(1, cx);
            }
        } else {
            if test.is_some() {
                let head = self.rows.iter().position(|row| *row == (file, None));
                return self.pick(head.unwrap_or(0), cx);
            }
            self.closed.insert(path.clone());
        }
        self.lay_out(cx);
    }

    pub(super) fn scope_of(&self, ix: usize) -> Option<Scope> {
        let (file, test) = *self.rows.get(ix)?;
        let file = &self.files[file];
        Some(match test {
            None => Scope::File(file.path.clone()),
            Some(at) => {
                let owner = file.tests[..=at].iter().rfind(|test| !test.inner);
                let test = owner.unwrap_or(&file.tests[at]);
                Scope::Test(
                    file.path.clone(),
                    test.found.group.clone(),
                    test.found.name.clone(),
                )
            }
        })
    }

    fn go(&self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((file, test)) = self.rows.get(ix).copied() else {
            return;
        };
        let file = &self.files[file];
        let test = test.map(|at| &file.tests[at]);
        let line = test.map_or(0, |test| test.fault.unwrap_or(test.found.line));
        let path = file.path.clone();
        act(window, cx, move |workspace, window, cx| {
            workspace.open(path, Some(Target::Line(line + 1, 1)), window, cx)
        });
    }

    fn render_row(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let (at, test) = self.rows[ix];
        let file = &self.files[at];
        let this = cx.entity();
        let run = |id: &'static str| {
            self.scope_of(ix).map(|scope| {
                IconButton::new((id, ix), IconName::Play)
                    .size(ButtonSize::Compact)
                    .icon_color(Color::Success)
                    .tooltip("Run")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.start(scope.clone(), false, cx)
                    }))
            })
        };
        let item = ListItem::new(("test-row", ix))
            .skip_focus()
            .selected(ix == self.selected)
            .in_list(&self.focus);
        let Some(at) = test else {
            let path = Path::new(file.shown.as_ref());
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let folder = path.parent().unwrap_or(path).to_string_lossy().into_owned();
            let worst = file.tests.iter().map(|test| test.state).max();
            let (icon, color) = match worst.unwrap_or_default() {
                State::Idle => file_icon(&name),
                state => {
                    let (icon, color) = state_icon(state);
                    (icon, color)
                }
            };
            return item
                .toggle(Some(!self.closed.contains(&file.path)))
                .start_slot(Icon::new(icon).size(IconSize::Small).color(color))
                .child(Label::new(name.into_owned()).medium())
                .child(
                    Label::new(folder)
                        .size(LabelSize::XSmall)
                        .color(Color::Placeholder)
                        .truncate(),
                )
                .end_slot(
                    h_flex()
                        .flex_none()
                        .gap_1()
                        .child(
                            CountBadge::new(file.tests.iter().filter(|test| !test.inner).count())
                                .color(Color::Muted),
                        )
                        .children(run("test-file-run")),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let path = this.files[at].path.clone();
                    this.selected = ix;
                    if !this.closed.remove(&path) {
                        this.closed.insert(path);
                    }
                    this.lay_out(cx);
                }))
                .into_any_element();
        };
        let test = &file.tests[at];
        let (icon, color) = state_icon(test.state);
        let (path, found) = (file.path.clone(), test.found.clone());
        let owned = self.scope_of(ix);
        item.depth(1 + test.inner as usize)
            .start_slot(Icon::new(icon).size(IconSize::Small).color(color))
            .child(
                Label::new(test.found.name.clone())
                    .size(LabelSize::Small)
                    .truncate(),
            )
            .when(!test.found.group.is_empty() && !test.inner, |this| {
                this.child(
                    Label::new(test.found.group.clone())
                        .size(LabelSize::XSmall)
                        .color(Color::Placeholder)
                        .truncate(),
                )
            })
            .end_slot(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .children(test.seconds.map(|seconds| {
                        Label::new(time(seconds))
                            .size(LabelSize::XSmall)
                            .color(Color::Muted)
                    }))
                    .children(run("test-run")),
            )
            .on_click(
                cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                    this.selected = ix;
                    this.side = Side::Result;
                    this.scrolls[1].scroll_to_item(0, ScrollStrategy::Top);
                    if event.click_count() > 1 {
                        this.go(ix, window, cx);
                    }
                    cx.notify();
                }),
            )
            .context_menu(move |menu, _, _| {
                let Some(Scope::Test(_, group, name)) = owned.clone() else {
                    return menu;
                };
                let (path, line) = (path.clone(), found.line);
                test_menu(menu, &this, &path.clone(), group, name).entry(
                    "Go to the test",
                    Some(IconName::ArrowRight),
                    move |window, cx| {
                        let path = path.clone();
                        act(window, cx, move |workspace, window, cx| {
                            workspace.open(path, Some(Target::Line(line + 1, 1)), window, cx)
                        })
                    },
                )
            })
            .into_any_element()
    }

    fn text_line(&self, ix: usize, text: SharedString, cx: &mut Context<Self>) -> AnyElement {
        let place = self.files.iter().find_map(|file| {
            let name = file.path.file_name()?.to_str()?;
            text.contains(name)
                .then(|| find::fault(&text, &file.path, &file.unit.dir))?
                .map(|line| (file.path.clone(), line))
        });
        div()
            .id(("test-line", ix))
            .px_2()
            .child(
                Label::new(text)
                    .size(LabelSize::Small)
                    .mono()
                    .truncate()
                    .color(if place.is_some() {
                        Color::Accent
                    } else {
                        Color::Default
                    }),
            )
            .when_some(place, |this, (path, line)| {
                this.cursor_pointer()
                    .on_click(cx.listener(move |_, _, window, cx| {
                        let path = path.clone();
                        act(window, cx, move |workspace, window, cx| {
                            workspace.open(path, Some(Target::Line(line + 1, 1)), window, cx)
                        })
                    }))
            })
            .into_any_element()
    }

    fn text_list(&self, lines: Rc<Vec<SharedString>>, cx: &mut Context<Self>) -> AnyElement {
        let copied = lines.clone();
        let list = uniform_list(
            "test-lines",
            lines.len(),
            cx.processor(move |this, range: Range<usize>, _, cx| {
                range
                    .map(|ix| this.text_line(ix, lines[ix].clone(), cx))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(self.scrolls[1].clone())
        .size_full()
        .into_any_element()
        .with_bar("test-lines-bar", &self.scrolls[1]);
        v_flex()
            .size_full()
            .child(list)
            .context_menu(move |menu, _, _| {
                let copied = copied.clone();
                menu.entry("Copy everything", Some(IconName::Copy), move |_, cx| {
                    crate::actions::copy(copied.join("\n"), cx)
                })
            })
            .into_any_element()
    }

    fn render_result(&self, cx: &mut Context<Self>) -> AnyElement {
        let picked = self.rows.get(self.selected).and_then(|(file, test)| {
            let (file, at) = (&self.files[*file], (*test)?);
            let inner = file.tests[at + 1..]
                .iter()
                .take_while(|test| test.inner)
                .find(|test| test.state == State::Failed)
                .filter(|_| !file.tests[at].inner && file.tests[at].detail.is_empty());
            Some((file, inner.unwrap_or(&file.tests[at])))
        });
        let Some((file, test)) = picked else {
            return EmptyState::new(
                IconName::Flask,
                "Choose a test",
                "Its result and what it printed appear here.",
            )
            .into_any_element();
        };
        let (icon, color) = state_icon(test.state);
        let title = match test.state {
            State::Idle => "Not run yet",
            State::Waiting => "Running…",
            State::Passed => "Passed",
            State::Skipped => "Skipped",
            State::Failed if test.message.is_empty() => "Failed",
            State::Failed => test.message.as_ref(),
        };
        let line = test.fault.unwrap_or(test.found.line) + 1;
        let about = format!(
            "The test “{}” in {}:{line} fails. Find out if the code or the test is wrong and fix it.\n\n{}",
            test.found.name,
            file.shown,
            test.detail.chars().take(4000).collect::<String>()
        );
        let failed = test.state == State::Failed;
        let lines: Vec<SharedString> = test
            .detail
            .lines()
            .map(|line| line.to_string().into())
            .collect();
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .flex_none()
                    .px_2()
                    .py_1()
                    .gap_2()
                    .items_start()
                    .child(Icon::new(icon).size(IconSize::Small).color(color))
                    .child(
                        div().flex_1().min_w_0().child(
                            Label::new(title.to_string())
                                .size(LabelSize::Small)
                                .truncate(),
                        ),
                    )
                    .when(failed && settings::flag("ai", cx), |this| {
                        this.child(
                            Button::new("test-fix", "Fix with agent")
                                .size(ButtonSize::Compact)
                                .icon(IconName::Sparkles)
                                .on_click(cx.listener(move |_, _, window, cx| {
                                    let about = about.clone();
                                    act(window, cx, move |workspace, window, cx| {
                                        workspace.draft_for_agent(about, window, cx)
                                    })
                                })),
                        )
                    }),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.text_list(Rc::new(lines), cx)),
            )
            .into_any_element()
    }

    fn render_coverage(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.covered.is_empty() {
            let (title, text) = if self.is_running() {
                ("Measuring…", "The result appears here when the tests end.")
            } else {
                (
                    "No coverage yet",
                    "Run the tests with coverage to see which lines they reach.",
                )
            };
            return EmptyState::new(IconName::Gauge, title, text).into_any_element();
        }
        uniform_list(
            "test-coverage",
            self.covered.len(),
            cx.processor(|this, range: Range<usize>, _, cx| {
                range
                    .filter(|ix| *ix < this.covered.len())
                    .map(|ix| {
                        let (path, shown, lines) = &this.covered[ix];
                        let (part, path) = (share(lines), path.clone());
                        let first = lines.iter().find(|(_, hit)| !**hit);
                        let line = first.map_or(0, |(line, _)| *line);
                        let name = path.file_name().unwrap_or_default().to_string_lossy();
                        let (icon, color) = file_icon(&name);
                        ListItem::new(("covered", ix))
                            .skip_focus()
                            .start_slot(Icon::new(icon).size(IconSize::Small).color(color))
                            .child(Label::new(shown.clone()).size(LabelSize::Small).truncate())
                            .end_slot(
                                h_flex()
                                    .flex_none()
                                    .gap_2()
                                    .child(
                                        div()
                                            .w(px(80.))
                                            .h(px(4.))
                                            .rounded_full()
                                            .bg(cx.theme().colors.element)
                                            .child(
                                                div()
                                                    .h_full()
                                                    .rounded_full()
                                                    .w(gpui::relative(part))
                                                    .bg(share_color(part).hsla(cx)),
                                            ),
                                    )
                                    .child(
                                        div().w(px(36.)).child(
                                            Label::new(format!("{:.0}%", (part * 100.).floor()))
                                                .size(LabelSize::XSmall)
                                                .color(share_color(part)),
                                        ),
                                    ),
                            )
                            .on_click(cx.listener(move |_, _, window, cx| {
                                let path = path.clone();
                                act(window, cx, move |workspace, window, cx| {
                                    let target = Target::Line(line + 1, 1);
                                    workspace.open(path, Some(target), window, cx)
                                })
                            }))
                            .into_any_element()
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(self.scrolls[1].clone())
        .size_full()
        .px_1p5()
        .into_any_element()
        .with_bar("test-coverage-bar", &self.scrolls[1])
        .into_any_element()
    }

    fn total(&self) -> Option<f32> {
        let all = || self.covered.iter().flat_map(|(.., lines)| lines.values());
        let count = all().count();
        (count > 0).then(|| all().filter(|hit| **hit).count() as f32 / count as f32)
    }
}

impl Render for Tests {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let beside = settings::text("terminal_side", cx) == "Right";
        let (running, counts) = (self.is_running(), self.counts(|_, _| true));
        let filters: Vec<_> = [State::Passed, State::Failed, State::Skipped]
            .into_iter()
            .map(|state| {
                let (icon, color) = state_icon(state);
                let (count, on) = (counts[state as usize], self.only == Some(state));
                let title = match state {
                    State::Passed => "Only the ones that passed",
                    State::Failed => "Only the ones that failed",
                    _ => "Only the skipped ones",
                };
                h_flex()
                    .id(("test-kind", state as usize))
                    .h(ui::fit(22., 20.))
                    .px_1p5()
                    .gap_1()
                    .rounded_md()
                    .cursor_pointer()
                    .when(on, |this| this.bg(colors.element_selected))
                    .hover(|style| style.bg(colors.element_hover))
                    .child(Icon::new(icon).size(IconSize::XSmall).color(if count == 0 {
                        Color::Placeholder
                    } else {
                        color
                    }))
                    .child(Label::new(count.to_string()).size(LabelSize::XSmall))
                    .tooltip(Tooltip::text(title))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.only = (!on).then_some(state);
                        this.lay_out(cx);
                    }))
            })
            .collect();
        let failed = counts[State::Failed as usize] == 0;
        let buttons: Vec<_> = [
            (
                IconName::Play,
                Color::Success,
                "Run every test",
                running,
                Box::new(RunAllTests) as Box<dyn gpui::Action>,
            ),
            (
                IconName::Refresh,
                Color::Danger,
                "Run the failed ones",
                running || failed,
                Box::new(RunFailedTests),
            ),
            (
                IconName::Gauge,
                Color::Info,
                "Run every test with coverage",
                running,
                Box::new(CoverTests),
            ),
            (
                IconName::Stop,
                Color::Danger,
                "Stop",
                !running,
                Box::new(StopTests),
            ),
        ]
        .into_iter()
        .map(|(icon, color, title, off, action)| {
            IconButton::new(title, icon)
                .size(ButtonSize::Compact)
                .icon_color(color)
                .disabled(off)
                .tooltip_with_action(title, action.as_ref(), cx)
                .on_click(move |_, window, cx| window.dispatch_action(action.boxed_clone(), cx))
        })
        .collect();
        let rows = self.rows.clone();
        let left = if !rows.is_empty() {
            uniform_list(
                "test-rows",
                rows.len(),
                cx.processor(|this, range: Range<usize>, _, cx| {
                    range
                        .filter(|ix| *ix < this.rows.len())
                        .map(|ix| this.render_row(ix, cx))
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(self.scrolls[0].clone())
            .size_full()
            .px_1p5()
            .py_1()
            .into_any_element()
            .with_bar("test-rows-bar", &self.scrolls[0])
            .into_any_element()
        } else if self.scan.is_some() {
            EmptyState::new(IconName::Search, "Looking for tests…", "").into_any_element()
        } else if !self.files.is_empty() {
            EmptyState::new(
                IconName::Filter,
                "Nothing matches these filters",
                "Change the text or choose another result.",
            )
            .into_any_element()
        } else {
            EmptyState::new(
                IconName::Flask,
                "No tests found",
                "EditAR finds the tests of cargo, go, pytest, Vitest, Jest, Playwright, node:test, Pest and PHPUnit.",
            )
            .into_any_element()
        };
        let right = match self.side {
            Side::Result => self.render_result(cx),
            Side::Output if self.lines.is_empty() => EmptyState::new(
                IconName::Terminal,
                "Nothing here yet",
                "What the test tools print appears here.",
            )
            .into_any_element(),
            Side::Output => self.text_list(self.lines.clone(), cx),
            Side::Coverage => self.render_coverage(cx),
        };
        let sides: Vec<_> = [
            ("Result", Side::Result),
            ("Output", Side::Output),
            ("Coverage", Side::Coverage),
        ]
        .into_iter()
        .map(|(name, side)| {
            let label = match self.total().filter(|_| side == Side::Coverage) {
                Some(total) => format!("{name} {:.0}%", (total * 100.).floor()),
                None => name.into(),
            };
            Button::new(name, label)
                .size(ButtonSize::Compact)
                .style(ButtonStyle::Ghost)
                .selected(self.side == side)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.side = side;
                    cx.notify()
                }))
        })
        .collect();
        v_flex()
            .size_full()
            .key_context("Tests")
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
                    .child(dock_tabs(Dock::Tests, cx))
                    .child(
                        div()
                            .px_3()
                            .child(Label::new("Tests").size(LabelSize::Small).medium()),
                    )
                    .child(h_flex().flex_none().gap_1().children(filters))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .px_2()
                            .gap_2()
                            .when(running, |this| this.child(Spinner::new()))
                            .children(self.took.map(|took| {
                                Label::new(time(took.as_secs_f64()))
                                    .truncate()
                                    .size(LabelSize::XSmall)
                                    .color(Color::Muted)
                            })),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .px_2()
                            .gap_0p5()
                            .children(buttons)
                            .child(
                                div()
                                    .w(rems_from_px(200.))
                                    .px_1()
                                    .child(self.search.clone()),
                            )
                            .child(
                                IconButton::new("tests-hide", IconName::Close)
                                    .size(ButtonSize::Compact)
                                    .tooltip_with_action("Hide", &ShowTests, cx)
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
                        v_flex()
                            .key_context("TestList")
                            .track_focus(&self.focus)
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .border_color(colors.border_variant)
                            .map(|this| {
                                if beside {
                                    this.border_b_1()
                                } else {
                                    this.border_r_1()
                                }
                            })
                            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(1, cx)))
                            .on_action(
                                cx.listener(|this, _: &SelectPrevious, _, cx| this.step(-1, cx)),
                            )
                            .on_action(cx.listener(|this, _: &Confirm, window, cx| {
                                this.go(this.selected, window, cx)
                            }))
                            .on_action(cx.listener(|this, _: &Expand, _, cx| this.fold(true, cx)))
                            .on_action(
                                cx.listener(|this, _: &Collapse, _, cx| this.fold(false, cx)),
                            )
                            .on_action(cx.listener(|this, _: &RunSelected, _, cx| {
                                if let Some(scope) = this.scope_of(this.selected) {
                                    this.start(scope, false, cx)
                                }
                            }))
                            .child(left),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .child(
                                h_flex()
                                    .flex_none()
                                    .px_1p5()
                                    .py_1()
                                    .gap_0p5()
                                    .children(sides),
                            )
                            .child(v_flex().flex_1().min_h_0().child(right)),
                    ),
            )
    }
}
