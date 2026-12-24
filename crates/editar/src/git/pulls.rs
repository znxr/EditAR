pub mod card;
pub mod checks;
mod create;
pub mod view;

use std::{collections::HashMap, io::Write, process::Stdio};

use gpui::{FocusHandle, Focusable, ScrollHandle, Subscription, WeakEntity};
use serde_json::{Value, json};
use ui::{
    EmptyState, ListItem, SectionHeader,
    menu::{Confirm, SelectNext, SelectPrevious},
    prelude::*,
};

use self::{
    create::{Created, NewPull},
    view::PullView,
};
use crate::{
    avatar::avatar,
    git::{self, Git, GitEvent},
    viewer::markdown::{self, Segment},
    workspace::act,
};

gpui::actions!(pulls, [CommentOnOld, NextFile, PreviousFile, MarkViewed]);

const NO_TOOL: &str = "Install the GitHub CLI (gh) from cli.github.com and sign in with: gh auth login. EditAR uses that session and never sees your password.";
const NO_LOGIN: &str = "Sign in to GitHub from a terminal with: gh auth login";
const WAITING: &str = "WAITING FOR YOUR REVIEW";
const LIST: &str = "query($name: String!, $wanted: String!, $mine: String!, $owner: String!) {
  wanted: search(query: $wanted, type: ISSUE, first: 30) { nodes { ...P } }
  mine: search(query: $mine, type: ISSUE, first: 30) { nodes { ...P } }
  repository(owner: $owner, name: $name) { pullRequests(states: OPEN, first: 60, orderBy: { field: UPDATED_AT, direction: DESC }) { totalCount nodes { ...P } } }
}
fragment P on PullRequest { number title isDraft updatedAt reviewDecision headRefName totalCommentsCount author { login } CHECKS }";
const CHECKS: &str = "commits(last: 1) { nodes { commit { statusCheckRollup { state } } } }";

pub fn ask(web: &str, query: &str, variables: Value) -> Result<Value, String> {
    if crate::os::on_path("gh").is_none() {
        return Err(NO_TOOL.into());
    }
    let host = web.split('/').nth(2).unwrap_or("github.com");
    let mut child = crate::os::command("gh")
        .args(["api", "graphql", "--hostname", host, "--input", "-"])
        .env("GH_PROMPT_DISABLED", "1")
        .current_dir(crate::os::home())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| error.to_string())?;
    if let Some(mut input) = child.stdin.take() {
        let _ = input.write_all(
            json!({ "query": query, "variables": variables })
                .to_string()
                .as_bytes(),
        );
    }
    let output = child
        .wait_with_output()
        .map_err(|error| error.to_string())?;
    answer(&output.stdout, &String::from_utf8_lossy(&output.stderr))
}

fn answer(stdout: &[u8], stderr: &str) -> Result<Value, String> {
    let mut value: Value = serde_json::from_slice(stdout).unwrap_or_default();
    let data = value["data"].take();
    if data
        .as_object()
        .is_some_and(|data| !data.is_empty() && data.values().all(|part| !part.is_null()))
    {
        return Ok(data);
    }
    if stderr.contains("gh auth login") || value["message"] == json!("Bad credentials") {
        return Err(NO_LOGIN.into());
    }
    Err(value["errors"][0]["message"]
        .as_str()
        .or(value["message"].as_str())
        .or(stderr.lines().next())
        .filter(|text| !text.is_empty())
        .unwrap_or("GitHub did not answer")
        .into())
}

pub fn owner_and_name(web: &str) -> (&str, &str) {
    web.splitn(4, '/')
        .nth(3)
        .and_then(|path| path.split_once('/'))
        .unwrap_or_default()
}

fn home_of(web: &str) -> Result<String, String> {
    let (owner, name) = owner_and_name(web);
    let found = ask(
        web,
        "query($owner: String!, $name: String!) { repository(owner: $owner, name: $name) { url parent { url } } }",
        json!({ "owner": owner, "name": name }),
    )?;
    let repository = &found["repository"];
    repository["parent"]["url"]
        .as_str()
        .or(repository["url"].as_str())
        .map(str::to_string)
        .ok_or("This repository was not found on GitHub".into())
}

pub fn text(value: &Value) -> SharedString {
    value.as_str().unwrap_or_default().to_string().into()
}

pub fn prose(value: &Value) -> Vec<Segment> {
    let source = value.as_str().unwrap_or_default().replace("\r\n", "\n");
    let mut parts = source.split("<!--");
    let mut shown = parts.next().unwrap_or_default().to_string();
    for part in parts {
        shown.push_str(part.split_once("-->").map_or("", |(_, after)| after));
    }
    markdown::segments(&shown)
}

pub fn nodes(value: &Value) -> impl Iterator<Item = &Value> {
    value["nodes"].as_array().into_iter().flatten()
}

pub fn login(value: &Value) -> SharedString {
    value["login"]
        .as_str()
        .unwrap_or("ghost")
        .to_string()
        .into()
}

pub fn face(login: &str, size: f32, cx: &mut App) -> AnyElement {
    avatar(
        login,
        &format!("{login}@users.noreply.github.com"),
        true,
        size,
        cx,
    )
}

pub fn epoch(date: &str) -> i64 {
    let part = |range| date.get(range).and_then(|text: &str| text.parse().ok());
    let part = |range| part(range).unwrap_or(0_i64);
    let (year, month, day) = (part(0..4), part(5..7), part(8..10));
    let (year, month) = if month < 3 {
        (year - 1, month + 9)
    } else {
        (year, month - 3)
    };
    let days =
        year * 365 + year / 4 - year / 100 + year / 400 + (month * 153 + 2) / 5 + day - 719_469;
    days * 86_400 + part(11..13) * 3_600 + part(14..16) * 60 + part(17..19)
}

pub fn check_icon(state: &str) -> Option<(IconName, Color)> {
    Some(match state {
        "" => return None,
        "SUCCESS" | "NEUTRAL" | "SKIPPED" => (IconName::CheckCircle, Color::Success),
        "PENDING" | "EXPECTED" => (IconName::Clock, Color::Warning),
        _ => (IconName::XCircle, Color::Danger),
    })
}

#[derive(Clone)]
struct Brief {
    number: u64,
    title: SharedString,
    author: SharedString,
    branch: SharedString,
    time: i64,
    draft: bool,
    comments: u64,
    decision: SharedString,
    checks: SharedString,
}

fn brief(node: &Value) -> Option<Brief> {
    Some(Brief {
        number: node["number"].as_u64()?,
        title: text(&node["title"]),
        author: login(&node["author"]),
        branch: text(&node["headRefName"]),
        time: epoch(node["updatedAt"].as_str()?),
        draft: node["isDraft"] == json!(true),
        comments: node["totalCommentsCount"].as_u64().unwrap_or(0),
        decision: text(&node["reviewDecision"]),
        checks: text(&node["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"]),
    })
}

type Sections = Vec<(&'static str, Vec<Brief>)>;

fn sections(found: &Value) -> Sections {
    let mut known = Vec::new();
    [
        (WAITING, &found["wanted"]),
        ("YOURS", &found["mine"]),
        ("OPEN", &found["repository"]["pullRequests"]),
    ]
    .into_iter()
    .map(|(title, list)| {
        let briefs: Vec<_> = nodes(list)
            .filter_map(brief)
            .filter(|brief| !known.contains(&brief.number))
            .collect();
        known.extend(briefs.iter().map(|brief| brief.number));
        (title, briefs)
    })
    .filter(|(_, briefs)| !briefs.is_empty())
    .collect()
}

struct Loaded {
    web: String,
    total: u64,
    sections: Sections,
}

fn load(web: &str, home: Option<String>, checks: bool) -> Result<Loaded, String> {
    let web = home.map_or_else(|| home_of(web), Ok)?;
    let (owner, name) = owner_and_name(&web);
    let search = |who: &str| format!("repo:{owner}/{name} is:pr is:open {who}:@me");
    let found = ask(
        &web,
        &LIST.replace("CHECKS", if checks { CHECKS } else { "" }),
        json!({ "owner": owner, "name": name, "wanted": search("review-requested"), "mine": search("author") }),
    )?;
    Ok(Loaded {
        total: found["repository"]["pullRequests"]["totalCount"]
            .as_u64()
            .unwrap_or(0),
        sections: sections(&found),
        web,
    })
}

pub struct PullsPanel {
    git: Entity<Git>,
    loaded: Option<Result<Loaded, SharedString>>,
    loading: bool,
    asked: Option<std::time::Instant>,
    views: HashMap<u64, WeakEntity<PullView>>,
    selected: Option<u64>,
    filter: Entity<TextInput>,
    making: Option<(Entity<NewPull>, Subscription)>,
    pub visible: bool,
    scroll: ScrollHandle,
    focus: FocusHandle,
    _subscriptions: [Subscription; 2],
}

impl Focusable for PullsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl PullsPanel {
    pub fn new(git: Entity<Git>, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("Filter, or a number to open")
                .icon(IconName::Search)
                .compact()
        });
        let subscriptions = [
            cx.subscribe(&git, |this, _, event, cx| {
                if matches!(event, GitEvent::Changed) && this.visible && this.loaded.is_none() {
                    this.refresh(cx);
                }
            }),
            cx.subscribe(&filter, |_, _, _, cx| cx.notify()),
        ];
        Self {
            git,
            loaded: None,
            loading: false,
            asked: None,
            views: HashMap::new(),
            selected: None,
            filter,
            making: None,
            visible: false,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle().tab_stop(true),
            _subscriptions: subscriptions,
        }
    }

    pub fn show(&mut self, cx: &mut Context<Self>) {
        self.visible = true;
        self.wake(cx);
    }

    pub fn around(&self, branch: &str) -> (Option<(u64, SharedString, SharedString)>, usize) {
        let Some(Ok(loaded)) = &self.loaded else {
            return (None, 0);
        };
        let shared = ["main", "master", "develop"].contains(&branch);
        let mut briefs = loaded.sections.iter().flat_map(|(_, briefs)| briefs);
        let own = briefs
            .find(|brief| !shared && brief.branch == branch)
            .map(|brief| (brief.number, brief.title.clone(), brief.checks.clone()));
        let mut sections = loaded.sections.iter();
        let waiting = sections
            .find(|(title, _)| *title == WAITING)
            .map_or(0, |(_, briefs)| briefs.len());
        (own, waiting)
    }

    pub fn wake(&mut self, cx: &mut Context<Self>) {
        if self
            .asked
            .is_none_or(|asked| asked.elapsed().as_secs() > 60)
        {
            self.refresh(cx);
        }
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(web) = self.git.read(cx).web.clone().filter(|_| !self.loading) else {
            return;
        };
        self.loading = true;
        self.asked = Some(std::time::Instant::now());
        let home = match &self.loaded {
            Some(Ok(loaded)) => Some(loaded.web.clone()),
            _ => None,
        };
        let whole = home.is_some();
        let work = git::query(cx, move || load(&web, home, whole));
        cx.spawn(async move |this, cx| {
            let loaded = work.await;
            this.update(cx, |this, cx| {
                this.loading = false;
                let more = !whole && loaded.is_ok();
                this.loaded = Some(loaded.map_err(Into::into));
                if more {
                    this.refresh(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub fn make(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Ok(loaded)) = &self.loaded else {
            return;
        };
        let (git, home) = (self.git.clone(), loaded.web.clone());
        let form = cx.new(|cx| NewPull::new(git, home, window, cx));
        let ended = cx.subscribe_in(&form, window, |this, _, event, window, cx| {
            this.making = None;
            if let Created::Done(number) = event {
                this.refresh(cx);
                this.open(*number, window, cx);
            }
            window.focus(&this.focus);
            cx.notify();
        });
        self.making = Some((form, ended));
        cx.notify();
    }

    fn shown(&self, cx: &App) -> Sections {
        let query = self.filter.read(cx).text().trim().to_lowercase();
        let Some(Ok(loaded)) = &self.loaded else {
            return Vec::new();
        };
        loaded
            .sections
            .iter()
            .map(|(title, briefs)| {
                let found = briefs.iter().filter(|brief| {
                    format!(
                        "#{} {} {} {}",
                        brief.number, brief.title, brief.author, brief.branch
                    )
                    .to_lowercase()
                    .contains(&query)
                });
                (*title, found.cloned().collect::<Vec<_>>())
            })
            .filter(|(_, briefs)| !briefs.is_empty())
            .collect()
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let numbers: Vec<u64> = self
            .shown(cx)
            .iter()
            .flat_map(|(_, briefs)| briefs.iter().map(|brief| brief.number))
            .collect();
        let at = numbers
            .iter()
            .position(|number| Some(*number) == self.selected);
        let next = at.map_or(0, |at| {
            (at as isize + by).clamp(0, numbers.len() as isize - 1) as usize
        });
        self.selected = numbers.get(next).copied();
        cx.notify();
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.filter.read(cx).text().trim().trim_start_matches('#');
        let typed = typed.parse().ok();
        let shown = self.shown(cx);
        let mut listed = shown
            .iter()
            .flat_map(|(_, briefs)| briefs.iter().map(|brief| brief.number));
        let chosen = self.selected.filter(|_| typed.is_none());
        if let Some(number) = typed.or(chosen).or(listed.next()) {
            self.open(number, window, cx);
        }
    }

    pub fn open(&mut self, number: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Ok(loaded)) = &self.loaded else {
            return;
        };
        self.selected = Some(number);
        let known = self.views.get(&number).and_then(WeakEntity::upgrade);
        let view = known.unwrap_or_else(|| {
            let (git, web) = (self.git.clone(), loaded.web.clone());
            cx.new(|cx| PullView::new(git, web, number, cx))
        });
        self.views.insert(number, view.downgrade());
        act(window, cx, move |workspace, window, cx| {
            workspace.open_pull(view, window, cx)
        });
        cx.notify();
    }

    fn render_brief(&self, brief: &Brief, cx: &mut Context<Self>) -> AnyElement {
        let small = |text: String| {
            Label::new(text)
                .size(LabelSize::XSmall)
                .color(Color::Placeholder)
        };
        let number = brief.number;
        let verdict = match brief.decision.as_ref() {
            "APPROVED" => Some(("Approved", Color::Success)),
            "CHANGES_REQUESTED" => Some(("Changes requested", Color::Danger)),
            _ => None,
        };
        ListItem::new(("pull", number as usize))
            .skip_focus()
            .height(rems_from_px(46.))
            .selected(self.selected == Some(number))
            .start_slot(face(&brief.author, 20., cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        Label::new(brief.title.clone())
                            .truncate()
                            .color(if brief.draft {
                                Color::Muted
                            } else {
                                Color::Default
                            }),
                    )
                    .child(
                        h_flex()
                            .gap_1p5()
                            .child(small(format!("#{number}")).mono())
                            .when(brief.draft, |this| this.child(small("Draft".into())))
                            .children(verdict.map(|(text, color)| {
                                div()
                                    .flex_none()
                                    .child(Label::new(text).size(LabelSize::XSmall).color(color))
                            }))
                            .child(
                                div()
                                    .min_w_0()
                                    .child(small(git::ago(brief.time)).truncate()),
                            ),
                    ),
            )
            .end_slot(
                h_flex()
                    .gap_1p5()
                    .when(brief.comments > 0, |this| {
                        this.child(
                            Icon::new(IconName::MessageSquare)
                                .size(IconSize::XSmall)
                                .color(Color::Placeholder),
                        )
                        .child(small(brief.comments.to_string()))
                    })
                    .children(
                        check_icon(&brief.checks).map(|(icon, color)| {
                            Icon::new(icon).size(IconSize::Small).color(color)
                        }),
                    ),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                window.focus(&this.focus);
                this.open(number, window, cx)
            }))
            .into_any_element()
    }
}

impl Render for PullsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let git = self.git.read(cx);
        let online = git.web.is_some();
        let shown = self.shown(cx);
        let mut rows = Vec::new();
        for (title, briefs) in &shown {
            rows.push(
                h_flex()
                    .px_2()
                    .pt_2()
                    .pb_1()
                    .gap_1p5()
                    .child(
                        Label::new(*title)
                            .size(LabelSize::XSmall)
                            .color(Color::Muted)
                            .semibold(),
                    )
                    .child(CountBadge::new(briefs.len()))
                    .into_any_element(),
            );
            rows.extend(briefs.iter().map(|brief| self.render_brief(brief, cx)));
        }
        let empty = |title: &'static str, detail: SharedString| {
            div()
                .flex_1()
                .child(EmptyState::new(IconName::GitPullRequest, title, detail))
                .into_any_element()
        };
        v_flex()
            .size_full()
            .key_context("PullsPanel")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &Confirm, window, cx| this.confirm(window, cx)))
            .child(
                SectionHeader::new("PULL REQUESTS")
                    .action(
                        IconButton::new("pulls-new", IconName::Plus)
                            .size(ButtonSize::Compact)
                            .tooltip("New pull request from this branch")
                            .disabled(!matches!(self.loaded, Some(Ok(_))))
                            .on_click(cx.listener(|this, _, window, cx| this.make(window, cx))),
                    )
                    .action(
                        IconButton::new("pulls-refresh", IconName::Refresh)
                            .size(ButtonSize::Compact)
                            .tooltip("Refresh")
                            .disabled(self.loading || !online)
                            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                    ),
            )
            .child(match &self.loaded {
                _ if !online => empty(
                    "Not on GitHub",
                    "This project has no GitHub remote called origin.".into(),
                ),
                _ if self.making.is_some() => div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .children(self.making.as_ref().map(|(form, _)| form.clone()))
                    .into_any_element(),
                None => empty("Loading…", "".into()),
                Some(Err(error)) => empty("GitHub is not available", error.clone()),
                Some(Ok(loaded)) => v_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(div().px_3().pb_1().child(self.filter.clone()))
                    .child(if rows.is_empty() {
                        empty(
                            if loaded.total == 0 {
                                "No open pull requests"
                            } else {
                                "Nothing matches"
                            },
                            "".into(),
                        )
                    } else {
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .child(
                                v_flex()
                                    .id("pulls-list")
                                    .size_full()
                                    .px_1p5()
                                    .pb_2()
                                    .overflow_y_scroll()
                                    .track_scroll(&self.scroll)
                                    .children(rows),
                            )
                            .child(Scrollbar::new("pulls-scroll", self.scroll.clone()))
                            .into_any_element()
                    })
                    .into_any_element(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_addresses() {
        assert_eq!(epoch("1970-01-01T00:00:00Z"), 0);
        assert_eq!(epoch("2024-02-29T12:30:05Z"), 1_709_209_805);
        assert_eq!(epoch("2026-12-31T23:59:59Z"), 1_798_761_599);
        assert_eq!(epoch(""), epoch("0000-00-00"));
        assert_eq!(owner_and_name("https://github.com/ana/app"), ("ana", "app"));
        assert_eq!(owner_and_name("nothing"), ("", ""));
    }

    #[test]
    fn answers() {
        let read = |text: &str, error: &str| answer(text.as_bytes(), error);
        assert_eq!(
            read(
                r#"{"data":{"a":{"b":1}},"errors":[{"message":"partly"}]}"#,
                "gh: partly"
            ),
            Ok(json!({ "a": { "b": 1 } }))
        );
        assert_eq!(
            read(
                r#"{"data":{"a":null},"errors":[{"message":"refused"}]}"#,
                "gh: refused"
            ),
            Err("refused".into())
        );
        assert_eq!(
            read(
                "",
                "To get started with GitHub CLI, please run:  gh auth login"
            ),
            Err(NO_LOGIN.into())
        );
        assert_eq!(read("", "no network"), Err("no network".into()));
        assert_eq!(read("", ""), Err("GitHub did not answer".into()));
    }

    #[test]
    fn each_pull_request_is_listed_once() {
        let pull = |number: u64| json!({ "number": number, "title": "t", "updatedAt": "2026-01-01T00:00:00Z", "author": null });
        let found = json!({
            "wanted": { "nodes": [pull(1), {}] },
            "mine": { "nodes": [] },
            "repository": { "pullRequests": { "nodes": [pull(2), pull(1)] } },
        });
        let listed: Vec<_> = sections(&found)
            .into_iter()
            .map(|(title, briefs)| (title, briefs.iter().map(|brief| brief.number).collect()))
            .collect();
        assert_eq!(
            listed,
            [("WAITING FOR YOUR REVIEW", vec![1]), ("OPEN", vec![2])]
        );
    }
}
