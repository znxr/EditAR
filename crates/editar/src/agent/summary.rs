use ui::{ListItem, prelude::*};

use super::*;
use crate::git::{Git, pulls::PullsPanel, pulls::check_icon};

const WIDTH: f32 = 290.;
const ROOM: f32 = 1180.;
const FEW: usize = 5;

pub struct Place {
    git: Entity<Git>,
    pulls: Entity<PullsPanel>,
    _subscriptions: [Subscription; 2],
}

fn small(text: impl Into<SharedString>, color: Color) -> Label {
    Label::new(text).size(LabelSize::XSmall).color(color)
}

fn row(id: impl Into<ElementId>, icon: IconName, color: Color, text: SharedString) -> ListItem {
    ListItem::new(id)
        .start_slot(Icon::new(icon).size(IconSize::Small).color(color))
        .child(Label::new(text).size(LabelSize::Small).truncate())
}

fn counts((added, removed): (usize, usize)) -> Div {
    h_flex()
        .gap_1()
        .child(small(format!("+{added}"), Color::Success).mono())
        .child(small(format!("−{removed}"), Color::Danger).mono())
}

impl AgentPanel {
    pub fn set_place(
        &mut self,
        git: Entity<Git>,
        pulls: Entity<PullsPanel>,
        cx: &mut Context<Self>,
    ) {
        self.place = Some(Place {
            _subscriptions: [
                cx.observe(&git, |this, _, cx| {
                    this.look_around(cx);
                    cx.notify();
                }),
                cx.observe(&pulls, |_, _, cx| cx.notify()),
            ],
            git,
            pulls,
        });
        self.look_around(cx);
    }

    pub fn look_around(&self, cx: &mut Context<Self>) {
        if let Some(place) = &self.place
            && self.zoomed
            && settings::flag("agent_summary", cx)
            && place.git.read(cx).on_github()
        {
            place.pulls.update(cx, |pulls, cx| pulls.wake(cx));
        }
    }

    pub(super) fn has_summary(&self, window: &Window, cx: &App) -> bool {
        self.zoomed
            && settings::flag("agent_summary", cx)
            && self.watched.is_none()
            && window.viewport_size().width >= rems_from_px(ROOM).to_pixels(window.rem_size())
    }

    fn summary_agent(&self, cx: &App) -> Div {
        let colors = cx.theme().colors;
        let name = Self::name(cx);
        let model = self
            .choices
            .iter()
            .find(|choice| choice.category == "model")
            .and_then(|choice| {
                let mut options = choice.options.iter();
                options.find(|(value, _)| *value == choice.current)
            })
            .map(|(_, name)| name.clone());
        let used = self
            .usage
            .filter(|(_, size)| *size > 0)
            .map(|(used, size)| (used as f32 / size as f32).min(1.));
        v_flex()
            .pl(rems_from_px(26.))
            .pr_2()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Icon::new(if name.starts_with("Claude") {
                            IconName::AgentClaude
                        } else {
                            IconName::Bot
                        })
                        .size(IconSize::Small),
                    )
                    .child(Label::new(name).semibold().truncate())
                    .child(div().flex_1())
                    .children(model.map(|model| small(model, Color::Muted).truncate())),
            )
            .children(used.map(|used| {
                let color = if used > 0.8 {
                    Color::Warning
                } else {
                    Color::Accent
                };
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .justify_between()
                            .child(small("Context used", Color::Muted))
                            .child(small(format!("{:.0}%", used * 100.), color)),
                    )
                    .child(
                        div()
                            .h(rems_from_px(4.))
                            .rounded_full()
                            .bg(colors.element)
                            .child(
                                div()
                                    .h_full()
                                    .rounded_full()
                                    .bg(color.hsla(cx))
                                    .w(relative(used)),
                            ),
                    )
            }))
    }

    fn summary_project(&self, cx: &mut Context<Self>) -> Div {
        let block = v_flex().child(
            row(
                "summary-project",
                IconName::Folder,
                Color::Muted,
                file_name(&self.root).into(),
            )
            .on_click(|_, window, cx| {
                window.dispatch_action(Box::new(workspace::SwitchFolder), cx)
            }),
        );
        let Some(place) = &self.place else {
            return block;
        };
        let git = place.git.read(cx);
        if git.root.is_none() {
            return block;
        }
        let status = &git.status;
        let (ahead, behind) = (status.ahead, status.behind);
        let total = git
            .stats
            .values()
            .fold((0, 0), |sum, count| (sum.0 + count.0, sum.1 + count.1));
        let (own, waiting) = place.pulls.read(cx).around(&status.branch);
        let pulls = place.pulls.clone();
        block
            .child(
                row(
                    "summary-branch",
                    IconName::GitBranch,
                    Color::Muted,
                    status.branch.clone().into(),
                )
                .when(ahead + behind > 0, |this| {
                    this.end_slot(small(format!("{ahead}↑ {behind}↓"), Color::Placeholder))
                })
                .on_click(|_, window, cx| {
                    window.dispatch_action(Box::new(workspace::SwitchBranch), cx)
                }),
            )
            .child(
                row(
                    "summary-changes",
                    IconName::GitCompare,
                    Color::Muted,
                    match status.entries.len() {
                        0 => "No changes".into(),
                        1 => "1 change".into(),
                        many => format!("{many} changes").into(),
                    },
                )
                .when(total != (0, 0), |this| this.end_slot(counts(total)))
                .on_click(|_, window, cx| {
                    act(window, cx, |workspace, window, cx| {
                        workspace.show_source_control(window, cx)
                    })
                }),
            )
            .children(own.map(|(number, title, checks)| {
                let state = check_icon(&checks);
                row(
                    "summary-pull",
                    IconName::GitPullRequest,
                    Color::Success,
                    format!("#{number} {title}").into(),
                )
                .when_some(state, |this, (icon, color)| {
                    this.end_slot(Icon::new(icon).size(IconSize::Small).color(color))
                })
                .on_click(move |_, window, cx| {
                    pulls.update(cx, |pulls, cx| pulls.open(number, window, cx))
                })
            }))
            .when(waiting > 0, |this| {
                this.child(
                    row(
                        "summary-reviews",
                        IconName::Eye,
                        Color::Warning,
                        "Waiting for your review".into(),
                    )
                    .end_slot(small(waiting.to_string(), Color::Warning))
                    .on_click(|_, window, cx| {
                        act(window, cx, |workspace, window, cx| {
                            workspace.show_pulls(window, cx)
                        })
                    }),
                )
            })
    }

    fn summary_part(
        &self,
        title: impl Into<SharedString>,
        at: usize,
        rows: Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let hidden = rows.len().saturating_sub(FEW);
        let open = self.unrolled[at];
        (!rows.is_empty()).then(|| {
            v_flex()
                .child(
                    div()
                        .pl(rems_from_px(26.))
                        .pr_2()
                        .pb_1()
                        .child(small(title, Color::Muted).semibold()),
                )
                .children(rows.into_iter().take(if open { usize::MAX } else { FEW }))
                .when(hidden > 0, |this| {
                    this.child(
                        row(
                            ("summary-more", at),
                            if open {
                                IconName::ChevronUp
                            } else {
                                IconName::ChevronDown
                            },
                            Color::Placeholder,
                            if open {
                                "Show less".into()
                            } else {
                                format!("Show {hidden} more").into()
                            },
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.unrolled[at] ^= true;
                            cx.notify();
                        })),
                    )
                })
        })
    }

    pub(super) fn render_summary(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        let mut entries = self.entries.iter().rev();
        let steps = entries.find_map(|entry| match entry {
            Entry::Plan(steps) => Some(steps),
            _ => None,
        });
        let steps = steps.into_iter().flatten().enumerate();
        let steps = steps.map(|(ix, (text, status))| {
            let (icon, color) = match status.as_str() {
                "completed" => (IconName::CheckCircle, Color::Success),
                "in_progress" => (IconName::PlayCircle, Color::Accent),
                _ => (IconName::Clock, Color::Placeholder),
            };
            row(("summary-step", ix), icon, color, text.clone().into()).into_any_element()
        });
        let files = self.edits(cx).into_iter().enumerate();
        let files = files.map(|(ix, (path, count))| {
            let name = file_name(&path);
            let (icon, color) = crate::explorer::file_icon(&name);
            row(("summary-file", ix), icon, color, name.into())
                .end_slot(counts(count))
                .on_click(move |_, window, cx| {
                    let path = path.clone();
                    act(window, cx, move |workspace, window, cx| {
                        workspace.diff_with_head(path, window, cx)
                    })
                })
                .into_any_element()
        });
        let past = self.past.iter().enumerate();
        let past = past.filter(|(_, past)| {
            !self.entries.is_empty() && self.session.as_ref() != Some(&past.id)
        });
        let past = past.map(|(ix, past)| {
            let id = past.id.clone();
            row(
                ("summary-chat", ix),
                IconName::MessageSquare,
                Color::Muted,
                past.title.clone(),
            )
            .end_slot(small(past.updated.clone(), Color::Placeholder))
            .on_click(cx.listener(move |this, _, _, cx| this.resume(id.clone(), cx)))
            .into_any_element()
        });
        let (steps, files, past) = (steps.collect(), files.collect(), past.collect());
        let working = self.children.iter().filter(|child| child.is_working());
        let working = working.count();
        let mut crew = self.child_rows(cx);
        if working > 1 {
            crew.insert(
                0,
                row(
                    "summary-stop-all",
                    IconName::Stop,
                    Color::Muted,
                    "Stop all of them".into(),
                )
                .on_click(cx.listener(|this, _, _, _| {
                    let working = this.children.iter().filter(|child| child.is_working());
                    working.for_each(|child| this.stop_child(&child.id))
                }))
                .into_any_element(),
            );
        }
        let crew_title = match (working, self.children.len()) {
            (0, all) => format!("SUBAGENTS · {all}"),
            (some, all) => format!("SUBAGENTS · {some} OF {all} WORKING"),
        };
        let parts = [
            Some(self.summary_agent(cx)),
            Some(self.summary_project(cx)),
            self.summary_part(crew_title, 3, crew, cx),
            self.summary_part("PLAN", 0, steps, cx),
            self.summary_part("CHANGED IN THIS CHAT", 1, files, cx),
            self.summary_part("PREVIOUS CHATS", 2, past, cx),
        ];
        let parts = parts.into_iter().flatten().enumerate().map(|(ix, part)| {
            part.w_full().py_2().when(ix > 0, |this| {
                this.border_t_1().border_color(colors.border_variant)
            })
        });
        div()
            .flex_none()
            .w(rems_from_px(WIDTH))
            .h_full()
            .py_3()
            .pr_3()
            .child(
                div()
                    .relative()
                    .max_h_full()
                    .rounded_lg()
                    .border_1()
                    .border_color(colors.border_variant)
                    .bg(colors.element.opacity(0.4))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(
                        v_flex()
                            .id("agent-summary")
                            .min_h_0()
                            .px_1()
                            .overflow_y_scroll()
                            .track_scroll(&self.summary_scroll)
                            .children(parts.map(|part| part.flex_none())),
                    )
                    .child(Scrollbar::new(
                        "agent-summary-scroll",
                        self.summary_scroll.clone(),
                    )),
            )
            .into_any_element()
    }
}
