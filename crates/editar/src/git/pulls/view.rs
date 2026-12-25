use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    path::Path,
};

use gpui::{
    FocusHandle, Focusable, ListAlignment, ListState, ScrollHandle, ScrollStrategy, Subscription,
    UniformListScrollHandle, list, uniform_list,
};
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
    id title body url state isDraft createdAt mergeable viewerDidAuthor
    baseRefName headRefName baseRefOid headRefOid additions deletions author { login }
    LISTS
    commits(last: 1) { nodes { commit { statusCheckRollup { contexts(first: 100) { nodes { ... on CheckRun { name status conclusion detailsUrl } ... on StatusContext { context state targetUrl } } } } } } }
  } } }";
const MORE: &str = "query($owner: String!, $name: String!, $number: Int!, $after: String) { repository(owner: $owner, name: $name) { pullRequest(number: $number) { LISTS } } }";
const DECISION: &str = "query($owner: String!, $name: String!, $number: Int!) { repository(owner: $owner, name: $name) { pullRequest(number: $number) { reviewDecision } } }";
const FILES: (&str, &str) = ("files", "path viewerViewedState");
const LISTS: [(&str, &str); 3] = [
    ("comments", "body createdAt author { login }"),
    ("reviews", "body createdAt state author { login }"),
    (
        "reviewThreads",
        "id path line diffSide isResolved isOutdated viewerCanReply viewerCanResolve viewerCanUnresolve comments(first: 50) { nodes { body createdAt author { login } } }",
    ),
];
const TRIES: usize = 4;
const ROUND: usize = 4;

fn page((key, fields): (&str, &str), after: &str) -> String {
    format!(
        "{key}(first: 100{after}) {{ pageInfo {{ hasNextPage endCursor }} nodes {{ {fields} }} }}"
    )
}

fn goes_on(list: &Value) -> bool {
    list["pageInfo"]["hasNextPage"] == json!(true)
}

fn rest(web: &str, number: u64, wanted: (&str, &str), list: &mut Value, pages: usize) -> bool {
    let (owner, name) = owner_and_name(web);
    let query = MORE.replace("LISTS", &page(wanted, ", after: $after"));
    for _ in 0..pages {
        if !goes_on(list) {
            break;
        }
        let variables = json!({ "owner": owner, "name": name, "number": number, "after": list["pageInfo"]["endCursor"] });
        let next = (0..TRIES).find_map(|_| {
            let mut found = ask(web, &query, variables.clone()).ok()?;
            let page = found["repository"]["pullRequest"][wanted.0].take();
            page["nodes"].is_array().then_some(page)
        });
        let Some(mut next) = next else {
            return false;
        };
        if let (Some(all), Some(more)) =
            (list["nodes"].as_array_mut(), next["nodes"].as_array_mut())
        {
            all.append(more);
        }
        list["pageInfo"] = next["pageInfo"].take();
    }
    true
}

fn more(web: &str, number: u64, repository: &mut Value) -> bool {
    std::thread::scope(|scope| {
        let pull = repository["pullRequest"].as_object_mut();
        let lists: Vec<_> = pull
            .into_iter()
            .flatten()
            .filter_map(|(key, list)| {
                let wanted = LISTS.into_iter().find(|(name, _)| name == key)?;
                Some(scope.spawn(move || rest(web, number, wanted, list, ROUND)))
            })
            .collect();
        lists.into_iter().all(|list| list.join().unwrap_or(false))
    })
}

fn is_partial(repository: &Value) -> bool {
    let mut lists = LISTS.iter();
    lists.any(|(key, _)| goes_on(&repository["pullRequest"][*key]))
}

fn seen(web: &str, number: u64) -> HashSet<String> {
    let mut list = json!({ "nodes": [], "pageInfo": { "hasNextPage": true, "endCursor": null } });
    rest(web, number, FILES, &mut list, usize::MAX);
    nodes(&list)
        .filter(|file| file["viewerViewedState"] == json!("VIEWED"))
        .filter_map(|file| file["path"].as_str().map(str::to_string))
        .collect()
}

pub struct Talk {
    author: SharedString,
    time: i64,
    verdict: Option<(&'static str, Color)>,
    body: Vec<Segment>,
}

fn talk(node: &Value, web: &str) -> Talk {
    Talk {
        author: login(&node["author"]),
        time: epoch(node["createdAt"].as_str().unwrap_or_default()),
        verdict: match node["state"].as_str() {
            Some("APPROVED") => Some(("approved", Color::Success)),
            Some("CHANGES_REQUESTED") => Some(("requested changes", Color::Danger)),
            Some("DISMISSED") => Some(("review dismissed", Color::Muted)),
            _ => None,
        },
        body: prose(&node["body"], web),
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
    own: bool,
    can_merge: bool,
    methods: Vec<(&'static str, &'static str)>,
    checks: Vec<(SharedString, SharedString, String)>,
    body: Vec<Segment>,
    talk: Vec<Talk>,
    threads: Vec<Thread>,
    partial: bool,
}

fn find(repository: &Value) -> Result<Found, String> {
    let pull = &repository["pullRequest"];
    let id = pull["id"]
        .as_str()
        .ok_or("This pull request was not found")?;
    let yes = |value: &Value| *value == json!(true);
    let web = pull["url"].as_str().unwrap_or_default();
    let web = web.split("/pull/").next().unwrap_or_default();
    let open = pull["state"] == json!("OPEN");
    let mut talks: Vec<_> = nodes(&pull["comments"])
        .chain(nodes(&pull["reviews"]))
        .map(|node| talk(node, web))
        .filter(|talk| talk.verdict.is_some() || !talk.body.is_empty())
        .collect();
    talks.sort_by_key(|talk| talk.time);
    let rollup = &pull["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["contexts"];
    Ok(Found {
        partial: is_partial(repository),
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
        body: prose(&pull["body"], web),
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
                    talk: nodes(&thread["comments"])
                        .map(|node| talk(node, web))
                        .collect(),
                }
            })
            .collect(),
    })
}

struct Commit {
    hash: String,
    author: SharedString,
    time: i64,
    subject: SharedString,
}

struct Changes {
    from: String,
    to: String,
    files: Vec<File>,
    counted: bool,
    commits: Vec<Commit>,
}

fn differ(root: &Path, what: &str, from: &str, to: &str) -> Result<String, String> {
    git::run(root, &["diff", what, "-z", "-M", from, to, "--"])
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
    let log = git::run(
        root,
        &[
            "log",
            "--format=%H%x1f%an%x1f%at%x1f%s",
            &format!("{from}..{head}"),
        ],
    );
    Ok(Changes {
        files: parse(&differ(root, "--name-status", &from, &head)?, "", ""),
        counted: false,
        commits: log
            .unwrap_or_default()
            .lines()
            .filter_map(|line| {
                let mut fields = line.splitn(4, '\u{1f}');
                Some(Commit {
                    hash: fields.next()?.into(),
                    author: fields.next()?.to_string().into(),
                    time: fields.next()?.parse().ok()?,
                    subject: fields.next()?.to_string().into(),
                })
            })
            .collect(),
        from,
        to: head,
    })
}

fn sides(file: &File, from: &str, to: &str) -> (Side, Side) {
    let side = |absent: char, commit: &str, path: &str| {
        if file.status == absent {
            Side::Empty
        } else {
            Side::Object(format!("{commit}:{path}"))
        }
    };
    (side('A', from, &file.old), side('D', to, &file.path))
}

fn render_author(talk: &Talk, cx: &mut App) -> Div {
    let small = |text: String, color: Color| Label::new(text).size(LabelSize::Small).color(color);
    h_flex()
        .gap_2()
        .child(face(&talk.author, 20., cx))
        .child(
            Label::new(talk.author.clone())
                .size(LabelSize::Small)
                .semibold(),
        )
        .children(talk.verdict.map(|(text, color)| small(text.into(), color)))
        .child(small(git::ago(talk.time), Color::Placeholder))
}

pub fn render_talk(id: String, talk: &Talk, weave: &mut Weave, cx: &mut App) -> AnyElement {
    column()
        .gap_1p5()
        .child(render_author(talk, cx))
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

#[derive(Clone, Copy)]
enum Part {
    Checks,
    Body(usize),
    Talk(usize, usize),
    Heading,
    Thread(usize),
}

pub struct PullView {
    pub git: Entity<Git>,
    web: String,
    pub number: u64,
    found: Option<Result<Found, SharedString>>,
    changes: Option<Result<Changes, SharedString>>,
    pub drafts: Vec<Draft>,
    decision: SharedString,
    viewed: HashSet<String>,
    marked: HashMap<String, bool>,
    viewed_count: usize,
    turn: usize,
    tab: usize,
    parts: Vec<Part>,
    talk: ListState,
    filter: Entity<TextInput>,
    shown: Vec<usize>,
    commit: usize,
    opened: Option<(usize, Option<Vec<File>>)>,
    lists: [UniformListScrollHandle; 2],
    summary: Entity<TextInput>,
    selected: Option<usize>,
    all_checks: bool,
    faults: HashMap<String, Option<Result<Fault, SharedString>>>,
    pub busy: bool,
    scroll: ScrollHandle,
    focus: FocusHandle,
    _subscriptions: [Subscription; 2],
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
        let filter = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("Filter files")
                .icon(IconName::Search)
                .compact()
        });
        let mut this = Self {
            git,
            web,
            number,
            found: None,
            changes: None,
            drafts: Vec::new(),
            _subscriptions: [
                cx.subscribe(&summary, |_, _, _, cx| cx.notify()),
                cx.subscribe(&filter, |this, _, _, cx| this.lay_out(cx)),
            ],
            decision: "".into(),
            viewed: HashSet::new(),
            marked: HashMap::new(),
            viewed_count: 0,
            turn: 0,
            tab: 0,
            parts: Vec::new(),
            talk: ListState::new(0, ListAlignment::Top, px(400.)),
            filter,
            shown: Vec::new(),
            commit: 0,
            opened: None,
            lists: [
                UniformListScrollHandle::new(),
                UniformListScrollHandle::new(),
            ],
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
        this.load_viewed(cx);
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
        self.turn += 1;
        let (web, number, turn) = (self.web.clone(), self.number, self.turn);
        let known = matches!(self.found, Some(Ok(_)));
        cx.spawn(async move |this, cx| {
            let place = web.clone();
            let answer = cx.background_spawn(async move {
                let (owner, name) = owner_and_name(&place);
                let variables = json!({ "owner": owner, "name": name, "number": number });
                let lists = LISTS.map(|list| page(list, "")).join("\n");
                let mut found = ask(&place, &FIND.replace("LISTS", &lists), variables)?;
                let repository = found["repository"].take();
                Ok::<_, String>((find(&repository)?, repository))
            });
            let (mut found, mut repository) = match answer.await {
                Ok((found, repository)) => (Ok(found), repository),
                Err(error) => (Err(error), Value::Null),
            };
            loop {
                let partial = found.as_ref().is_ok_and(|found| found.partial);
                if !(partial && known) {
                    let stay = this.update(cx, |this, cx| this.arrive(turn, found, cx));
                    if !partial || !stay.unwrap_or(false) {
                        return;
                    }
                }
                let web = web.clone();
                let work = cx.background_spawn(async move {
                    let fine = more(&web, number, &mut repository);
                    (find(&repository), repository, fine)
                });
                let fine;
                (found, repository, fine) = work.await;
                if !fine {
                    this.update(cx, |this, cx| this.arrive(turn, found, cx))
                        .ok();
                    return;
                }
            }
        })
        .detach();
        let (web, number) = (self.web.clone(), self.number);
        let work = git::query(cx, move || {
            let (owner, name) = owner_and_name(&web);
            let variables = json!({ "owner": owner, "name": name, "number": number });
            ask(&web, DECISION, variables)
        });
        cx.spawn(async move |this, cx| {
            if let Ok(found) = work.await {
                this.update(cx, |this, cx| {
                    this.decision = text(&found["repository"]["pullRequest"]["reviewDecision"]);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn arrive(
        &mut self,
        turn: usize,
        found: Result<Found, String>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.turn != turn {
            return false;
        }
        let mut at = self.talk.logical_scroll_top();
        let reading = match (&self.found, self.parts.get(at.item_ix)) {
            (Some(Ok(found)), Some(Part::Talk(ix, piece))) => {
                let talk = found.talk.get(*ix);
                talk.map(|talk| (talk.time, talk.author.clone(), *piece))
            }
            _ => None,
        };
        match found {
            Err(error) if matches!(self.found, Some(Ok(_))) => {
                self.say(GitEvent::Failed(error), cx)
            }
            found => self.found = Some(found.map_err(Into::into)),
        }
        if let Some(Ok(found)) = &self.found {
            let mut parts = Vec::new();
            parts.extend((!found.checks.is_empty()).then_some(Part::Checks));
            parts.extend((0..found.body.len()).map(Part::Body));
            for (ix, talk) in found.talk.iter().enumerate() {
                parts.extend((0..talk.body.len().max(1)).map(|piece| Part::Talk(ix, piece)));
            }
            parts.extend((!found.threads.is_empty()).then_some(Part::Heading));
            parts.extend((0..found.threads.len()).map(Part::Thread));
            if let Some((time, author, piece)) = reading
                && let Some(ix) = parts.iter().position(|part| {
                    matches!(part, Part::Talk(ix, at) if *at == piece && found.talk[*ix].time == time && found.talk[*ix].author == author)
                })
            {
                at.item_ix = ix;
            }
            self.talk.reset(parts.len());
            self.talk.scroll_to(at);
            self.parts = parts;
        }
        self.load_changes(cx);
        cx.notify();
        true
    }

    fn load_viewed(&mut self, cx: &mut Context<Self>) {
        let (web, number) = (self.web.clone(), self.number);
        let work = git::query(cx, move || seen(&web, number));
        cx.spawn(async move |this, cx| {
            let viewed = work.await;
            this.update(cx, |this, cx| {
                this.viewed = viewed;
                this.lay_out(cx);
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
        let place = root.clone();
        let work = git::query(cx, move || changes(&place, commits));
        cx.spawn(async move |this, cx| {
            let changes = work.await;
            let ends = changes
                .as_ref()
                .ok()
                .map(|changes| (changes.from.clone(), changes.to.clone()));
            this.update(cx, |this, cx| {
                this.changes = Some(changes.map_err(Into::into));
                this.opened = None;
                this.lay_out(cx);
            })
            .ok();
            let Some((from, to)) = ends else {
                return;
            };
            let head = to.clone();
            let work = cx.background_spawn(async move {
                differ(&root, "--numstat", &from, &to).map(|text| git::parse_numstat(&text))
            });
            let Ok(counts) = work.await else {
                return;
            };
            this.update(cx, |this, cx| {
                if let Some(Ok(changes)) = &mut this.changes
                    && changes.to == head
                {
                    for file in &mut changes.files {
                        (file.added, file.removed) =
                            counts.get(&file.path).copied().unwrap_or_default();
                    }
                    changes.counted = true;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn lay_out(&mut self, cx: &mut Context<Self>) {
        let query = self.filter.read(cx).text().trim().to_lowercase();
        let files = self.files().iter().enumerate();
        let shown = files
            .filter(|(_, file)| query.is_empty() || file.path.to_lowercase().contains(&query))
            .map(|(ix, _)| ix)
            .collect();
        self.shown = shown;
        self.recount();
        cx.notify();
    }

    fn recount(&mut self) {
        let files = self.files().iter();
        self.viewed_count = files.filter(|file| self.is_viewed(&file.path)).count();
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
        let Some(last) = self.shown.len().checked_sub(1) else {
            return;
        };
        let at = self
            .selected
            .map(|at| self.shown.partition_point(|ix| *ix < at));
        let next = at.map_or(0, |at| at.saturating_add_signed(by).min(last));
        self.selected = Some(self.shown[next]);
        self.lists[1].scroll_to_item(next, ScrollStrategy::Center);
        cx.notify();
    }

    fn walk(&mut self, by: isize, cx: &mut Context<Self>) {
        match self.tab {
            0 => self.talk.scroll_by(px(80.) * by as f32),
            1 => {
                let last = self.commit_rows().saturating_sub(1);
                self.commit = self.commit.saturating_add_signed(by).min(last);
                self.lists[0].scroll_to_item(self.commit, ScrollStrategy::Center);
            }
            2 => self.select(by, cx),
            _ => {}
        }
        cx.notify();
    }

    fn commit_rows(&self) -> usize {
        let opened = self.opened.as_ref().and_then(|(_, files)| files.as_ref());
        self.commits().len() + opened.map_or(0, Vec::len)
    }

    fn commits(&self) -> &[Commit] {
        match &self.changes {
            Some(Ok(changes)) => &changes.commits,
            _ => &[],
        }
    }

    fn at_row(&self, row: usize) -> (usize, Option<usize>) {
        match &self.opened {
            Some((at, Some(files))) if row > *at && row <= at + files.len() => {
                (*at, Some(row - at - 1))
            }
            Some((at, Some(files))) if row > *at => (row - files.len(), None),
            _ => (row, None),
        }
    }

    fn enter(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (at, file) = self.at_row(row);
        let (Some(commit), Some(root)) = (self.commits().get(at), self.git.read(cx).root.clone())
        else {
            return;
        };
        let hash = commit.hash.clone();
        if let Some(ix) = file {
            let files = self.opened.as_ref().and_then(|(_, files)| files.as_ref());
            if let Some(file) = files.and_then(|files| files.get(ix)) {
                let (left, right) = sides(file, &format!("{hash}^"), &hash);
                let path = root.join(&file.path);
                act(window, cx, move |workspace, window, cx| {
                    workspace.open_diff(path, &hash[..8], left, right, window, cx)
                });
            }
            return;
        }
        self.commit = at;
        cx.notify();
        if self.opened.take().is_some_and(|(open, _)| open == at) {
            return;
        }
        self.opened = Some((at, None));
        let work = git::query(cx, move || {
            let from = format!("{hash}^");
            let diff = |what: &str| differ(&root, what, &from, &hash);
            Ok::<_, String>(parse(&diff("--name-status")?, &diff("--numstat")?, ""))
        });
        cx.spawn(async move |this, cx| {
            let files = work.await;
            this.update(cx, |this, cx| {
                match files {
                    Ok(files) => {
                        if let Some(opened) = this.opened.as_mut().filter(|(open, _)| *open == at) {
                            opened.1 = Some(files);
                        }
                    }
                    Err(error) => this.say(GitEvent::Failed(error), cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.tab {
            1 => self.enter(self.commit, window, cx),
            2 => self.open(window, cx),
            _ => {}
        }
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
        let (left, right) = sides(file, &changes.from, &changes.to);
        let (path, pull, name) = (root.join(&file.path), cx.entity(), file.path.clone());
        act(window, cx, move |workspace, window, cx| {
            workspace.open_review(path, left, right, (pull, name), window, cx)
        });
    }

    pub fn is_viewed(&self, path: &str) -> bool {
        let marked = self.marked.get(path).copied();
        marked.unwrap_or_else(|| self.viewed.contains(path))
    }

    pub fn mark_viewed(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(Ok(found)) = &self.found else {
            return;
        };
        let viewed = !self.is_viewed(&path);
        let (web, input) = (
            self.web.clone(),
            json!({ "pullRequestId": found.id, "path": path }),
        );
        self.marked.insert(path.clone(), viewed);
        self.recount();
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
                    this.marked.remove(&path);
                    this.lay_out(cx);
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
        let decision = match self.decision.as_ref() {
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
                        button("pull-refresh", "Refresh", IconName::Refresh).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.marked.clear();
                                this.load(cx);
                                this.load_viewed(cx);
                            },
                        )),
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
        let counted = matches!(&self.changes, Some(Ok(changes)) if changes.counted);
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
                    .when(counted, |this| {
                        this.child(count(format!("+{}", file.added), Color::Success))
                            .child(count(format!("−{}", file.removed), Color::Danger))
                    })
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

    fn render_part(&self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (Some(Ok(found)), Some(part)) = (&self.found, self.parts.get(ix).copied()) else {
            return div().into_any_element();
        };
        let mut weave = Weave::loose(window);
        let body = match part {
            Part::Checks => self.render_checks(found, cx),
            Part::Body(at) => Some(
                markdown::render(
                    format!("body-{at}").into(),
                    &found.body[at..=at],
                    &mut weave,
                    cx,
                )
                .into_any_element(),
            ),
            Part::Talk(at, piece) => {
                let talk = &found.talk[at];
                let text = talk.body.get(piece..=piece).map(|body| {
                    let id = format!("talk-{at}-{piece}");
                    markdown::render(id.into(), body, &mut weave, cx).pl(rems_from_px(28.))
                });
                Some(
                    column()
                        .gap_1p5()
                        .when(piece == 0, |this| {
                            this.pt_3().child(render_author(talk, cx))
                        })
                        .children(text)
                        .into_any_element(),
                )
            }
            Part::Heading => Some(
                Label::new("Comments on the code")
                    .semibold()
                    .into_any_element(),
            ),
            Part::Thread(at) => Some(self.render_thread(&found.threads[at], &mut weave, cx)),
        };
        let later = matches!(part, Part::Body(1..) | Part::Talk(_, 1..));
        let last = matches!(part, Part::Body(_) | Part::Talk(..));
        let around = column()
            .when(!later, |this| this.pt_1())
            .when(!last, |this| this.pb_1());
        centered(around.children(body)).into_any_element()
    }

    fn render_commit(&self, row: usize, cx: &mut Context<Self>) -> Div {
        let small =
            |text: String, color: Color| Label::new(text).size(LabelSize::XSmall).color(color);
        let (at, file) = self.at_row(row);
        let item = ListItem::new(("pull-commit", row))
            .skip_focus()
            .selected(self.commit == row);
        let opened = self.opened.as_ref().filter(|(open, _)| *open == at);
        let files = opened.and_then(|(_, files)| files.as_ref());
        let item = match (file.and_then(|ix| files?.get(ix)), self.commits().get(at)) {
            (Some(file), _) => item
                .start_slot(div().w(rems_from_px(24.)))
                .child(
                    Label::new(file.path.clone())
                        .size(LabelSize::Small)
                        .truncate(),
                )
                .end_slot(
                    h_flex()
                        .gap_2()
                        .child(small(format!("+{}", file.added), Color::Success).mono())
                        .child(small(format!("−{}", file.removed), Color::Danger).mono()),
                ),
            (_, Some(commit)) => item
                .start_slot(small(commit.hash[..8].to_string(), Color::Accent).mono())
                .child(Label::new(commit.subject.clone()).truncate())
                .end_slot(
                    h_flex()
                        .gap_2()
                        .child(small(commit.author.to_string(), Color::Muted))
                        .child(small(git::ago(commit.time), Color::Placeholder)),
                ),
            _ => item,
        };
        centered(item.on_click(cx.listener(move |this, _, window, cx| {
            this.commit = row;
            this.enter(row, window, cx)
        })))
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let root = v_flex()
            .size_full()
            .relative()
            .key_context("PullView")
            .track_focus(&self.focus)
            .bg(colors.editor)
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.walk(1, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.walk(-1, cx)))
            .on_action(cx.listener(|this, _: &Confirm, window, cx| this.confirm(window, cx)))
            .on_action(cx.listener(|this, _: &crate::editor::Find, window, cx| {
                this.tab = 2;
                this.filter.read(cx).focus(window);
                cx.notify();
            }))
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
        let open = matches!(found.state, "Open" | "Draft");
        let talks = found.talk.len() + found.threads.len();
        let mut tabs = vec![
            format!(
                "Conversation  {talks}{}",
                if found.partial { "+" } else { "" }
            ),
            format!("Commits  {}", self.commits().len()),
            format!("Files  {}", self.files().len()),
        ];
        tabs.extend(open.then(|| match self.drafts.len() {
            0 => "Your review".into(),
            drafts => format!("Your review  {drafts}"),
        }));
        self.tab = self.tab.min(tabs.len() - 1);
        let control = tabs
            .into_iter()
            .fold(SegmentedControl::new("pull-tab"), |control, label| {
                control.option(label, None)
            })
            .selected(self.tab)
            .on_select(cx.processor(|this, ix: usize, window, cx| {
                this.tab = ix;
                window.focus(&this.focus);
                cx.notify();
            }));
        let small = |text: String| {
            Label::new(text)
                .size(LabelSize::Small)
                .color(Color::Placeholder)
        };
        let top = column()
            .pt_6()
            .pb_3()
            .gap_4()
            .child(self.render_head(found, cx))
            .child(
                h_flex()
                    .w_full()
                    .gap_3()
                    .child(h_flex().flex_none().child(control))
                    .when(self.tab == 2, |this| {
                        this.child(div().flex_1().min_w_0().child(self.filter.clone()))
                            .child(small(format!("{} viewed", self.viewed_count)))
                    })
                    .when(self.tab != 2, |this| this.child(div().flex_1()))
                    .child(small(format!("+{} −{}", found.counts.0, found.counts.1))),
            );
        let wait = match &self.changes {
            None => Some(("Bringing the changes…", "".into())),
            Some(Err(error)) => Some(("The changes could not be fetched", error.clone())),
            _ => None,
        };
        let empty = |title: &'static str, detail: SharedString| {
            EmptyState::new(IconName::GitPullRequest, title, detail).into_any_element()
        };
        let body = match (self.tab, wait) {
            (0, _) if self.parts.is_empty() => empty("No comments yet", "".into()),
            (0, _) => list(
                self.talk.clone(),
                cx.processor(|this, ix: usize, window, cx| this.render_part(ix, window, cx)),
            )
            .size_full()
            .into_any_element(),
            (1 | 2, Some((title, detail))) => empty(title, detail),
            (1, _) => uniform_list(
                "pull-commits",
                self.commit_rows(),
                cx.processor(|this, range: Range<usize>, _, cx| {
                    range.map(|row| this.render_commit(row, cx)).collect()
                }),
            )
            .track_scroll(self.lists[0].clone())
            .size_full()
            .into_any_element(),
            (2, _) => uniform_list(
                "pull-files",
                self.shown.len(),
                cx.processor(|this, range: Range<usize>, _, cx| {
                    let rows = this.shown[range].to_vec();
                    rows.into_iter()
                        .map(|ix| centered(this.render_file(ix, &this.files()[ix], cx)))
                        .collect()
                }),
            )
            .track_scroll(self.lists[1].clone())
            .size_full()
            .into_any_element(),
            _ => div()
                .id("pull-page")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .child(centered(self.render_review(found, cx)).pb_6())
                .into_any_element(),
        };
        let bar = |list: &UniformListScrollHandle| list.0.borrow().base_handle.clone();
        let bar = match self.tab {
            0 => Scrollbar::new("pull-talk-bar", self.talk.clone()),
            1 => Scrollbar::new("pull-commits-bar", bar(&self.lists[0])),
            2 => Scrollbar::new("pull-files-bar", bar(&self.lists[1])),
            _ => Scrollbar::new("pull-scroll", self.scroll.clone()),
        };
        root.child(centered(top).flex_none()).child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(body)
                .child(bar),
        )
    }
}

fn column() -> Div {
    v_flex().w_full().min_w_0()
}

fn centered(body: impl IntoElement) -> Div {
    h_flex().w_full().justify_center().child(
        div()
            .w_full()
            .min_w_0()
            .max_w(rems_from_px(920.))
            .px_6()
            .child(body),
    )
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
