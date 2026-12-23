use std::{path::PathBuf, sync::Arc, time::Duration};

use gpui::{
    AsyncApp, ClipboardItem, FocusHandle, Focusable, ScrollHandle, Subscription, WeakEntity,
};
use serde_json::{Value, json};
use ui::{Switch, prelude::*};

use crate::{
    git::{
        self, Git,
        pulls::{ask, nodes, owner_and_name},
        writer,
    },
    os, settings,
    tickets::{Account, Source, Ticket},
    viewer::toolbox::date,
};

const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const PERIODS: [(&str, i64); 6] = [
    ("Since the last one", 0),
    ("Today", 1),
    ("2 days", 2),
    ("7 days", 7),
    ("14 days", 14),
    ("30 days", 30),
];
const FINDS: &str = "query($mine: String!, $seen: String!) {
  mine: search(query: $mine, type: ISSUE, first: 50) { nodes { ... on PullRequest { number title state url updatedAt isDraft } } }
  seen: search(query: $seen, type: ISSUE, first: 50) { nodes { ... on PullRequest { number title url } } }
}";

fn plan(cx: &App) -> Value {
    settings::get("work_summary", cx)
}

fn change(key: &str, value: Value, cx: &mut App) {
    let mut plan = plan(cx);
    plan[key] = value;
    settings::set("work_summary", plan, cx);
}

fn chosen(plan: &Value) -> Vec<usize> {
    let days = plan["days"].as_array().into_iter().flatten();
    days.filter_map(|day| DAYS.iter().position(|one| day == one))
        .collect()
}

fn minutes(time: &str) -> Option<u32> {
    let (hour, minute) = time.trim().split_once(':')?;
    let (hour, minute) = (hour.parse::<u32>().ok()?, minute.parse::<u32>().ok()?);
    (hour < 24 && minute < 60).then_some(hour * 60 + minute)
}

fn is_due(plan: &Value, last: i64, now: os::Clock) -> bool {
    let time = minutes(plan["time"].as_str().unwrap_or("09:00")).unwrap_or(540);
    chosen(plan).contains(&now.weekday) && now.minute >= time && last < now.day
}

fn start_of(period: i64, last: i64, now: i64, clock: os::Clock) -> i64 {
    let today = now - i64::from(clock.minute) * 60;
    match period {
        0 if last > 0 => last.max(now - 60 * 86_400),
        0 => today - if clock.weekday == 0 { 3 } else { 1 } * 86_400,
        days => today - (days - 1) * 86_400,
    }
}

pub fn due(cx: &App) -> bool {
    let plan = plan(cx);
    if chosen(&plan).is_empty() {
        return false;
    }
    let state = settings::state();
    let last = state["summary_day"].as_i64().unwrap_or(0);
    os::clock().is_some_and(|now| is_due(&plan, last, now))
}

fn remember_day() {
    if let Some(now) = os::clock() {
        settings::update_state(|state| state["summary_day"] = json!(now.day));
    }
}

pub struct Project {
    pub name: String,
    pub root: PathBuf,
    pub web: Option<String>,
}

#[derive(Default)]
struct Work {
    done: Vec<String>,
    doing: Vec<String>,
    seen: Vec<String>,
    commits: Vec<String>,
}

fn look(project: &Project, since: i64) -> (Work, Option<String>) {
    let mut work = Work::default();
    let from = format!("--since={}", date(since));
    let who = git::run(&project.root, &["config", "user.email"]).unwrap_or_default();
    let who = who.trim();
    if !who.is_empty() {
        let author = format!("--author=<{who}>");
        let args = [
            "log",
            "--branches",
            "--no-merges",
            "--fixed-strings",
            "--reverse",
            "--format=%s",
            &from,
            &author,
        ];
        for line in git::run(&project.root, &args).unwrap_or_default().lines() {
            if !work.commits.iter().any(|one| one == line) {
                work.commits.push(line.into());
            }
        }
    }
    let Some(web) = &project.web else {
        return (work, None);
    };
    let (owner, name) = owner_and_name(web);
    let search = |more: &str| {
        let day = date(since);
        format!("repo:{owner}/{name} is:pr updated:>={day} {more}")
    };
    let found = ask(
        web,
        FINDS,
        json!({ "mine": search("author:@me"), "seen": search("reviewed-by:@me -author:@me") }),
    );
    let found = match found {
        Ok(found) => found,
        Err(error) => return (work, Some(error)),
    };
    let line = |node: &Value| {
        let title = node["title"].as_str().unwrap_or_default();
        format!(
            "[#{}]({}) {title}",
            node["number"],
            node["url"].as_str().unwrap_or_default()
        )
    };
    for node in nodes(&found["mine"]) {
        match node["state"].as_str() {
            Some("MERGED") => work.done.push(line(node)),
            Some("OPEN") => {
                let draft = if node["isDraft"] == true {
                    ", draft"
                } else {
                    ", in review"
                };
                work.doing.push(format!("{}{draft}", line(node)));
            }
            _ => {}
        }
    }
    work.seen = nodes(&found["seen"]).map(line).collect();
    (work, None)
}

fn write(projects: &[(String, Work)], tickets: &[Ticket], since: i64) -> String {
    let many = projects.len() > 1;
    let mut out = String::new();
    let mut part = |title: &str, lines: Vec<String>| {
        if !lines.is_empty() {
            out.push_str(&format!("## {title}\n\n"));
            for line in lines {
                out.push_str(&format!("- {line}\n"));
            }
            out.push('\n');
        }
    };
    let gather = |pick: fn(&Work) -> &Vec<String>| {
        let all = projects.iter().flat_map(|(name, work)| {
            pick(work).iter().map(move |line| {
                if many {
                    format!("{name}: {line}")
                } else {
                    line.clone()
                }
            })
        });
        all.collect::<Vec<_>>()
    };
    part("Merged", gather(|work| &work.done));
    part("Commits", gather(|work| &work.commits));
    part("Reviewed", gather(|work| &work.seen));
    let mut doing = gather(|work| &work.doing);
    let fresh = tickets.iter().filter(|one| one.time >= since);
    doing.extend(fresh.map(|one| {
        format!(
            "[{}]({}) {}, {}",
            one.key,
            one.url,
            one.title,
            one.state.to_lowercase()
        )
    }));
    part("In progress", doing);
    out.trim().to_string()
}

pub struct ReportView {
    projects: Arc<Vec<Project>>,
    git: Entity<Git>,
    text: Entity<TextInput>,
    time: Entity<TextInput>,
    since: i64,
    busy: Option<&'static str>,
    issues: Vec<SharedString>,
    scroll: ScrollHandle,
    focus: FocusHandle,
    _subscriptions: [Subscription; 2],
}

impl Focusable for ReportView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ReportView {
    pub fn new(projects: Vec<Project>, git: Entity<Git>, cx: &mut Context<Self>) -> Self {
        let text = cx.new(|cx| TextInput::new(cx).placeholder("Nothing yet").multiline(40));
        let time = plan(cx)["time"].as_str().unwrap_or("09:00").to_string();
        let time = cx.new(|cx| TextInput::new(cx).compact().with_text(time));
        Self {
            _subscriptions: [
                cx.observe_global::<settings::Settings>(|_, cx| cx.notify()),
                cx.subscribe(&time, |_, time, _, cx| {
                    let text = time.read(cx).text().trim().to_string();
                    if minutes(&text).is_some() && plan(cx)["time"] != json!(text) {
                        change("time", json!(text), cx);
                    }
                    cx.notify();
                }),
            ],
            projects: Arc::new(projects),
            git,
            text,
            time,
            since: 0,
            busy: None,
            issues: Vec::new(),
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle().tab_stop(true),
        }
    }

    pub fn make(&mut self, cx: &mut Context<Self>) {
        let (Some(clock), None) = (os::clock(), self.busy) else {
            return;
        };
        let now = std::time::UNIX_EPOCH
            .elapsed()
            .map_or(0, |time| time.as_secs() as i64);
        let last = settings::state()["summary_at"].as_i64().unwrap_or(0);
        let period = plan(cx)["period"].as_i64().unwrap_or(0);
        self.since = start_of(period, last, now, clock);
        self.busy = Some("Looking at your work…");
        self.issues.clear();
        let since = self.since;
        let projects = self.projects.clone();
        let work = git::query(cx, move || {
            let looks: Vec<_> = projects.iter().map(|one| look(one, since)).collect();
            let names = projects.iter().map(|one| one.name.clone());
            let (works, issues): (Vec<_>, Vec<_>) = looks.into_iter().unzip();
            (names.zip(works).collect::<Vec<_>>(), issues)
        });
        let accounts: Vec<_> = Source::ALL
            .into_iter()
            .filter(|source| source.is_on(cx))
            .map(|source| Account::load(source, self.git.read(cx).web.clone(), cx))
            .collect();
        let polish = settings::flag("ai", cx) && plan(cx)["agent"] == true;
        cx.spawn(async move |this, cx| {
            let (works, mut issues) = work.await;
            let mut tickets = Vec::new();
            for account in accounts {
                let Some(account) = account.await else {
                    continue;
                };
                let Ok(list) = cx.update(|cx| {
                    git::query(cx, move || account.list("", crate::tickets::Scope::Yours))
                }) else {
                    return;
                };
                match list.await {
                    Ok(list) => tickets.extend(list),
                    Err(error) => issues.push(Some(error)),
                }
            }
            let text = write(&works, &tickets, since);
            let empty = text.is_empty();
            this.update(cx, |this, cx| {
                this.busy = None;
                this.issues = issues.into_iter().flatten().map(Into::into).collect();
                this.text
                    .update(cx, |input, cx| input.set_text(text.clone(), cx));
                cx.notify();
            })
            .ok();
            settings::update_state(|state| state["summary_at"] = json!(now));
            if polish && !empty {
                Self::polish(&this, text, cx).await;
            }
        })
        .detach();
        cx.notify();
    }

    fn rewrite(&mut self, cx: &mut Context<Self>) {
        let text = self.text.read(cx).text().to_string();
        cx.spawn(async move |this, cx| Self::polish(&this, text, cx).await)
            .detach();
    }

    async fn polish(this: &WeakEntity<Self>, text: String, cx: &mut AsyncApp) {
        this.update(cx, |this, cx| {
            this.busy = Some("The agent is writing…");
            cx.notify();
        })
        .ok();
        let prompt = format!(
            "Turn this list of work into the update a developer reads aloud to the team. Group what belongs together, say what it means for the product instead of repeating commit messages, and keep it short. Start with what is finished, then what is in progress. Do not invent anything, keep the links and use the language of the list. Reply only with the Markdown. {}\nCHANGES\n{text}",
            writer::GUARD
        );
        let found = writer::ask(prompt, |_, _| {}, cx).await;
        this.update(cx, |this, cx| {
            this.busy = None;
            match found {
                Ok(text) => {
                    let text = writer::tidy(&text);
                    this.text.update(cx, |input, cx| input.set_text(text, cx));
                }
                Err(error) => this.issues.push(error.into()),
            }
            cx.notify();
        })
        .ok();
    }

    fn render_plan(&self, cx: &mut Context<Self>) -> AnyElement {
        let plan = plan(cx);
        let days = chosen(&plan);
        let period = plan["period"].as_i64().unwrap_or(0);
        let label = |text: &'static str| {
            div()
                .w(rems_from_px(110.))
                .flex_none()
                .child(Label::new(text).size(LabelSize::Small).color(Color::Muted))
        };
        let row = || h_flex().w_full().min_h(rems_from_px(28.)).gap_3();
        let known = PERIODS.iter().find(|(_, days)| *days == period);
        let quick = |id: &'static str, text: &'static str, days: &'static [&'static str]| {
            Button::new(id, text)
                .style(ButtonStyle::Ghost)
                .size(ButtonSize::Compact)
                .on_click(move |_, _, cx| change("days", json!(days), cx))
        };
        let wrong = minutes(self.time.read(cx).text()).is_none();
        let when = if days.is_empty() {
            "It is only made when you ask.".to_string()
        } else {
            format!(
                "It opens by itself on these days at {}, or when you open EditAR later.",
                plan["time"].as_str().unwrap_or("09:00")
            )
        };
        v_flex()
            .w_full()
            .p_4()
            .gap_3()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().colors.border)
            .bg(cx.theme().colors.surface)
            .child(
                row().child(label("Covers")).child(
                    Select::new("report-period", known.map_or("7 days", |(name, _)| *name))
                        .size(ButtonSize::Compact)
                        .options(PERIODS.map(|(name, days)| {
                            SelectOption::new(name)
                                .selected(days == period)
                                .on_select(move |_, cx| change("period", json!(days), cx))
                        })),
                ),
            )
            .child(
                row()
                    .child(label("Every"))
                    .child(
                        h_flex()
                            .gap_1()
                            .children(DAYS.iter().enumerate().map(|(ix, day)| {
                                let mut next = days.clone();
                                if days.contains(&ix) {
                                    next.retain(|one| *one != ix);
                                } else {
                                    next.push(ix);
                                    next.sort();
                                }
                                Button::new(*day, *day)
                                    .size(ButtonSize::Compact)
                                    .selected(days.contains(&ix))
                                    .on_click(move |_, _, cx| {
                                        let names: Vec<_> =
                                            next.iter().map(|ix| DAYS[*ix]).collect();
                                        change("days", json!(names), cx)
                                    })
                            })),
                    )
                    .child(quick("report-work", "Workdays", &DAYS[..5]))
                    .child(quick("report-week", "Weekly", &DAYS[4..5]))
                    .child(quick("report-never", "Never", &[])),
            )
            .child(
                row()
                    .child(label("At"))
                    .child(div().w(rems_from_px(80.)).child(self.time.clone()))
                    .child(
                        Label::new(if wrong {
                            "Write it like 09:30".into()
                        } else {
                            when
                        })
                        .size(LabelSize::Small)
                        .color(if wrong {
                            Color::Danger
                        } else {
                            Color::Placeholder
                        }),
                    ),
            )
            .when(settings::flag("ai", cx), |this| {
                let on = plan["agent"] == true;
                this.child(
                    row()
                        .child(label("Agent"))
                        .child(
                            Switch::new("report-agent", on)
                                .on_click(move |_, _, cx| change("agent", json!(!on), cx)),
                        )
                        .child(Label::new("Rewrite it for the team").size(LabelSize::Small)),
                )
            })
            .into_any_element()
    }
}

impl Render for ReportView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let idle = self.busy.is_none();
        let empty = self.text.read(cx).is_empty();
        let about = match self.busy {
            Some(busy) => busy.to_string(),
            None if self.since > 0 => format!("Since {}", git::ago(self.since)),
            None => "Your commits, pull requests, reviews and tickets.".into(),
        };
        let page = v_flex()
            .flex_none()
            .w_full()
            .max_w(rems_from_px(920.))
            .px_6()
            .py_6()
            .gap_5()
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_size(rems_from_px(22.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("Work summary"),
                    )
                    .child(Label::new(about).size(LabelSize::Small).color(Color::Muted)),
            )
            .child(self.render_plan(cx))
            .children(self.issues.iter().map(|issue| {
                div()
                    .text_size(LabelSize::Small.px())
                    .text_color(Color::Danger.hsla(cx))
                    .child(issue.clone())
            }))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("report-make", "Make it now")
                            .style(ButtonStyle::Filled)
                            .icon(IconName::Refresh)
                            .size(ButtonSize::Compact)
                            .disabled(!idle)
                            .on_click(cx.listener(|this, _, _, cx| this.make(cx))),
                    )
                    .child(
                        Button::new("report-copy", "Copy")
                            .icon(IconName::Copy)
                            .size(ButtonSize::Compact)
                            .disabled(empty)
                            .on_click(cx.listener(|this, _, window, cx| {
                                let text = this.text.read(cx).text().to_string();
                                cx.write_to_clipboard(ClipboardItem::new_string(text));
                                crate::workspace::act(window, cx, |workspace, _, cx| {
                                    workspace.toast("Copied", false, cx)
                                });
                            })),
                    )
                    .when(settings::flag("ai", cx), |this| {
                        this.child(
                            Button::new("report-polish", "Rewrite with the agent")
                                .icon(IconName::Sparkles)
                                .size(ButtonSize::Compact)
                                .disabled(!idle || empty)
                                .on_click(cx.listener(|this, _, _, cx| this.rewrite(cx))),
                        )
                    }),
            )
            .child(self.text.clone());
        v_flex()
            .size_full()
            .relative()
            .key_context("Report")
            .track_focus(&self.focus)
            .bg(cx.theme().colors.editor)
            .child(
                div()
                    .id("report-page")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(h_flex().w_full().items_start().justify_center().child(page)),
            )
            .child(Scrollbar::new("report-scroll", self.scroll.clone()))
    }
}

impl crate::workspace::Workspace {
    pub fn watch_summary(&self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let mut wait = 10;
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(wait))
                    .await;
                wait = 45;
                let gone = this.update_in(cx, |this, window, cx| {
                    if this.has_project() && due(cx) {
                        remember_day();
                        let before = window.focused(cx);
                        this.open_report(true, window, cx);
                        this.step_back(window, cx);
                        if let Some(before) = before {
                            window.focus(&before);
                        }
                        this.toast("Your work summary is ready in its tab", false, cx);
                    }
                });
                if gone.is_err() {
                    break;
                }
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_when() {
        let plan = json!({ "days": ["Mon", "Fri"], "time": "09:30" });
        let at = |weekday, minute| os::Clock {
            day: 100,
            weekday,
            minute,
        };
        assert!(is_due(&plan, 99, at(0, 570)));
        assert!(!is_due(&plan, 99, at(0, 569)) && !is_due(&plan, 100, at(0, 600)));
        assert!(!is_due(&plan, 99, at(1, 600)));
        assert_eq!((minutes("24:00"), minutes("7:05")), (None, Some(425)));
        let now = 1_000_000_000;
        assert_eq!(start_of(1, 0, now, at(2, 10)), now - 600);
        assert_eq!(start_of(0, 0, now, at(0, 0)), now - 3 * 86_400);
        assert_eq!(start_of(0, now - 50, now, at(0, 0)), now - 50);
    }

    #[test]
    fn writes_it() {
        let work = Work {
            done: vec!["[#1](u) One".into()],
            commits: vec!["fix: a".into()],
            ..Work::default()
        };
        let text = write(&[("a".into(), work)], &[], 0);
        assert_eq!(text, "## Merged\n\n- [#1](u) One\n\n## Commits\n\n- fix: a");
        assert_eq!(git::pulls::epoch(&date(1_700_000_000)), 1_700_000_000);
    }
}
