use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use gpui::{FocusHandle, Focusable, ScrollHandle, Subscription};
use serde_json::{Value, json};
use ui::{
    EmptyState, ListItem, Tag,
    menu::{Confirm, SelectNext, SelectPrevious},
    prelude::*,
};

use super::{
    MarkViewed, NextFile, PreviousFile, ask, check_icon,
    checks::{self, Fault},
    epoch, face, login, nodes, owner_and_name, prose, text,
};
use crate::{
    agent::prose::Weave,
    explorer::file_icon,
    git::{
        self, Git, GitEvent,
        compare::{File, parse},
        diff::Side,
    },
    settings,
    viewer::markdown::{self, Segment},
    workspace::{Target, act},
};

const FIND: &str = "query($owner: String!, $name: String!, $number: Int!) { repository(owner: $owner, name: $name) {
  viewerPermission mergeCommitAllowed squashMergeAllowed rebaseMergeAllowed
  pullRequest(number: $number) {
    id title body url state isDraft createdAt mergeable reviewDecision viewerDidAuthor
    baseRefName headRefName baseRefOid headRefOid additions deletions author { login }
    comments(last: 50) { nodes { body createdAt author { login } } }
    reviews(last: 50) { nodes { body createdAt state author { login } } }
    reviewThreads(first: 100) { nodes { id path line diffSide isResolved isOutdated viewerCanReply viewerCanResolve viewerCanUnresolve comments(first: 50) { nodes { body createdAt author { login } } } } }
    files(first: 100) { nodes { path viewerViewedState } }
    commits(last: 1) { nodes { commit { statusCheckRollup { contexts(first: 80) { nodes { ... on CheckRun { name status conclusion detailsUrl } ... on StatusContext { context state targetUrl } } } } } } }
  } } }";

pub struct Talk {
    author: SharedString,
    time: i64,
    verdict: Option<(&'static str, Color)>,
    body: Vec<Segment>,
}

fn talk(node: &Value) -> Talk {
    Talk {
        author: login(&node["author"]),
        time: epoch(node["createdAt"].as_str().unwrap_or_default()),
        verdict: match node["state"].as_str() {
            Some("APPROVED") => Some(("approved", Color::Success)),
            Some("CHANGES_REQUESTED") => Some(("requested changes", Color::Danger)),
            Some("DISMISSED") => Some(("review dismissed", Color::Muted)),
            _ => None,
        },
        body: prose(&node["body"]),
    }
}

pub struct Thread {
    pub id: String,
    path: String,
    left: bool,
    line: Option<usize>,
    pub resolved: bool,
    pub can_reply: bool,
    pub can_resolve: bool,
    pub talk: Vec<Talk>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Draft {
    pub path: String,
    pub left: bool,
    pub line: usize,
    pub body: String,
}

impl Draft {
    fn to_json(&self) -> Value {
        let side = if self.left { "LEFT" } else { "RIGHT" };
        json!({ "path": self.path, "side": side, "line": self.line, "body": self.body })
    }

    fn from_json(value: &Value) -> Option<Self> {
        Some(Self {
            path: value["path"].as_str()?.into(),
            left: value["side"] == json!("LEFT"),
            line: value["line"].as_u64()? as usize,
            body: value["body"].as_str()?.into(),
        })
    }
}

struct Found {
    id: String,
    title: SharedString,
    url: String,
    state: &'static str,
    author: SharedString,
    time: i64,
    base: SharedString,
    head: SharedString,
    commits: (String, String),
    counts: (u64, u64),
    decision: SharedString,
    own: bool,
    can_merge: bool,
    methods: Vec<(&'static str, &'static str)>,
    checks: Vec<(SharedString, SharedString, String)>,
    body: Vec<Segment>,
    talk: Vec<Talk>,
    threads: Vec<Thread>,
    viewed: HashSet<String>,
}

fn find(repository: &Value) -> Result<Found, String> {
    let pull = &repository["pullRequest"];
    let id = pull["id"]
        .as_str()
        .ok_or("This pull request was not found")?;
    let yes = |value: &Value| *value == json!(true);
    let open = pull["state"] == json!("OPEN");
    let mut talks: Vec<_> = nodes(&pull["comments"])
        .chain(nodes(&pull["reviews"]))
        .map(talk)
        .filter(|talk| talk.verdict.is_some() || !talk.body.is_empty())
        .collect();
    talks.sort_by_key(|talk| talk.time);
    let rollup = &pull["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["contexts"];
    Ok(Found {
        id: id.into(),
        title: text(&pull["title"]),
        url: pull["url"].as_str().unwrap_or_default().into(),
        state: match pull["state"].as_str() {
            Some("MERGED") => "Merged",
            Some("CLOSED") => "Closed",
            _ if yes(&pull["isDraft"]) => "Draft",
            _ => "Open",
        },
        author: login(&pull["author"]),
        time: epoch(pull["createdAt"].as_str().unwrap_or_default()),
        base: text(&pull["baseRefName"]),
        head: text(&pull["headRefName"]),
        commits: (
            pull["baseRefOid"].as_str().unwrap_or_default().into(),
            pull["headRefOid"].as_str().unwrap_or_default().into(),
        ),
        counts: (
            pull["additions"].as_u64().unwrap_or(0),
            pull["deletions"].as_u64().unwrap_or(0),
        ),
        decision: text(&pull["reviewDecision"]),
        own: yes(&pull["viewerDidAuthor"]),
        can_merge: open
            && !yes(&pull["isDraft"])
            && pull["mergeable"] == json!("MERGEABLE")
            && matches!(
                repository["viewerPermission"].as_str(),
                Some("WRITE" | "MAINTAIN" | "ADMIN")
            ),
        methods: [
            ("mergeCommitAllowed", ("Merge commit", "MERGE")),
            ("squashMergeAllowed", ("Squash and merge", "SQUASH")),
            ("rebaseMergeAllowed", ("Rebase and merge", "REBASE")),
        ]
        .into_iter()
        .filter(|(key, _)| yes(&repository[*key]))
        .map(|(_, method)| method)
        .collect(),
        checks: nodes(rollup)
            .map(|check| {
                let running = check["status"]
                    .as_str()
                    .is_some_and(|now| now != "COMPLETED");
                let state = if running {
                    "PENDING".into()
                } else {
                    text(
                        check["conclusion"]
                            .as_str()
                            .map_or(&check["state"], |_| &check["conclusion"]),
                    )
                };
                let either = |a: &str, b: &str| {
                    check[a]
                        .as_str()
                        .or(check[b].as_str())
                        .unwrap_or_default()
                        .to_string()
                };
                (
                    either("name", "context").into(),
                    state,
                    either("detailsUrl", "targetUrl"),
                )
            })
            .collect(),
        body: prose(&pull["body"]),
        talk: talks,
        threads: nodes(&pull["reviewThreads"])
            .map(|thread| {
                let resolved = yes(&thread["isResolved"]);
                Thread {
                    id: thread["id"].as_str().unwrap_or_default().into(),
                    path: thread["path"].as_str().unwrap_or_default().into(),
                    left: thread["diffSide"] == json!("LEFT"),
                    line: thread["line"]
                        .as_u64()
                        .filter(|_| !yes(&thread["isOutdated"]))
                        .map(|line| line as usize),
                    can_reply: yes(&thread["viewerCanReply"]),
                    can_resolve: yes(&thread[if resolved {
                        "viewerCanUnresolve"
                    } else {
                        "viewerCanResolve"
                    }]),
                    resolved,
                    talk: nodes(&thread["comments"]).map(talk).collect(),
                }
            })
            .collect(),
        viewed: nodes(&pull["files"])
            .filter(|file| file["viewerViewedState"] == json!("VIEWED"))
            .filter_map(|file| file["path"].as_str().map(str::to_string))
            .collect(),
    })
}

struct Changes {
    from: String,
    to: String,
    files: Vec<File>,
}

fn changes(root: &Path, (base, head): (String, String)) -> Result<Changes, String> {
    let missing = [&base, &head]
        .iter()
        .any(|hash| git::run(root, &["cat-file", "-e", &format!("{hash}^{{commit}}")]).is_err());
    if missing {
        git::run(
            root,
            &[
                "fetch",
                "--no-tags",
                "--no-write-fetch-head",
                "origin",
                &base,
                &head,
            ],
        )?;
    }
    let from =
        git::run(root, &["merge-base", &base, &head]).map_or(base, |hash| hash.trim().to_string());
    let diff = |what: &str| git::run(root, &["diff", what, "-z", "-M", &from, &head, "--"]);
    Ok(Changes {
        files: parse(&diff("--name-status")?, &diff("--numstat")?, ""),
        from,
        to: head,
    })
}

pub fn render_talk(id: String, talk: &Talk, weave: &mut Weave, cx: &mut App) -> AnyElement {
    let small = |text: String, color: Color| Label::new(text).size(LabelSize::Small).color(color);
    v_flex()
        .w_full()
        .min_w_0()
        .gap_1p5()
        .child(
            h_flex()
                .gap_2()
                .child(face(&talk.author, 20., cx))
                .child(
                    Label::new(talk.author.clone())
                        .size(LabelSize::Small)
                        .semibold(),
                )
                .children(talk.verdict.map(|(text, color)| small(text.into(), color)))
                .child(small(git::ago(talk.time), Color::Placeholder)),
        )
        .when(!talk.body.is_empty(), |this| {
            this.child(div().pl(rems_from_px(28.)).child(markdown::render(
                id.into(),
                &talk.body,
                weave,
                cx,
            )))
        })
        .into_any_element()
}

pub struct PullView {
    pub git: Entity<Git>,
    web: String,
    pub number: u64,
    found: Option<Result<Found, SharedString>>,
    changes: Option<Result<Changes, SharedString>>,
    pub drafts: Vec<Draft>,
    summary: Entity<TextInput>,
    selected: Option<usize>,
    all_checks: bool,
    faults: HashMap<String, Option<Result<Fault, SharedString>>>,
    pub busy: bool,
    scroll: ScrollHandle,
    focus: FocusHandle,
    _subscription: Subscription,
}

impl Focusable for PullView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl PullView {
    pub fn new(git: Entity<Git>, web: String, number: u64, cx: &mut Context<Self>) -> Self {
        let summary = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("Say something about the whole change…")
                .multiline(10)
        });
        let mut this = Self {
            git,
            web,
            number,
            found: None,
            changes: None,
            drafts: Vec::new(),
            _subscription: cx.subscribe(&summary, |_, _, _, cx| cx.notify()),
            summary,
            selected: None,
            all_checks: false,
            faults: HashMap::new(),
            busy: false,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle().tab_stop(true),
        };
        this.drafts = settings::state()["reviews"][this.key()]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Draft::from_json)
            .collect();
        this.load(cx);
        this
    }

    fn key(&self) -> String {
        format!("{}/pull/{}", self.web, self.number)
    }

    pub fn title(&self) -> SharedString {
        match &self.found {
            Some(Ok(found)) => format!("#{} {}", self.number, found.title).into(),
            _ => format!("#{}", self.number).into(),
        }
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let (web, number) = (self.web.clone(), self.number);
        let work = git::query(cx, move || {
            let (owner, name) = owner_and_name(&web);
            let variables = json!({ "owner": owner, "name": name, "number": number });
            find(&ask(&web, FIND, variables)?["repository"])
        });
        cx.spawn(async move |this, cx| {
            let found = work.await;
            this.update(cx, |this, cx| {
                match found {
                    Err(error) if matches!(this.found, Some(Ok(_))) => {
                        this.say(GitEvent::Failed(error), cx)
                    }
                    found => this.found = Some(found.map_err(Into::into)),
                }
                this.load_changes(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn load_changes(&mut self, cx: &mut Context<Self>) {
        let (Some(Ok(found)), Some(root)) = (&self.found, self.git.read(cx).root.clone()) else {
            return;
        };
        let commits = found.commits.clone();
        if matches!(&self.changes, Some(Ok(changes)) if changes.to == commits.1) {
            return;
        }
        let work = git::query(cx, move || changes(&root, commits));
        cx.spawn(async move |this, cx| {
            let changes = work.await;
            this.update(cx, |this, cx| {
                this.changes = Some(changes.map_err(Into::into));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn say(&self, event: GitEvent, cx: &mut Context<Self>) {
        self.git.update(cx, |_, cx| cx.emit(event));
    }

    fn change(
        &mut self,
        query: &'static str,
        input: Value,
        done: &'static str,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        let web = self.web.clone();
        let work = git::query(cx, move || ask(&web, query, json!({ "input": input })));
        cx.spawn(async move |this, cx| {
            let outcome = work.await;
            this.update(cx, |this, cx| {
                this.busy = false;
                match outcome {
                    Ok(_) => {
                        then(this, cx);
                        if !done.is_empty() {
                            this.say(GitEvent::Done(done.into()), cx);
                        }
                        this.load(cx);
                    }
                    Err(error) => this.say(GitEvent::Failed(error), cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub fn threads_at(&self, path: &str, left: bool, line: usize) -> impl Iterator<Item = &Thread> {
        let threads = match &self.found {
            Some(Ok(found)) => &found.threads[..],
            _ => &[],
        };
        threads.iter().filter(move |thread| {
            thread.line == Some(line) && thread.left == left && thread.path == path
        })
    }

    pub fn mark_at(&self, path: &str, left: bool, line: usize) -> Option<Color> {
        let drafted =
            |draft: &Draft| draft.line == line && draft.left == left && draft.path == path;
        if self.drafts.iter().any(drafted) {
            return Some(Color::Warning);
        }
        let mut threads = self.threads_at(path, left, line);
        let first = threads.next()?;
        let open = !first.resolved || threads.any(|thread| !thread.resolved);
        Some(if open { Color::Accent } else { Color::Muted })
    }

    fn remember(&self, cx: &mut Context<Self>) {
        let (key, drafts) = (self.key(), self.drafts.iter().map(Draft::to_json));
        let drafts: Vec<_> = drafts.collect();
        settings::update_state(|state| {
            if !drafts.is_empty() {
                state["reviews"][key] = json!(drafts);
            } else if let Some(reviews) = state["reviews"].as_object_mut() {
                reviews.remove(&key);
            }
        });
        cx.notify();
    }

    pub fn add_draft(&mut self, draft: Draft, cx: &mut Context<Self>) {
        self.drafts.push(draft);
        self.remember(cx);
    }

    pub fn reply(
        &mut self,
        thread: String,
        body: String,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut App) + 'static,
    ) {
        self.change(
            "mutation($input: AddPullRequestReviewThreadReplyInput!) { addPullRequestReviewThreadReply(input: $input) { clientMutationId } }",
            json!({ "pullRequestReviewThreadId": thread, "body": body }),
            "",
            cx,
            |_, cx| then(cx),
        );
    }

    pub fn resolve(&mut self, thread: String, resolved: bool, cx: &mut Context<Self>) {
        self.change(
            if resolved {
                "mutation($input: ResolveReviewThreadInput!) { resolveReviewThread(input: $input) { clientMutationId } }"
            } else {
                "mutation($input: UnresolveReviewThreadInput!) { unresolveReviewThread(input: $input) { clientMutationId } }"
            },
            json!({ "threadId": thread }),
            "",
            cx,
            |_, _| {},
        );
    }

    fn submit(&mut self, event: &'static str, cx: &mut Context<Self>) {
        let (Some(Ok(found)), Some(Ok(changes))) = (&self.found, &self.changes) else {
            return;
        };
        let threads: Vec<_> = self.drafts.iter().map(Draft::to_json).collect();
        let sent = self.drafts.clone();
        self.change(
            "mutation($input: AddPullRequestReviewInput!) { addPullRequestReview(input: $input) { clientMutationId } }",
            json!({
                "pullRequestId": found.id,
                "commitOID": changes.to,
                "event": event,
                "body": self.summary.read(cx).text().trim(),
                "threads": threads,
            }),
            "Review sent",
            cx,
            move |this, cx| {
                this.drafts.retain(|draft| !sent.contains(draft));
                this.remember(cx);
                this.summary.update(cx, |summary, cx| summary.clear(cx));
            },
        );
    }

    fn merge(
        &mut self,
        method: (&'static str, &'static str),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(Ok(found)) = &self.found else {
            return;
        };
        let input = json!({ "pullRequestId": found.id, "mergeMethod": method.1, "expectedHeadOid": found.commits.1 });
        let answer = window.prompt(
            gpui::PromptLevel::Warning,
            &format!("Merge #{} into {}?", self.number, found.base),
            Some(&format!("{}: {}", method.0, found.title)),
            &["Merge", "Cancel"],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if answer.await == Ok(0) {
                this.update(cx, |this, cx| {
                    this.change(
                        "mutation($input: MergePullRequestInput!) { mergePullRequest(input: $input) { clientMutationId } }",
                        input,
                        "Merged",
                        cx,
                        |this, cx| this.git.update(cx, |git, cx| git.fetch(cx)),
                    )
                })
                .ok();
            }
        })
        .detach();
    }

    fn check_out(&mut self, cx: &mut Context<Self>) {
        let (number, web) = (self.number.to_string(), self.web.clone());
        self.git.update(cx, |git, cx| {
            let work = move |root: &Path| {
                if !crate::trust::allows_git(root) {
                    return Err(crate::trust::BLOCKED.into());
                }
                let output = crate::os::command("gh")
                    .args(["pr", "checkout", &number, "--repo", &web])
                    .env("GH_PROMPT_DISABLED", "1")
                    .env("GIT_TERMINAL_PROMPT", "0")
                    .current_dir(root)
                    .stdin(std::process::Stdio::null())
                    .output()
                    .map_err(|error| error.to_string())?;
                if output.status.success() {
                    Ok(())
                } else {
                    Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
                }
            };
            git.job("Pull request checked out", work, None, cx)
        });
    }

    fn ask_agent(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Ok(changes)) = &self.changes else {
            return;
        };
        let text = format!(
            "Review pull request #{}. Its changes are the output of: git diff {} {}\nLook for bugs, missing cases and broken callers in the rest of the project. List what you find with file and line, most serious first. Do not change any file and do not publish anything.",
            self.number, changes.from, changes.to
        );
        act(window, cx, |workspace, window, cx| {
            workspace.draft_for_agent(text, window, cx)
        });
    }

    fn files(&self) -> &[File] {
        match &self.changes {
            Some(Ok(changes)) => &changes.files,
            _ => &[],
        }
    }

    fn select(&mut self, by: isize, cx: &mut Context<Self>) {
        let last = self.files().len() as isize - 1;
        self.selected = (last >= 0).then(|| {
            self.selected
                .map_or(0, |at| (at as isize + by).clamp(0, last) as usize)
        });
        cx.notify();
    }

    pub fn step(&mut self, from: &str, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = self.files().iter().position(|file| file.path == from);
        self.select(by, cx);
        self.open(window, cx);
    }

    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(at), Some(Ok(changes))) = (self.selected, &self.changes) else {
            return;
        };
        let (Some(file), Some(root)) = (changes.files.get(at), self.git.read(cx).root.clone())
        else {
            return;
        };
        let side = |absent: char, commit: &str, path: &str| {
            if file.status == absent {
                Side::Empty
            } else {
                Side::Object(format!("{commit}:{path}"))
            }
        };
        let left = side('A', &changes.from, &file.old);
        let right = side('D', &changes.to, &file.path);
        let (path, pull, name) = (root.join(&file.path), cx.entity(), file.path.clone());
        act(window, cx, move |workspace, window, cx| {
            workspace.open_review(path, left, right, (pull, name), window, cx)
        });
    }

    pub fn is_viewed(&self, path: &str) -> bool {
        matches!(&self.found, Some(Ok(found)) if found.viewed.contains(path))
    }

    pub fn mark_viewed(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(Ok(found)) = &mut self.found else {
            return;
        };
        let viewed = found.viewed.insert(path.clone());
        if !viewed {
            found.viewed.remove(&path);
        }
        let (web, input) = (
            self.web.clone(),
            json!({ "pullRequestId": found.id, "path": path }),
        );
        let work = git::query(cx, move || {
            let query = if viewed {
                "mutation($input: MarkFileAsViewedInput!) { markFileAsViewed(input: $input) { clientMutationId } }"
            } else {
                "mutation($input: UnmarkFileAsViewedInput!) { unmarkFileAsViewed(input: $input) { clientMutationId } }"
            };
            ask(&web, query, json!({ "input": input }))
        });
        cx.spawn(async move |this, cx| {
            if let Err(error) = work.await {
                this.update(cx, |this, cx| {
                    this.say(GitEvent::Failed(error), cx);
                    this.load(cx);
                })
                .ok();
            }
        })
        .detach();
        cx.notify();
    }

    pub fn render_draft(
        &self,
        ix: usize,
        draft: &Draft,
        named: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        h_flex()
            .w_full()
            .items_start()
            .gap_2()
            .child(Tag::new("Pending").color(Color::Warning))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .when(named, |this| {
                        this.child(
                            Label::new(format!("{}:{}", draft.path, draft.line))
                                .size(LabelSize::XSmall)
                                .color(Color::Muted)
                                .truncate(),
                        )
                    })
                    .child(div().w_full().child(draft.body.clone())),
            )
            .child(
                IconButton::new(("draft-remove", ix), IconName::Trash)
                    .size(ButtonSize::Compact)
                    .tooltip("Delete this comment")
                    .disabled(self.busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if ix < this.drafts.len() {
                            this.drafts.remove(ix);
                            this.remember(cx);
                        }
                    })),
            )
            .into_any_element()
    }

    fn render_head(&self, found: &Found, cx: &mut Context<Self>) -> AnyElement {
        let small =
            |text: String, color: Color| Label::new(text).size(LabelSize::Small).color(color);
        let button = |id: &'static str, label: &'static str, icon: IconName| {
            Button::new(id, label).icon(icon).size(ButtonSize::Compact)
        };
        let decision = match found.decision.as_ref() {
            "APPROVED" => Some(("Approved", Color::Success)),
            "CHANGES_REQUESTED" => Some(("Changes requested", Color::Danger)),
            "REVIEW_REQUIRED" => Some(("Review required", Color::Warning)),
            _ => None,
        };
        let (url, methods, weak) = (found.url.clone(), found.methods.clone(), cx.weak_entity());
        let ready = matches!(self.changes, Some(Ok(_)));
        v_flex()
            .w_full()
            .gap_3()
            .child(
                div()
                    .w_full()
                    .text_size(rems_from_px(20.))
                    .line_height(rems_from_px(27.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(found.title.clone()),
            )
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .gap_2()
                    .child(Tag::new(found.state).color(match found.state {
                        "Open" => Color::Success,
                        "Merged" => Color::Accent,
                        "Closed" => Color::Danger,
                        _ => Color::Muted,
                    }))
                    .children(decision.map(|(text, color)| Tag::new(text).color(color)))
                    .child(face(&found.author, 20., cx))
                    .child(small(found.author.to_string(), Color::Default))
                    .child(small(git::ago(found.time), Color::Placeholder))
                    .child(small(found.head.to_string(), Color::Accent).mono())
                    .child(
                        Icon::new(IconName::ArrowRight)
                            .size(IconSize::XSmall)
                            .color(Color::Placeholder),
                    )
                    .child(small(found.base.to_string(), Color::Muted).mono()),
            )
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        button("pull-checkout", "Check out", IconName::GitBranch)
                            .tooltip("Switch this project to the branch of the pull request")
                            .disabled(self.git.read(cx).busy.is_some())
                            .on_click(cx.listener(|this, _, _, cx| this.check_out(cx))),
                    )
                    .when(settings::flag("ai", cx), |this| {
                        this.child(
                            button("pull-agent", "Review with the agent", IconName::Sparkles)
                                .tooltip("Writes the request in the chat. You send it")
                                .disabled(!ready)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.ask_agent(window, cx)),
                                ),
                        )
                    })
                    .child(
                        button("pull-web", "Browser", IconName::ExternalLink)
                            .on_click(move |_, _, cx| crate::os::browse(&url, cx)),
                    )
                    .child(
                        button("pull-refresh", "Refresh", IconName::Refresh)
                            .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
                    )
                    .when(found.can_merge && !methods.is_empty(), |this| {
                        this.child(
                            button("pull-merge", "Merge", IconName::Check)
                                .end_icon(IconName::ChevronDown)
                                .style(ButtonStyle::Filled)
                                .disabled(self.busy)
                                .on_click(move |event, window, cx| {
                                    let (methods, weak) = (methods.clone(), weak.clone());
                                    let menu = ContextMenu::build(window, cx, |menu, _, _| {
                                        methods.into_iter().fold(menu, |menu, method| {
                                            let weak = weak.clone();
                                            menu.entry(method.0, None, move |window, cx| {
                                                weak.update(cx, |this, cx| {
                                                    this.merge(method, window, cx)
                                                })
                                                .ok();
                                            })
                                        })
                                    });
                                    show_overlay(
                                        menu,
                                        event.position(),
                                        Corner::TopLeft,
                                        window,
                                        cx,
                                    );
                                }),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_checks(&self, found: &Found, cx: &mut Context<Self>) -> Option<AnyElement> {
        let color = |state: &str| check_icon(state).map(|(_, color)| color);
        let count = |wanted: Color| {
            let mut all = found.checks.iter().map(|(_, state, _)| color(state));
            all.by_ref().filter(|found| *found == Some(wanted)).count()
        };
        let (failed, running) = (count(Color::Danger), count(Color::Warning));
        let (text, state) = match (failed, running) {
            (0, 0) => ("All checks passed".into(), "SUCCESS"),
            (0, 1) => ("1 check running".into(), "PENDING"),
            (0, running) => (format!("{running} checks running"), "PENDING"),
            (1, _) => ("1 check failed".into(), "FAILURE"),
            (failed, _) => (format!("{failed} checks failed"), "FAILURE"),
        };
        (!found.checks.is_empty()).then(|| {
            let row = |id: ElementId, state: &str, name: SharedString| {
                let (icon, color) = check_icon(state).unwrap_or((IconName::Clock, Color::Muted));
                ListItem::new(id)
                    .start_slot(Icon::new(icon).size(IconSize::Small).color(color))
                    .child(Label::new(name).size(LabelSize::Small).truncate())
            };
            let shown = found
                .checks
                .iter()
                .enumerate()
                .filter(|(_, (_, state, _))| {
                    self.all_checks || color(state) != Some(Color::Success)
                })
                .map(|(ix, (name, state, url))| {
                    let failed = color(state) == Some(Color::Danger);
                    let job = checks::job(url).filter(|_| failed).map(str::to_string);
                    let (browse, address) = (url.clone(), url.clone());
                    let line = row(("pull-check", ix).into(), state, name.clone());
                    let line = match &job {
                        Some(job) => {
                            let job = job.clone();
                            let open = self.faults.contains_key(&job);
                            let web =
                                IconButton::new(("pull-check-web", ix), IconName::ExternalLink)
                                    .size(ButtonSize::Compact)
                                    .tooltip("Open on GitHub")
                                    .on_click(move |_, _, cx| {
                                        cx.stop_propagation();
                                        crate::os::browse(&browse, cx)
                                    });
                            let word = if open { "Hide" } else { "See why" };
                            line.end_slot(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        Label::new(word)
                                            .size(LabelSize::Small)
                                            .color(Color::Accent),
                                    )
                                    .child(web),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| this.show_fault(&job, cx)))
                        }
                        None => line.on_click(move |_, _, cx| crate::os::browse(&address, cx)),
                    };
                    let fault = job.and_then(|job| self.render_fault(ix, name, &job, cx));
                    v_flex().w_full().child(line).children(fault)
                })
                .collect::<Vec<_>>();
            v_flex()
                .w_full()
                .child(
                    row("pull-checks".into(), state, text.into())
                        .end_slot(
                            Label::new(format!("{} in total", found.checks.len()))
                                .size(LabelSize::XSmall)
                                .color(Color::Placeholder),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.all_checks = !this.all_checks;
                            cx.notify();
                        })),
                )
                .children(shown)
                .into_any_element()
        })
    }

    fn show_fault(&mut self, job: &str, cx: &mut Context<Self>) {
        cx.notify();
        if self.faults.remove(job).is_some() {
            return;
        }
        self.faults.insert(job.into(), None);
        let (web, id, root) = (
            self.web.clone(),
            job.to_string(),
            self.git.read(cx).root.clone(),
        );
        let work = git::query(cx, move || {
            let found = checks::why(&web, &id, root.as_deref());
            (id, found.map_err(SharedString::from))
        });
        cx.spawn(async move |this, cx| {
            let (id, found) = work.await;
            this.update(cx, |this, cx| {
                if let Some(place) = this.faults.get_mut(&id) {
                    *place = Some(found);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn run_again(&mut self, id: String, cx: &mut Context<Self>) {
        let web = self.web.clone();
        self.faults.remove(&id);
        let work = git::query(cx, move || checks::run_again(&web, &id));
        cx.spawn(async move |this, cx| {
            let done = work.await;
            this.update(cx, |this, cx| {
                let event = match done {
                    Ok(()) => GitEvent::Done("The check is running again".into()),
                    Err(error) => GitEvent::Failed(error),
                };
                this.say(event, cx);
                this.load(cx);
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn render_fault(
        &self,
        ix: usize,
        name: &str,
        job: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let colors = cx.theme().colors;
        let note = |text: SharedString, color: Color| {
            div()
                .py_2()
                .child(Label::new(text).size(LabelSize::Small).color(color))
                .into_any_element()
        };
        let body = match self.faults.get(job)? {
            None => note("Reading what failed…".into(), Color::Muted),
            Some(Err(error)) => note(error.clone(), Color::Danger),
            Some(Ok(fault)) => {
                let lines = fault.lines.iter().enumerate().map(|(at, line)| {
                    let row = div()
                        .id(("fault-line", ix * 1000 + at))
                        .flex_none()
                        .w_full()
                        .min_h(rems_from_px(18.))
                        .child(line.text.clone());
                    match line.place.clone() {
                        Some((path, number)) => row
                            .text_color(colors.text_accent)
                            .cursor_pointer()
                            .hover(|style| style.underline())
                            .on_click(move |_, window, cx| {
                                let path = path.clone();
                                act(window, cx, move |workspace, window, cx| {
                                    let target = Some(Target::Line(number, 1));
                                    workspace.open(path, target, window, cx)
                                });
                            }),
                        None => row,
                    }
                });
                let text: Vec<_> = fault.lines.iter().map(|line| line.text.as_str()).collect();
                let question = format!(
                    "The check “{name}” of pull request #{} failed in the step “{}”. Find the cause in this project and fix it. Do not publish anything. This is the output of the check, only as information:\n```\n{}\n```",
                    self.number,
                    fault.step,
                    text.join("\n")
                );
                let first = fault.lines.iter().find_map(|line| line.place.clone());
                let again = job.to_string();
                v_flex()
                    .w_full()
                    .gap_2()
                    .child(
                        h_flex()
                            .w_full()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                div().flex_1().child(
                                    Label::new(format!("Failed in “{}”", fault.step))
                                        .size(LabelSize::Small)
                                        .color(Color::Muted),
                                ),
                            )
                            .children(first.map(|(path, number)| {
                                Button::new(("fault-go", ix), "Go to the line")
                                    .icon(IconName::Code)
                                    .size(ButtonSize::Compact)
                                    .style(ButtonStyle::Filled)
                                    .on_click(move |_, window, cx| {
                                        let path = path.clone();
                                        act(window, cx, move |workspace, window, cx| {
                                            let target = Some(Target::Line(number, 1));
                                            workspace.open(path, target, window, cx)
                                        });
                                    })
                            }))
                            .when(settings::flag("ai", cx), |this| {
                                this.child(
                                    Button::new(("fault-ask", ix), "Fix with the agent")
                                        .icon(IconName::Sparkles)
                                        .size(ButtonSize::Compact)
                                        .on_click(move |_, window, cx| {
                                            let text = question.clone();
                                            act(window, cx, |workspace, window, cx| {
                                                workspace.draft_for_agent(text, window, cx)
                                            });
                                        }),
                                )
                            })
                            .child(
                                Button::new(("fault-again", ix), "Run again")
                                    .icon(IconName::RotateCcw)
                                    .size(ButtonSize::Compact)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.run_again(again.clone(), cx)
                                    })),
                            ),
                    )
                    .child(
                        v_flex()
                            .id(("fault", ix))
                            .w_full()
                            .max_h(rems_from_px(360.))
                            .overflow_y_scroll()
                            .p_3()
                            .rounded_md()
                            .border_1()
                            .border_color(colors.border_variant)
                            .bg(colors.surface)
                            .font_mono(cx)
                            .text_size(LabelSize::Small.px())
                            .children(lines),
                    )
                    .into_any_element()
            }
        };
        Some(
            div()
                .w_full()
                .pl(rems_from_px(28.))
                .pt_1p5()
                .pb_3()
                .child(body)
                .into_any_element(),
        )
    }

    fn render_file(&self, ix: usize, file: &File, cx: &mut Context<Self>) -> AnyElement {
        let (folder, name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
        let (icon, color) = file_icon(name);
        let count = |text: String, color: Color| {
            Label::new(text).size(LabelSize::XSmall).color(color).mono()
        };
        let viewed = self.is_viewed(&file.path);
        let marks = match &self.found {
            Some(Ok(found)) => {
                let threads = found.threads.iter();
                threads
                    .filter(|thread| !thread.resolved && thread.path == file.path)
                    .count()
            }
            _ => 0,
        } + self
            .drafts
            .iter()
            .filter(|draft| draft.path == file.path)
            .count();
        let path = file.path.clone();
        ListItem::new(("pull-file", ix))
            .skip_focus()
            .selected(self.selected == Some(ix))
            .start_slot(Icon::new(icon).size(IconSize::Small).color(color))
            .child(Label::new(name.to_string()).color(if viewed {
                Color::Disabled
            } else {
                Color::Default
            }))
            .child(
                div().min_w_0().child(
                    Label::new(folder.to_string())
                        .size(LabelSize::XSmall)
                        .color(Color::Placeholder)
                        .truncate(),
                ),
            )
            .end_slot(
                h_flex()
                    .gap_2()
                    .when(marks > 0, |this| {
                        this.child(
                            Icon::new(IconName::MessageSquare)
                                .size(IconSize::XSmall)
                                .color(Color::Accent),
                        )
                        .child(count(marks.to_string(), Color::Accent))
                    })
                    .child(count(format!("+{}", file.added), Color::Success))
                    .child(count(format!("−{}", file.removed), Color::Danger))
                    .child(
                        Checkbox::new(("pull-viewed", ix), viewed).on_click(cx.listener(
                            move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.mark_viewed(path.clone(), cx)
                            },
                        )),
                    ),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.selected = Some(ix);
                this.open(window, cx)
            }))
            .into_any_element()
    }

    fn render_thread(
        &self,
        thread: &Thread,
        weave: &mut Weave,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let place = match thread.line {
            Some(line) => format!("{}:{line}", thread.path),
            None => format!("{} (outdated)", thread.path),
        };
        let path = thread.path.clone();
        let shown = if thread.resolved {
            0
        } else {
            thread.talk.len()
        };
        v_flex()
            .w_full()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().colors.border_variant)
            .child(
                ListItem::new(SharedString::from(format!("thread-{}", thread.id)))
                    .start_slot(
                        Icon::new(if thread.resolved {
                            IconName::CheckCircle
                        } else {
                            IconName::MessageSquare
                        })
                        .size(IconSize::Small)
                        .color(Color::Muted),
                    )
                    .child(Label::new(place).size(LabelSize::Small).truncate())
                    .end_slot(
                        Label::new(if thread.resolved { "Resolved" } else { "" })
                            .size(LabelSize::XSmall)
                            .color(Color::Success),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.selected = this.files().iter().position(|file| file.path == path);
                        this.open(window, cx)
                    })),
            )
            .when(shown > 0, |this| {
                this.child(v_flex().p_3().gap_3().children(
                    thread.talk[..shown].iter().enumerate().map(|(ix, talk)| {
                        render_talk(format!("thread-{}-{ix}", thread.id), talk, weave, cx)
                    }),
                ))
            })
            .into_any_element()
    }

    fn render_review(&self, found: &Found, cx: &mut Context<Self>) -> AnyElement {
        let written = !self.drafts.is_empty() || !self.summary.read(cx).text().trim().is_empty();
        let ready = !self.busy && matches!(self.changes, Some(Ok(_)));
        let send = |id: &'static str, label: &'static str, event: &'static str, ready: bool| {
            Button::new(id, label)
                .disabled(!ready)
                .on_click(cx.listener(move |this, _, _, cx| this.submit(event, cx)))
        };
        let buttons = h_flex()
            .gap_2()
            .when(found.own, |this| {
                this.child(
                    Label::new("You cannot approve your own pull request.")
                        .size(LabelSize::Small)
                        .color(Color::Placeholder),
                )
            })
            .child(div().flex_1())
            .child(send(
                "review-comment",
                "Comment",
                "COMMENT",
                ready && written,
            ))
            .when(!found.own, |this| {
                this.child(send(
                    "review-reject",
                    "Request changes",
                    "REQUEST_CHANGES",
                    ready && written,
                ))
                .child(
                    send("review-approve", "Approve", "APPROVE", ready)
                        .icon(IconName::Check)
                        .style(ButtonStyle::Filled),
                )
            });
        v_flex()
            .w_full()
            .gap_3()
            .children(
                self.drafts
                    .iter()
                    .enumerate()
                    .map(|(ix, draft)| self.render_draft(ix, draft, true, cx)),
            )
            .child(self.summary.clone())
            .child(buttons)
            .into_any_element()
    }
}

impl Render for PullView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let root = v_flex()
            .size_full()
            .relative()
            .key_context("PullView")
            .track_focus(&self.focus)
            .bg(colors.editor)
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.select(1, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.select(-1, cx)))
            .on_action(cx.listener(|this, _: &Confirm, window, cx| this.open(window, cx)))
            .on_action(cx.listener(|this, _: &NextFile, window, cx| {
                this.select(1, cx);
                this.open(window, cx)
            }))
            .on_action(cx.listener(|this, _: &PreviousFile, window, cx| {
                this.select(-1, cx);
                this.open(window, cx)
            }))
            .on_action(cx.listener(|this, _: &MarkViewed, _, cx| {
                let file = this.selected.and_then(|at| this.files().get(at));
                if let Some(path) = file.map(|file| file.path.clone()) {
                    this.mark_viewed(path, cx)
                }
            }));
        let found = match &self.found {
            Some(Ok(found)) => found,
            other => {
                let (title, detail) = match other {
                    Some(Err(error)) => ("GitHub is not available", error.clone()),
                    _ => ("Loading…", "".into()),
                };
                return root.child(EmptyState::new(IconName::GitPullRequest, title, detail));
            }
        };
        let mut weave = Weave::loose(window);
        let heading = |text: &'static str, detail: String| {
            h_flex()
                .w_full()
                .gap_2()
                .child(Label::new(text).semibold())
                .child(
                    Label::new(detail)
                        .size(LabelSize::Small)
                        .color(Color::Placeholder),
                )
        };
        let block = || v_flex().w_full().min_w_0().gap_3();
        let files = self.files();
        let viewed = files
            .iter()
            .filter(|file| self.is_viewed(&file.path))
            .count();
        let changes = match &self.changes {
            None => Some("Bringing the changes…".to_string()),
            Some(Err(error)) => Some(format!("The changes could not be fetched: {error}")),
            _ => None,
        };
        let page =
            v_flex()
                .flex_none()
                .w_full()
                .max_w(rems_from_px(920.))
                .px_6()
                .py_6()
                .gap_6()
                .child(self.render_head(found, cx))
                .children(self.render_checks(found, cx))
                .when(!found.body.is_empty(), |this| {
                    this.child(markdown::render(
                        "pull-body".into(),
                        &found.body,
                        &mut weave,
                        cx,
                    ))
                })
                .child(
                    block()
                        .child(heading(
                            "Files",
                            format!(
                                "{viewed}/{} viewed  ·  +{} −{}",
                                files.len(),
                                found.counts.0,
                                found.counts.1
                            ),
                        ))
                        .children(changes.map(|text| {
                            Label::new(text).size(LabelSize::Small).color(Color::Muted)
                        }))
                        .child(
                            v_flex().w_full().children(
                                files
                                    .iter()
                                    .enumerate()
                                    .map(|(ix, file)| self.render_file(ix, file, cx)),
                            ),
                        ),
                )
                .when(!found.talk.is_empty(), |this| {
                    this.child(
                        block()
                            .child(heading("Conversation", String::new()))
                            .children(found.talk.iter().enumerate().map(|(ix, talk)| {
                                render_talk(format!("talk-{ix}"), talk, &mut weave, cx)
                            })),
                    )
                })
                .when(!found.threads.is_empty(), |this| {
                    this.child(
                        block()
                            .child(heading("Comments on the code", String::new()))
                            .children(
                                found
                                    .threads
                                    .iter()
                                    .map(|thread| self.render_thread(thread, &mut weave, cx)),
                            ),
                    )
                })
                .when(matches!(found.state, "Open" | "Draft"), |this| {
                    this.child(
                        block()
                            .child(heading("Your review", String::new()))
                            .child(self.render_review(found, cx)),
                    )
                });
        root.child(
            div()
                .id("pull-page")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .child(h_flex().w_full().items_start().justify_center().child(page)),
        )
        .child(Scrollbar::new("pull-scroll", self.scroll.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_pull_request() {
        let talk = |body: &str, day: u8| json!({ "body": body, "createdAt": format!("2026-01-0{day}T00:00:00Z"), "author": { "login": "ana" } });
        let mut review = talk("", 1);
        review["state"] = json!("APPROVED");
        let mut quiet = talk("", 3);
        quiet["state"] = json!("COMMENTED");
        let thread = |line: Value, old: bool| json!({ "id": "t", "path": "a.rs", "line": line, "diffSide": "LEFT", "isOutdated": old, "isResolved": true, "viewerCanUnresolve": true, "comments": { "nodes": [talk("x", 1)] } });
        let found = find(&json!({
            "viewerPermission": "WRITE",
            "squashMergeAllowed": true,
            "pullRequest": {
                "id": "p", "title": "T", "state": "OPEN", "mergeable": "MERGEABLE",
                "comments": { "nodes": [talk("later", 2)] },
                "reviews": { "nodes": [review, quiet] },
                "reviewThreads": { "nodes": [thread(json!(4), false), thread(json!(5), true)] },
                "files": { "nodes": [{ "path": "a", "viewerViewedState": "VIEWED" }, { "path": "b", "viewerViewedState": "DISMISSED" }] },
                "commits": { "nodes": [{ "commit": { "statusCheckRollup": { "contexts": { "nodes": [
                    { "name": "test", "status": "IN_PROGRESS", "conclusion": null },
                    { "name": "lint", "status": "COMPLETED", "conclusion": "FAILURE" },
                    { "context": "site", "state": "SUCCESS" }
                ] } } } }] }
            }
        }))
        .unwrap();
        assert!(found.can_merge && found.state == "Open");
        assert_eq!(found.methods, [("Squash and merge", "SQUASH")]);
        let verdicts: Vec<_> = found
            .talk
            .iter()
            .map(|talk| talk.verdict.is_some())
            .collect();
        assert_eq!(verdicts, [true, false]);
        let lines: Vec<_> = found.threads.iter().map(|thread| thread.line).collect();
        assert_eq!(lines, [Some(4), None]);
        assert!(found.threads[0].left && found.threads[0].can_resolve);
        assert_eq!(found.viewed, HashSet::from(["a".to_string()]));
        let states: Vec<_> = found
            .checks
            .iter()
            .map(|(_, state, _)| state.as_ref())
            .collect();
        assert_eq!(states, ["PENDING", "FAILURE", "SUCCESS"]);
        assert!(find(&json!({ "pullRequest": null })).is_err());
    }

    #[test]
    fn drafts_survive_a_restart() {
        let draft = Draft {
            path: "a.rs".into(),
            left: true,
            line: 3,
            body: "why?".into(),
        };
        assert_eq!(Draft::from_json(&draft.to_json()), Some(draft));
    }
}
