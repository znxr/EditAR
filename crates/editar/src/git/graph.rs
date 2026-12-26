use std::{collections::HashSet, ops::Range, path::PathBuf, rc::Rc};

use gpui::{
    Bounds, ClipboardItem, DragMoveEvent, FocusHandle, Focusable, PathBuilder, PromptLevel,
    ScrollStrategy, Subscription, UniformListScrollHandle, WeakEntity, canvas, fill, point, size,
    uniform_list,
};
use serde_json::json;
use ui::{
    EmptyState, ListItem, ResizeHandle, WithBar, deploy_context_menu,
    menu::{Cancel, SelectNext, SelectPrevious},
    prelude::*,
};

use crate::{
    avatar::avatar,
    explorer::file_icon,
    git::config::GitSettings,
    git::diff::{DiffView, Side},
    git::{self, Commit, Git, GitEvent},
    settings,
    settings::view::Section,
    viewer::log_view::rise,
    workspace::act,
};

const LANE: f32 = 14.;
const MAX_LANES: usize = 18;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lanes {
    node: usize,
    pass: Vec<usize>,
    join: Vec<usize>,
    fork: Vec<usize>,
}

impl Lanes {
    fn width(&self) -> usize {
        self.pass
            .iter()
            .chain(&self.join)
            .chain(&self.fork)
            .copied()
            .max()
            .unwrap_or(0)
            .max(self.node)
            + 1
    }
}

pub fn lay_out(commits: &[Commit]) -> Vec<Lanes> {
    let mut lanes: Vec<Option<SharedString>> = Vec::new();
    commits
        .iter()
        .map(|commit| {
            let free = |lanes: &mut Vec<Option<SharedString>>| {
                lanes.iter().position(Option::is_none).unwrap_or_else(|| {
                    lanes.push(None);
                    lanes.len() - 1
                })
            };
            let join: Vec<usize> = (0..lanes.len())
                .filter(|ix| lanes[*ix].as_ref() == Some(&commit.hash))
                .collect();
            let node = join.first().copied().unwrap_or_else(|| free(&mut lanes));
            for ix in &join {
                lanes[*ix] = None;
            }
            let pass = (0..lanes.len()).filter(|ix| lanes[*ix].is_some()).collect();
            let mut fork = Vec::new();
            for (ix, parent) in commit.parents.iter().enumerate() {
                let known = lanes.iter().position(|lane| lane.as_ref() == Some(parent));
                let lane = match known {
                    Some(lane) if ix > 0 => lane,
                    _ if ix == 0 => node,
                    _ => free(&mut lanes),
                };
                lanes[lane] = Some(parent.clone());
                if !fork.contains(&lane) {
                    fork.push(lane);
                }
            }
            while lanes.last().is_some_and(Option::is_none) {
                lanes.pop();
            }
            Lanes {
                node,
                pass,
                join,
                fork,
            }
        })
        .collect()
}

type File = (char, String, Option<String>);

struct Details {
    message: SharedString,
    files: Vec<File>,
    stats: std::collections::HashMap<String, (usize, usize)>,
    branches: Vec<String>,
}

#[derive(Clone, PartialEq)]
enum Scope {
    All,
    Current,
    Branch(String),
}

#[derive(Clone, Copy, PartialEq)]
enum Merges {
    Any,
    Without,
    Only,
}

const PERIODS: [(&str, i64); 5] = [
    ("Last 24 hours", 1),
    ("Last week", 7),
    ("Last month", 31),
    ("Last 3 months", 92),
    ("Last year", 366),
];

#[derive(Default)]
struct Place {
    branches: Vec<String>,
    base: Option<String>,
    behind: usize,
    own: HashSet<SharedString>,
    email: String,
}

fn survey(root: &std::path::Path, current: &str) -> Place {
    let lines = |args: &[&str]| -> Vec<String> {
        git::run(root, args)
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .filter(|line| !line.is_empty())
            .collect()
    };
    let branches: Vec<String> = lines(&[
        "for-each-ref",
        "--sort=-committerdate",
        "--format=%(refname:short)",
        "refs/heads",
        "refs/remotes",
    ])
    .into_iter()
    .filter(|name| name.contains('/') || name != "origin")
    .filter(|name| !name.ends_with("/HEAD"))
    .collect();
    let main = ["develop", "dev", "main", "master", "trunk"];
    let is_main = main.contains(&current);
    let candidates = branches.iter().filter(|name| {
        let short = name.strip_prefix("origin/").unwrap_or(name);
        if is_main {
            short == current && name.as_str() != current
        } else {
            main.contains(&short)
        }
    });
    let best = candidates
        .filter_map(|name| {
            let counts = git::run(
                root,
                &[
                    "rev-list",
                    "--left-right",
                    "--count",
                    &format!("{name}...HEAD"),
                ],
            )
            .ok()?;
            let (behind, ahead) = counts.trim().split_once('\t')?;
            Some((
                ahead.parse::<usize>().ok()?,
                behind.parse::<usize>().ok()?,
                name.clone(),
            ))
        })
        .min();
    let own = best
        .as_ref()
        .map(|(_, _, name)| lines(&["rev-list", "--max-count=5000", &format!("{name}..HEAD")]))
        .unwrap_or_default();
    Place {
        behind: best.as_ref().map_or(0, |best| best.1),
        base: best.map(|best| best.2),
        own: own.into_iter().map(Into::into).collect(),
        email: git::run(root, &["config", "user.email"])
            .unwrap_or_default()
            .trim()
            .to_string(),
        branches,
    }
}
#[derive(Clone, Copy)]
struct Widths {
    graph: f32,
    author: f32,
    date: f32,
    hash: f32,
    panel: f32,
    info: f32,
}

impl Widths {
    fn load(cx: &App) -> Self {
        let saved = settings::get("graph_widths", cx);
        let width = |key: &str, fallback: f64| saved[key].as_f64().unwrap_or(fallback) as f32;
        Self {
            graph: width("graph", 0.),
            author: width("author", 160.),
            date: width("date", 130.),
            hash: width("hash", 72.),
            panel: width("panel", 0.55),
            info: width("info", 0.36),
        }
    }

    fn save(self, cx: &mut App) {
        let widths = json!({
            "graph": self.graph, "author": self.author, "date": self.date,
            "hash": self.hash, "panel": self.panel, "info": self.info,
        });
        settings::set("graph_widths", widths, cx);
    }
}

pub struct GitGraph {
    pub git: Entity<Git>,
    pub file: Option<PathBuf>,
    commits: Rc<Vec<Commit>>,
    lanes: Rc<Vec<Lanes>>,
    width: usize,
    shown: Vec<usize>,
    selected: Option<SharedString>,
    base: Option<SharedString>,
    widths: Widths,
    saving: Option<gpui::Task<()>>,
    details: Option<Details>,
    diff: Option<(usize, Entity<DiffView>)>,
    children: Vec<SharedString>,
    scope: Scope,
    author: Option<SharedString>,
    days: Option<i64>,
    merges: Merges,
    only_own: bool,
    place: Place,
    authors: Vec<(SharedString, usize)>,
    me: Option<SharedString>,
    filter: Entity<TextInput>,
    issue: Option<SharedString>,
    pub settings: Option<Entity<GitSettings>>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    pending: Option<SharedString>,
    generation: usize,
    _subscriptions: [Subscription; 3],
}

impl Focusable for GitGraph {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn parse_files(text: &str) -> Vec<File> {
    let mut fields = text.split('\0').filter(|field| !field.is_empty());
    let mut out = Vec::new();
    while let Some(code) = fields.next().and_then(|code| code.chars().next()) {
        let Some(first) = fields.next().map(str::to_string) else {
            break;
        };
        match (
            code,
            matches!(code, 'R' | 'C').then(|| fields.next()).flatten(),
        ) {
            (code, Some(new)) => out.push((code, new.to_string(), Some(first))),
            (code, None) => out.push((code, first, None)),
        }
    }
    out
}

impl GitGraph {
    pub fn new(git: Entity<Git>, file: Option<PathBuf>, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("Filter commits")
                .icon(IconName::Search)
                .compact()
        });
        let subscriptions = [
            cx.subscribe(&git, |this, _, event, cx| {
                if matches!(event, GitEvent::Changed) {
                    this.load(cx);
                }
            }),
            cx.subscribe(&filter, |this, _, _, cx| this.refilter(cx)),
            cx.observe_global::<settings::Settings>(|this, cx| this.load(cx)),
        ];
        let mut this = Self {
            git,
            file,
            commits: Rc::default(),
            lanes: Rc::default(),
            width: 1,
            shown: Vec::new(),
            selected: None,
            base: None,
            widths: Widths::load(cx),
            saving: None,
            details: None,
            diff: None,
            children: Vec::new(),
            scope: if settings::text("git_graph_branches", cx) == "Current" {
                Scope::Current
            } else {
                Scope::All
            },
            author: None,
            days: None,
            merges: Merges::Any,
            only_own: false,
            place: Place::default(),
            authors: Vec::new(),
            me: None,
            filter,
            issue: None,
            settings: None,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle().tab_stop(true),
            pending: None,
            generation: 0,
            _subscriptions: subscriptions,
        };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let git = self.git.read(cx);
        let Some(root) = git.root.clone() else {
            return;
        };
        let file = self.file.as_ref().and_then(|path| git.relative(path));
        let mut scope: Vec<String> = match &self.scope {
            Scope::Branch(name) => vec![name.clone()],
            _ => vec!["HEAD".into()],
        };
        if self.scope == Scope::All {
            scope.push("--branches".into());
            scope.extend(settings::flag("git_graph_remotes", cx).then_some("--remotes".into()));
            scope.extend(settings::flag("git_graph_tags", cx).then_some("--tags".into()));
        }
        let current = git.status.branch.clone();
        let limit = settings::get("git_graph_limit", cx)
            .as_u64()
            .unwrap_or(20_000) as usize;
        self.generation += 1;
        let generation = self.generation;
        let work = git::query(cx, move || {
            let mut commits = match &file {
                Some(file) => git::log(&root, limit, &["--follow", "--", file])?,
                None => git::log(
                    &root,
                    limit,
                    &scope.iter().map(String::as_str).collect::<Vec<_>>(),
                )
                .or_else(|_| git::log(&root, limit, &["--branches", "--remotes"]))?,
            };
            if file.is_some() {
                let next: Vec<_> = commits
                    .iter()
                    .skip(1)
                    .map(|commit| commit.hash.clone())
                    .collect();
                for (ix, commit) in commits.iter_mut().enumerate() {
                    commit.parents = next.get(ix).cloned().into_iter().collect();
                }
            }
            let lanes = lay_out(&commits);
            let place = survey(&root, &current);
            Ok::<_, String>((commits, lanes, place))
        });
        cx.spawn(async move |this, cx| {
            let loaded = work.await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                match loaded {
                    Ok((commits, lanes, place)) => {
                        this.place = place;
                        this.issue = None;
                        this.width = lanes
                            .iter()
                            .map(Lanes::width)
                            .max()
                            .unwrap_or(1)
                            .min(MAX_LANES);
                        let mut counts: std::collections::HashMap<SharedString, usize> =
                            Default::default();
                        for commit in &commits {
                            *counts.entry(commit.author.clone()).or_default() += 1;
                        }
                        this.authors = counts.into_iter().collect();
                        this.authors
                            .sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
                        this.me = commits
                            .iter()
                            .find(|commit| commit.email.as_ref() == this.place.email)
                            .map(|commit| commit.author.clone());
                        this.commits = Rc::new(commits);
                        this.lanes = Rc::new(lanes);
                        this.refilter(cx);
                        if let Some(hash) = this.pending.take() {
                            this.reveal(hash, cx);
                        }
                    }
                    Err(error) => this.issue = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn refilter(&mut self, cx: &mut Context<Self>) {
        let query = self.filter.read(cx).text().trim().to_lowercase();
        let hit = |text: &str| text.to_lowercase().contains(&query);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |now| now.as_secs() as i64);
        let oldest = self.days.map_or(i64::MIN, |days| now - days * 86_400);
        self.shown = (0..self.commits.len())
            .filter(|ix| {
                let commit = &self.commits[*ix];
                let merge = commit.parents.len() > 1;
                commit.time >= oldest
                    && (!self.only_own || self.place.own.contains(&commit.hash))
                    && self
                        .author
                        .as_ref()
                        .is_none_or(|author| commit.author == *author)
                    && (self.merges == Merges::Any || merge == (self.merges == Merges::Only))
                    && (query.is_empty()
                        || hit(&commit.subject)
                        || hit(&commit.author)
                        || commit.hash.starts_with(&query)
                        || commit.refs.iter().any(|name| hit(name)))
            })
            .collect();
        cx.notify();
    }

    fn is_filtered(&self, cx: &App) -> bool {
        self.only_own
            || self.author.is_some()
            || self.days.is_some()
            || self.merges != Merges::Any
            || !self.filter.read(cx).is_empty()
    }

    fn clear_filters(&mut self, cx: &mut Context<Self>) {
        self.only_own = false;
        self.author = None;
        self.days = None;
        self.merges = Merges::Any;
        self.filter.update(cx, |input, cx| input.set_text("", cx));
        self.refilter(cx);
    }

    fn set_scope(&mut self, scope: Scope, cx: &mut Context<Self>) {
        self.scope = scope;
        self.only_own = false;
        self.load(cx);
        cx.notify();
    }

    pub fn show_settings(&mut self, show: bool, cx: &mut Context<Self>) {
        let git = self.git.clone();
        self.settings = show.then(|| {
            self.settings
                .take()
                .unwrap_or_else(|| cx.new(|cx| GitSettings::new(git, cx)))
        });
        cx.notify();
    }

    fn go_to_head(&mut self, cx: &mut Context<Self>) {
        let head = self
            .commits
            .iter()
            .find(|commit| commit.refs.iter().any(|name| name.starts_with("HEAD")))
            .map(|commit| commit.hash.clone());
        if let Some(head) = head {
            self.reveal(head, cx);
        }
    }

    pub fn reveal(&mut self, hash: SharedString, cx: &mut Context<Self>) {
        if self.commits.is_empty() {
            self.pending = Some(hash);
            return;
        }
        if !self.shown.iter().any(|ix| self.commits[*ix].hash == hash) {
            self.clear_filters(cx);
        }
        if let Some(at) = self
            .shown
            .iter()
            .position(|ix| self.commits[*ix].hash == hash)
        {
            self.scroll.scroll_to_item(at, ScrollStrategy::Center);
        }
        self.select(hash, cx);
    }

    fn compare(&mut self, hash: SharedString, cx: &mut Context<Self>) {
        let Some(other) = self.selected.clone().filter(|selected| *selected != hash) else {
            return self.select(hash, cx);
        };
        let place = |wanted: &SharedString| {
            self.commits
                .iter()
                .position(|commit| commit.hash == *wanted)
        };
        let (newer, older) = if place(&hash) < place(&other) {
            (hash, other)
        } else {
            (other, hash)
        };
        self.base = Some(older);
        self.load_details(newer, cx);
    }

    fn select(&mut self, hash: SharedString, cx: &mut Context<Self>) {
        self.base = None;
        self.load_details(hash, cx);
    }

    fn load_details(&mut self, hash: SharedString, cx: &mut Context<Self>) {
        self.details = None;
        self.diff = None;
        self.children = self
            .commits
            .iter()
            .filter(|commit| commit.parents.contains(&hash))
            .map(|commit| commit.hash.clone())
            .take(6)
            .collect();
        self.selected = Some(hash.clone());
        cx.notify();
        let Some(root) = self.git.read(cx).root.clone() else {
            return;
        };
        let parent = self.parent(&hash);
        let wanted = hash.clone();
        let work = git::query(cx, move || {
            let message = git::run(&root, &["show", "--no-patch", "--format=%B", &hash])?;
            let files = |format: &str| match &parent {
                Some(parent) => git::run(
                    &root,
                    &["diff-tree", "-r", "-z", "-M", format, parent, &hash],
                ),
                None => git::run(
                    &root,
                    &[
                        "diff-tree",
                        "-r",
                        "-z",
                        "--root",
                        "--no-commit-id",
                        format,
                        &hash,
                    ],
                ),
            };
            Ok::<_, String>(Details {
                message: message.trim().to_string().into(),
                files: parse_files(&files("--name-status")?),
                stats: git::parse_numstat(&files("--numstat")?),
                branches: git::run(
                    &root,
                    &[
                        "branch",
                        "--all",
                        "--format=%(refname:short)",
                        "--contains",
                        &hash,
                    ],
                )
                .unwrap_or_default()
                .lines()
                .map(str::to_string)
                .collect(),
            })
        });
        cx.spawn(async move |this, cx| {
            let details = work.await;
            this.update(cx, |this, cx| {
                if this.selected.as_ref() == Some(&wanted) {
                    this.details = details.ok();
                    this.show_file(0, cx);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn parent(&self, hash: &str) -> Option<String> {
        if let Some(base) = &self.base {
            return Some(base.to_string());
        }
        if self.file.is_some() {
            return self
                .commits
                .last()
                .is_none_or(|last| last.hash != hash)
                .then(|| format!("{hash}^"));
        }
        let commit = self.commits.iter().find(|commit| commit.hash == hash)?;
        commit.parents.first().map(|parent| parent.to_string())
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let at = self
            .shown
            .iter()
            .position(|ix| Some(&self.commits[*ix].hash) == self.selected.as_ref());
        let next = at.map_or(0, |at| {
            at.saturating_add_signed(by)
                .min(self.shown.len().saturating_sub(1))
        });
        if let Some(hash) = self
            .shown
            .get(next)
            .map(|ix| self.commits[*ix].hash.clone())
        {
            self.scroll.scroll_to_item(next, ScrollStrategy::Center);
            self.select(hash, cx);
        }
    }

    fn sides(&self, file: &File, cx: &App) -> Option<(PathBuf, String, Side, Side)> {
        let (root, hash) = (self.git.read(cx).root.clone()?, self.selected.clone()?);
        let (code, path, old) = file;
        let left = match self.parent(&hash).filter(|_| *code != 'A') {
            Some(parent) => Side::Object(format!("{parent}:{}", old.as_ref().unwrap_or(path))),
            None => Side::Empty,
        };
        let right = if *code == 'D' {
            Side::Empty
        } else {
            Side::Object(format!("{hash}:{path}"))
        };
        Some((root.join(path), hash.chars().take(8).collect(), left, right))
    }

    fn show_file(&mut self, ix: usize, cx: &mut Context<Self>) {
        let file = self
            .details
            .as_ref()
            .and_then(|details| details.files.get(ix))
            .cloned();
        self.diff = file
            .and_then(|file| self.sides(&file, cx))
            .zip(self.git.read(cx).root.clone())
            .map(|((path, note, left, right), root)| {
                let git = self.git.clone();
                (
                    ix,
                    cx.new(|cx| DiffView::inline(note, path, root, left, right, &git, cx)),
                )
            });
        cx.notify();
    }

    fn open_file(&self, file: &File, window: &mut Window, cx: &mut App) {
        if let Some((path, note, left, right)) = self.sides(file, cx) {
            act(window, cx, move |workspace, window, cx| {
                workspace.open_diff(path, &note, left, right, window, cx)
            });
        }
    }

    fn render_rows(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let filtered = self.shown.len() != self.commits.len();
        range
            .filter_map(|at| self.shown.get(at).copied())
            .map(|ix| self.render_commit(ix, filtered, cx))
            .collect()
    }

    fn graph_width(&self) -> f32 {
        let natural = LANE * self.width as f32 + 12.;
        if self.widths.graph > 0. {
            self.widths.graph
        } else {
            natural.min(220.)
        }
    }

    fn resize(&mut self, event: &DragMoveEvent<DraggedResize>, cx: &mut Context<Self>) {
        let (position, bounds) = (event.event.position, event.bounds);
        let right = f32::from(bounds.right() - position.x);
        let shown =
            |key: &str, width: f32, cx: &App| if settings::flag(key, cx) { width } else { 0. };
        let hash = shown("git_graph_hash", self.widths.hash, cx);
        let date = shown("git_graph_date", self.widths.date, cx);
        let beside = settings::text("git_details", cx) == "Right";
        match event.drag(cx).id.as_ref() {
            "graph-lanes" => {
                self.widths.graph = f32::from(position.x - bounds.left()).clamp(26., 420.)
            }
            "graph-author" => self.widths.author = (right - hash - date).clamp(60., 360.),
            "graph-date" => self.widths.date = (right - hash).clamp(60., 260.),
            "graph-hash" => self.widths.hash = right.clamp(50., 200.),
            "graph-info" if beside => {
                let panel = bounds.size.height;
                self.widths.info = ((position.y - bounds.top()) / panel).clamp(0.18, 0.8)
            }
            "graph-details" if beside => {
                self.widths.panel =
                    ((bounds.right() - position.x) / bounds.size.width).clamp(0.2, 0.8)
            }
            "graph-info" => {
                self.widths.info =
                    ((position.x - bounds.left()) / bounds.size.width).clamp(0.18, 0.8)
            }
            "graph-details" => {
                self.widths.panel =
                    ((bounds.bottom() - position.y) / bounds.size.height).clamp(0.2, 0.85)
            }
            _ => return,
        }
        self.saving = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(300))
                .await;
            this.update(cx, |this, cx| this.widths.save(cx)).ok();
        }));
        cx.notify();
    }

    fn render_commit(&self, ix: usize, filtered: bool, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        let commit = self.commits[ix].clone();
        let lanes = self.lanes[ix].clone();
        let head = commit.refs.iter().any(|name| name.starts_with("HEAD"));
        let merge = commit.parents.len() > 1;
        let palette = lane_colors(cx);
        let tint = palette[lanes.node % palette.len()];
        let background = Hsla {
            a: 1.,
            ..colors.editor
        };
        let graph = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let alone = Lanes::default();
                let lanes = if filtered { &alone } else { &lanes };
                window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                    paint_lanes(bounds, lanes, head, &palette, background, window)
                });
            },
        )
        .flex_none()
        .w(px(self.graph_width()))
        .h_full();
        let github = self.git.read(cx).on_github();
        let absolute = settings::text("git_dates", cx) == "Absolute";
        let date = if absolute {
            commit.date.to_string()
        } else {
            git::ago(commit.time)
        };
        let hash = commit.hash.clone();
        let menu_commit = commit.clone();
        let git = self.git.downgrade();
        let own = self.place.own.contains(&commit.hash);
        let selected = [&self.selected, &self.base]
            .iter()
            .any(|shown| shown.as_ref() == Some(&commit.hash));
        let picture = settings::flag("git_graph_author", cx).then(|| {
            avatar(
                &commit.author,
                &commit.email,
                github,
                if ui::density(cx) == ui::Density::Compact {
                    15.
                } else {
                    18.
                },
                cx,
            )
        });
        let cell = |width: f32| {
            h_flex()
                .flex_none()
                .w(px(width))
                .h_full()
                .px_2()
                .gap_2()
                .overflow_hidden()
        };
        h_flex()
            .id(("commit", ix))
            .w_full()
            .h(ui::list_row_height(cx))
            .overflow_hidden()
            .cursor_pointer()
            .map(|this| {
                if selected {
                    this.bg(colors.element_selected)
                } else {
                    this.hover(|style| style.bg(colors.element_hover))
                }
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                window.focus(&this.focus);
                if event.modifiers().secondary() {
                    this.compare(hash.clone(), cx);
                } else {
                    this.select(hash.clone(), cx);
                }
            }))
            .when(selected, |this| {
                let (commit, git) = (menu_commit.clone(), git.clone());
                let menu = Rc::new(
                    move |menu: ContextMenu, _: &mut Window, _: &mut Context<ContextMenu>| {
                        commit_menu(menu, &commit, &git)
                    },
                );
                this.child(ui::menu_spot(&self.focus, menu))
            })
            .context_menu(move |menu, _, _| commit_menu(menu, &menu_commit, &git))
            .when(own && !selected, |this| {
                this.bg(colors.accent.opacity(0.06))
            })
            .child(graph)
            .child(
                div()
                    .flex_none()
                    .w(px(2.))
                    .h_full()
                    .when(own, |this| this.bg(colors.accent)),
            )
            .child(
                h_flex()
                    .id(("commit-subject", ix))
                    .flex_1()
                    .min_w(px(160.))
                    .h_full()
                    .px_2()
                    .gap_1p5()
                    .overflow_hidden()
                    .children(ref_chips(&commit.refs, tint, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(if merge {
                                colors.text_muted
                            } else {
                                colors.text
                            })
                            .when(head, |this| this.font_weight(FontWeight::SEMIBOLD))
                            .ellipsis(commit.subject.clone()),
                    ),
            )
            .children(picture.map(|picture| {
                cell(self.widths.author).child(picture).child(
                    div().flex_1().min_w_0().child(
                        Label::new(commit.author.clone())
                            .size(LabelSize::Small)
                            .color(Color::Muted)
                            .truncate(),
                    ),
                )
            }))
            .when(settings::flag("git_graph_date", cx), |this| {
                this.child(
                    cell(self.widths.date)
                        .child(Label::new(date).size(LabelSize::Small).color(Color::Muted)),
                )
            })
            .when(settings::flag("git_graph_hash", cx), |this| {
                this.child(
                    cell(self.widths.hash).child(
                        Label::new(commit.short())
                            .size(LabelSize::XSmall)
                            .color(Color::Placeholder)
                            .mono(),
                    ),
                )
            })
            .into_any_element()
    }

    fn render_columns(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme().colors;
        let head = |label: &'static str| {
            div().flex_1().min_w_0().px_2().child(
                Label::new(label)
                    .size(LabelSize::XSmall)
                    .semibold()
                    .color(Color::Muted)
                    .truncate(),
            )
        };
        let reset = |id: &'static str, cx: &mut Context<Self>| {
            let weak = cx.entity().downgrade();
            ResizeHandle::vertical(id).on_reset(move |_, cx| {
                weak.update(cx, |this, cx| {
                    let fresh = Widths {
                        graph: 0.,
                        author: 160.,
                        date: 130.,
                        hash: 72.,
                        panel: 0.55,
                        info: 0.36,
                    };
                    match id {
                        "graph-lanes" => this.widths.graph = fresh.graph,
                        "graph-author" => this.widths.author = fresh.author,
                        "graph-date" => this.widths.date = fresh.date,
                        _ => this.widths.hash = fresh.hash,
                    }
                    this.widths.save(cx);
                    cx.notify();
                })
                .ok();
            })
        };
        let columns = [
            (
                "git_graph_author",
                "graph-author",
                "Author",
                self.widths.author,
            ),
            ("git_graph_date", "graph-date", "Date", self.widths.date),
            ("git_graph_hash", "graph-hash", "Commit", self.widths.hash),
        ];
        let mut bar = h_flex()
            .id("graph-columns")
            .flex_none()
            .h(rems_from_px(26.))
            .w_full()
            .overflow_hidden()
            .bg(colors.grid_header)
            .border_b_1()
            .border_color(colors.border_variant)
            .context_menu(|menu, _, cx| options_menu(menu, cx))
            .child(
                h_flex()
                    .flex_none()
                    .w(px(self.graph_width()))
                    .h_full()
                    .child(head("Graph"))
                    .child(reset("graph-lanes", cx)),
            )
            .child(h_flex().flex_1().min_w(px(160.)).child(head("Description")));
        for (key, id, label, width) in columns {
            if settings::flag(key, cx) {
                bar = bar.child(
                    h_flex()
                        .flex_none()
                        .w(px(width))
                        .h_full()
                        .child(reset(id, cx))
                        .child(head(label)),
                );
            }
        }
        bar
    }

    fn render_links(
        &self,
        label: &'static str,
        hashes: &[SharedString],
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        (!hashes.is_empty()).then(|| {
            h_flex()
                .flex_wrap()
                .gap_1p5()
                .child(
                    Label::new(label)
                        .size(LabelSize::XSmall)
                        .color(Color::Muted),
                )
                .children(hashes.iter().map(|hash| {
                    let (short, hash) = (hash.chars().take(8).collect::<String>(), hash.clone());
                    Button::new(SharedString::from(format!("{label}-{hash}")), short)
                        .size(ButtonSize::Compact)
                        .tooltip("Go to this commit")
                        .on_click(cx.listener(move |this, _, _, cx| this.reveal(hash.clone(), cx)))
                }))
        })
    }

    fn render_details(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let selected = self.selected.as_ref()?;
        let commit = self
            .commits
            .iter()
            .find(|commit| commit.hash == *selected)?
            .clone();
        let colors = cx.theme().colors;
        let details = self.details.as_ref();
        let (title, body) = match (&self.base, details) {
            (Some(base), _) => {
                let short: String = base.chars().take(8).collect();
                (
                    format!("Comparing {short} with {}", commit.short()),
                    String::new(),
                )
            }
            (None, Some(details)) => {
                let (title, body) = details
                    .message
                    .split_once('\n')
                    .unwrap_or((&details.message, ""));
                (title.to_string(), body.trim().to_string())
            }
            _ => (commit.subject.to_string(), String::new()),
        };
        let files = details
            .map(|details| details.files.clone())
            .unwrap_or_default();
        let stats = details
            .map(|details| details.stats.clone())
            .unwrap_or_default();
        let (added, removed) = stats
            .values()
            .fold((0, 0), |sum, count| (sum.0 + count.0, sum.1 + count.1));
        let github = self.git.read(cx).on_github();
        let url = self
            .git
            .read(cx)
            .web
            .clone()
            .map(|web| format!("{web}/commit/{}", commit.hash));
        let picture = avatar(&commit.author, &commit.email, github, 32., cx);
        let copied = commit.hash.to_string();
        let small = |text: String, color: Color| {
            Label::new(text).size(LabelSize::XSmall).color(color).mono()
        };
        let palette = lane_colors(cx);
        let contained = details
            .map(|details| details.branches.clone())
            .unwrap_or_default();
        let extra = contained.len().saturating_sub(5);
        let parents = self.render_links("Parents", &commit.parents, cx);
        let children = self.render_links("Children", &self.children, cx);
        let shown = self.diff.as_ref().map(|(ix, _)| *ix);
        let list = files.iter().take(500).enumerate().map(|(ix, file)| {
            let (icon, color) = file_icon(&file.1);
            let (folder, name) = file.1.rsplit_once('/').unwrap_or(("", &file.1));
            let mark = match file.0 {
                'A' => Color::Success,
                'D' => Color::Danger,
                'R' => Color::Info,
                _ => Color::Warning,
            };
            let count = stats.get(&file.1).copied().unwrap_or_default();
            let opened = file.clone();
            ListItem::new(("commit-file", ix))
                .selected(shown == Some(ix))
                .start_slot(Icon::new(icon).size(IconSize::Small).color(color))
                .child(Label::new(name.to_string()))
                .child(
                    Label::new(folder.to_string())
                        .size(LabelSize::XSmall)
                        .color(Color::Placeholder)
                        .truncate(),
                )
                .end_slot(
                    h_flex()
                        .gap_1()
                        .when(count.0 > 0, |this| {
                            this.child(small(format!("+{}", count.0), Color::Success))
                        })
                        .when(count.1 > 0, |this| {
                            this.child(small(format!("−{}", count.1), Color::Danger))
                        })
                        .child(small(file.0.to_string(), mark)),
                )
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if event.click_count() > 1 {
                        this.open_file(&opened, window, cx);
                    } else {
                        this.show_file(ix, cx);
                    }
                }))
        });
        let list: Vec<_> = list.collect();
        let beside = settings::text("git_details", cx) == "Right";
        let left = v_flex()
            .size_full()
            .child(
                v_flex()
                    .p_4()
                    .gap_3()
                    .child(
                        div()
                            .text_size(rems_from_px(15.))
                            .line_height(rems_from_px(21.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        h_flex()
                            .gap_2p5()
                            .child(picture)
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(Label::new(commit.author.clone()).medium().truncate())
                                    .child(
                                        Label::new(format!(
                                            "{}  ·  {}",
                                            git::ago(commit.time),
                                            commit.date
                                        ))
                                        .size(LabelSize::XSmall)
                                        .color(Color::Muted)
                                        .truncate(),
                                    ),
                            )
                            .child(
                                Button::new("copy-hash", commit.short())
                                    .icon(IconName::Copy)
                                    .size(ButtonSize::Compact)
                                    .tooltip("Copy the full hash")
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            copied.clone(),
                                        ))
                                    }),
                            )
                            .children(url.map(|url| {
                                IconButton::new("commit-web", IconName::ExternalLink)
                                    .size(ButtonSize::Compact)
                                    .tooltip("Open in the browser")
                                    .on_click(move |_, _, cx| crate::os::browse(&url, cx))
                            })),
                    )
                    .when(!body.is_empty(), |this| {
                        this.child(
                            div()
                                .text_size(rems_from_px(12.5))
                                .line_height(rems_from_px(19.))
                                .text_color(colors.text_muted)
                                .child(body),
                        )
                    })
                    .when(!contained.is_empty() && self.base.is_none(), |this| {
                        this.child(
                            h_flex()
                                .flex_wrap()
                                .gap_1()
                                .child(Label::new("In").size(LabelSize::XSmall).color(Color::Muted))
                                .children(contained.iter().take(5).map(|name| {
                                    h_flex()
                                        .id(SharedString::from(format!("in-{name}")))
                                        .max_w_full()
                                        .min_w_0()
                                        .h(ui::fit(20., 17.))
                                        .px_1p5()
                                        .gap_1()
                                        .rounded_md()
                                        .bg(palette[0].opacity(0.12))
                                        .child(
                                            Icon::new(IconName::GitBranch)
                                                .size(IconSize::XSmall)
                                                .color(Color::Custom(palette[0])),
                                        )
                                        .child(
                                            div().min_w_0().child(
                                                Label::new(name.clone())
                                                    .size(LabelSize::Small)
                                                    .color(Color::Custom(palette[0]))
                                                    .truncate(),
                                            ),
                                        )
                                        .tooltip(Tooltip::text(name.clone()))
                                }))
                                .when(extra > 0, |this| {
                                    this.child(
                                        Label::new(format!("+{extra} more"))
                                            .size(LabelSize::XSmall)
                                            .color(Color::Muted),
                                    )
                                }),
                        )
                    })
                    .when(self.base.is_none(), |this| {
                        this.children(parents).children(children)
                    }),
            )
            .child(
                h_flex()
                    .px_4()
                    .py_1p5()
                    .gap_2()
                    .border_t_1()
                    .border_color(colors.border_variant)
                    .child(
                        Label::new(match (details, files.len()) {
                            (None, _) => "Loading…".to_string(),
                            (_, 1) => "1 changed file".into(),
                            (_, count) => format!("{count} changed files"),
                        })
                        .size(LabelSize::XSmall)
                        .semibold()
                        .color(Color::Muted),
                    )
                    .when(added + removed > 0, |this| {
                        this.child(small(format!("+{added}"), Color::Success))
                            .child(small(format!("−{removed}"), Color::Danger))
                    }),
            )
            .child(v_flex().px_1p5().pb_2().children(list));
        let left = ui::Faded::new("commit-message", left)
            .color(colors.surface)
            .map(|this| {
                if beside {
                    this.h(relative(self.widths.info)).w_full()
                } else {
                    this.w(relative(self.widths.info)).h_full()
                }
            })
            .flex_none();
        let right = div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .map(|this| if beside { this.w_full() } else { this.h_full() })
            .overflow_hidden()
            .children(self.diff.as_ref().map(|(_, diff)| diff.clone()));
        let close = div().absolute().top_1p5().right_2().child(
            IconButton::new("close-details", IconName::Close)
                .size(ButtonSize::Compact)
                .tooltip_with_key("Close", "Esc")
                .on_click(cx.listener(|this, _, _, cx| this.close_details(cx))),
        );
        let split = if beside {
            ResizeHandle::horizontal("graph-info")
        } else {
            ResizeHandle::vertical("graph-info")
        };
        let body = div()
            .flex()
            .when(beside, |this| this.flex_col())
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .items_start()
            .bg(colors.surface)
            .child(left)
            .child(split)
            .child(right)
            .child(close);
        if beside {
            let panel = h_flex()
                .flex_none()
                .h_full()
                .w(relative(self.widths.panel))
                .items_start()
                .child(ResizeHandle::vertical("graph-details"))
                .child(body.h_full());
            return Some(panel.into_any_element());
        }
        let panel = v_flex()
            .flex_none()
            .w_full()
            .overflow_hidden()
            .child(ResizeHandle::horizontal("graph-details"))
            .child(body.w_full());
        let height = (window.viewport_size().height - px(100.)) * self.widths.panel;
        Some(rise("graph-rise", panel, height).into_any_element())
    }

    fn close_details(&mut self, cx: &mut Context<Self>) {
        self.selected = None;
        self.base = None;
        self.diff = None;
        cx.notify();
    }

    fn render_filters(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme().colors;
        let weak = cx.entity().downgrade();
        let pick = |change: std::rc::Rc<dyn Fn(&mut Self, &mut Context<Self>)>| {
            let weak = weak.clone();
            move |_: &mut Window, cx: &mut App| {
                weak.update(cx, |this, cx| change(this, cx)).ok();
            }
        };
        let select = |id: &'static str, label: String, icon: IconName| {
            Select::new(id, label).icon(icon).size(ButtonSize::Compact)
        };
        let scope = match &self.scope {
            Scope::All => "All branches".to_string(),
            Scope::Current => "Current branch".into(),
            Scope::Branch(name) => name.clone(),
        };
        let branches = select("graph-scope", scope, IconName::GitBranch)
            .option(
                SelectOption::new("All branches")
                    .selected(self.scope == Scope::All)
                    .on_select(pick(Rc::new(|this, cx| this.set_scope(Scope::All, cx)))),
            )
            .option(
                SelectOption::new("Current branch")
                    .selected(self.scope == Scope::Current)
                    .on_select(pick(Rc::new(|this, cx| this.set_scope(Scope::Current, cx)))),
            )
            .options(self.place.branches.iter().take(40).map(|name| {
                let scope = Scope::Branch(name.clone());
                SelectOption::new(name.clone())
                    .selected(self.scope == scope)
                    .on_select(pick(Rc::new(move |this, cx| {
                        this.set_scope(scope.clone(), cx)
                    })))
            }));
        let authored = |author: Option<SharedString>| {
            pick(Rc::new(move |this: &mut Self, cx: &mut Context<Self>| {
                this.author = author.clone();
                this.refilter(cx);
            }))
        };
        let author = select(
            "graph-author-filter",
            self.author
                .clone()
                .map_or("Anyone".into(), |author| author.to_string()),
            IconName::User,
        )
        .option(
            SelectOption::new("Anyone")
                .selected(self.author.is_none())
                .on_select(authored(None)),
        )
        .options(self.me.clone().map(|me| {
            SelectOption::new("Only me")
                .detail(me.clone())
                .selected(self.author.as_ref() == Some(&me))
                .on_select(authored(Some(me)))
        }))
        .options(self.authors.iter().take(30).map(|(name, count)| {
            SelectOption::new(name.clone())
                .detail(format!("{count}"))
                .selected(self.author.as_ref() == Some(name))
                .on_select(authored(Some(name.clone())))
        }));
        let dated = |days: Option<i64>| {
            pick(Rc::new(move |this: &mut Self, cx: &mut Context<Self>| {
                this.days = days;
                this.refilter(cx);
            }))
        };
        let period = PERIODS
            .iter()
            .find(|(_, days)| Some(*days) == self.days)
            .map_or("Any date", |(name, _)| name);
        let period = select("graph-period", period.into(), IconName::Calendar)
            .option(
                SelectOption::new("Any date")
                    .selected(self.days.is_none())
                    .on_select(dated(None)),
            )
            .options(PERIODS.map(|(name, days)| {
                SelectOption::new(name)
                    .selected(self.days == Some(days))
                    .on_select(dated(Some(days)))
            }));
        let kinds = [
            ("All commits", Merges::Any),
            ("Without merges", Merges::Without),
            ("Only merges", Merges::Only),
        ];
        let kind = kinds
            .iter()
            .find(|(_, merges)| *merges == self.merges)
            .map_or("", |(name, _)| name);
        let kind = select("graph-merges", kind.into(), IconName::Workflow).options(kinds.map(
            |(name, merges)| {
                SelectOption::new(name)
                    .selected(self.merges == merges)
                    .on_select(pick(Rc::new(move |this: &mut Self, cx| {
                        this.merges = merges;
                        this.refilter(cx);
                    })))
            },
        ));
        let count = self.shown.len();
        let own = self.place.own.len();
        h_flex()
            .flex_none()
            .flex_wrap()
            .min_h(ui::density_rems(38., 28., cx))
            .px_2()
            .py_1()
            .gap_1p5()
            .border_b_1()
            .border_color(colors.border_variant)
            .when(self.file.is_none(), |this| {
                this.child(div().flex_none().child(branches))
            })
            .child(div().flex_none().child(author))
            .child(div().flex_none().child(period))
            .child(div().flex_none().child(kind))
            .when(own > 0 && self.file.is_none(), |this| {
                this.child(
                    Button::new("graph-own", format!("Only this branch · {own}"))
                        .icon(IconName::Filter)
                        .size(ButtonSize::Compact)
                        .selected(self.only_own)
                        .tooltip("Commits of the current branch that its base doesn't have")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.only_own = !this.only_own;
                            this.refilter(cx);
                        })),
                )
            })
            .when(self.is_filtered(cx), |this| {
                this.child(
                    Button::new("graph-clear", "Clear")
                        .icon(IconName::FilterX)
                        .style(ButtonStyle::Ghost)
                        .size(ButtonSize::Compact)
                        .on_click(cx.listener(|this, _, _, cx| this.clear_filters(cx))),
                )
            })
            .child(div().flex_1())
            .child(
                div().flex_none().child(
                    Label::new(format!("{count} commits"))
                        .size(LabelSize::XSmall)
                        .color(Color::Placeholder),
                ),
            )
    }

    fn render_place(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let git = self.git.read(cx);
        let (ahead, behind, upstream) = (
            git.status.ahead,
            git.status.behind,
            git.status.upstream.is_some(),
        );
        let chip = |id: &'static str, text: String, icon: IconName, color: Color, tip: String| {
            div()
                .id(id)
                .flex_none()
                .child(Chip::new(id, text).icon(icon).color(color))
                .tooltip(Tooltip::text(tip))
        };
        let base = self.place.base.clone().filter(|_| self.file.is_none());
        let own = self.place.own.len();
        h_flex()
            .gap_1p5()
            .overflow_hidden()
            .children(base.map(|base| {
                let tip = format!(
                    "{own} commits only in this branch, {} in {base} that it doesn't have yet",
                    self.place.behind
                );
                let text = match (own, self.place.behind) {
                    (0, 0) => format!("same as {base}"),
                    (own, 0) => format!("{own} ahead of {base}"),
                    (0, behind) => format!("{behind} behind {base}"),
                    (own, behind) => format!("{own} ahead, {behind} behind {base}"),
                };
                chip("place-base", text, IconName::GitCompare, Color::Accent, tip)
            }))
            .when(ahead > 0, |this| {
                this.child(chip(
                    "place-push",
                    format!("{ahead} to push"),
                    IconName::ArrowUp,
                    Color::Warning,
                    "Commits that are not on the remote yet".into(),
                ))
            })
            .when(behind > 0, |this| {
                this.child(chip(
                    "place-pull",
                    format!("{behind} to pull"),
                    IconName::ArrowDown,
                    Color::Info,
                    "Commits on the remote that you don't have yet".into(),
                ))
            })
            .when(!upstream && self.file.is_none(), |this| {
                this.child(chip(
                    "place-local",
                    "not published".into(),
                    IconName::Upload,
                    Color::Muted,
                    "This branch exists only on this computer".into(),
                ))
            })
    }
}

fn options_menu(menu: ContextMenu, cx: &App) -> ContextMenu {
    let flag = |menu: ContextMenu, key: &'static str, label: &'static str| {
        menu.item(
            ContextMenuItem::new(label)
                .checked(settings::flag(key, cx))
                .on_click(move |_, cx| settings::toggle(key, cx)),
        )
    };
    let choice =
        |menu: ContextMenu, key: &'static str, label: &'static str, value: serde_json::Value| {
            let checked = settings::get(key, cx) == value;
            menu.item(
                ContextMenuItem::new(label)
                    .checked(checked)
                    .on_click(move |_, cx| settings::set(key, value.clone(), cx)),
            )
        };
    let menu = menu.header("Columns");
    let menu = flag(menu, "git_graph_author", "Author");
    let menu = flag(menu, "git_graph_date", "Date");
    let menu = flag(menu, "git_graph_hash", "Commit")
        .separator()
        .header("Show");
    let menu = flag(menu, "git_graph_remotes", "Remote branches");
    let menu = flag(menu, "git_graph_tags", "Tags")
        .separator()
        .header("Fetch");
    let menu = choice(menu, "git_auto_fetch", "Only when asked", json!(0));
    let menu = choice(menu, "git_auto_fetch", "Every 5 minutes", json!(5));
    let menu = choice(menu, "git_fetch_all", "From all remotes", json!(true));
    let menu = choice(menu, "git_fetch_all", "Only from origin", json!(false)).separator();
    menu.entry(
        "All Git settings",
        Some(IconName::Settings),
        |window, cx| {
            act(window, cx, |workspace, window, cx| {
                workspace.show_settings(Section::Git, window, cx)
            })
        },
    )
}

fn lane_colors(cx: &App) -> [Hsla; 8] {
    let (colors, syntax) = (cx.theme().colors, cx.theme().syntax);
    [
        colors.accent,
        colors.info,
        colors.success,
        colors.warning,
        colors.danger,
        syntax.operator,
        syntax.constant,
        syntax.type_name,
    ]
}

fn paint_lanes(
    bounds: Bounds<Pixels>,
    lanes: &Lanes,
    head: bool,
    palette: &[Hsla; 8],
    background: Hsla,
    window: &mut Window,
) {
    let x = |lane: usize| bounds.left() + px(LANE * lane.min(MAX_LANES) as f32 + 8.);
    let middle = bounds.center().y;
    let color = |lane: usize| palette[lane % palette.len()];
    let mut line = |from: gpui::Point<Pixels>, to: gpui::Point<Pixels>, color: Hsla| {
        if from.x == to.x {
            window.paint_quad(fill(
                Bounds::new(point(from.x - px(1.), from.y), size(px(2.), to.y - from.y)),
                color,
            ));
            return;
        }
        let mut path = PathBuilder::stroke(px(2.));
        let bend = (to.y - from.y) * 0.6;
        path.move_to(from);
        path.cubic_bezier_to(to, point(from.x, from.y + bend), point(to.x, to.y - bend));
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    };
    for lane in &lanes.pass {
        line(
            point(x(*lane), bounds.top()),
            point(x(*lane), bounds.bottom()),
            color(*lane),
        );
    }
    for lane in &lanes.join {
        line(
            point(x(*lane), bounds.top()),
            point(x(lanes.node), middle),
            color(*lane),
        );
    }
    for lane in &lanes.fork {
        line(
            point(x(lanes.node), middle),
            point(x(*lane), bounds.bottom()),
            color(*lane),
        );
    }
    let mut dot = |radius: f32, color: Hsla| {
        let origin = point(x(lanes.node) - px(radius), middle - px(radius));
        window.paint_quad(
            fill(
                Bounds::new(origin, size(px(radius * 2.), px(radius * 2.))),
                color,
            )
            .corner_radii(px(radius)),
        );
    };
    dot(if head { 6. } else { 5. }, background);
    dot(if head { 5.5 } else { 4. }, color(lanes.node));
    if head {
        dot(2.5, background);
    }
}

fn ref_chips(refs: &[SharedString], tint: Hsla, cx: &App) -> Vec<AnyElement> {
    const SHOWN: usize = 3;
    let colors = cx.theme().colors;
    let head = refs
        .iter()
        .find_map(|name| name.strip_prefix("HEAD -> refs/heads/"));
    let mut local: Vec<&str> = head
        .into_iter()
        .chain(
            refs.iter()
                .filter_map(|name| name.strip_prefix("refs/heads/")),
        )
        .collect();
    let remote: Vec<&str> = refs
        .iter()
        .filter_map(|name| name.strip_prefix("refs/remotes/"))
        .filter(|name| !name.ends_with("/HEAD"))
        .collect();
    let short = |name: &str| {
        name.split_once('/')
            .map_or(name, |(_, rest)| rest)
            .to_string()
    };
    let tags = refs
        .iter()
        .filter_map(|name| name.strip_prefix("tag: refs/tags/"));
    local.dedup();
    let mut chips: Vec<(IconName, String, Color, bool, String)> = Vec::new();
    if refs.iter().any(|name| name == "HEAD") {
        chips.push((
            IconName::Check,
            "detached HEAD".into(),
            Color::Danger,
            true,
            "You are here, outside of any branch".into(),
        ));
    }
    for name in &local {
        let current = head == Some(*name);
        let synced = remote.iter().any(|other| short(other) == *name);
        let note = match (current, synced) {
            (true, true) => "You are here. The remote is at the same commit",
            (true, false) => "You are here",
            (false, true) => "Local and remote branch at the same commit",
            _ => "Local branch",
        };
        chips.push((
            if current {
                IconName::Check
            } else {
                IconName::GitBranch
            },
            name.to_string(),
            Color::Custom(tint),
            current,
            format!("{name}: {note}"),
        ));
    }
    for name in remote
        .iter()
        .filter(|name| !local.contains(&short(name).as_str()))
    {
        chips.push((
            IconName::Globe,
            name.to_string(),
            Color::Muted,
            false,
            format!("{name}: remote branch"),
        ));
    }
    chips.extend(tags.map(|tag| {
        (
            IconName::Tag,
            tag.to_string(),
            Color::Warning,
            false,
            format!("{tag}: tag"),
        )
    }));
    let extra: Vec<String> = chips
        .iter()
        .skip(SHOWN)
        .map(|chip| chip.1.clone())
        .collect();
    let mut out: Vec<AnyElement> = chips
        .into_iter()
        .take(SHOWN)
        .map(|(icon, label, color, current, tip)| {
            let shade = color.hsla(cx);
            h_flex()
                .id(SharedString::from(format!("ref-{tip}")))
                .flex_none()
                .max_w(rems_from_px(280.))
                .h(ui::fit(20., 17.))
                .px_1p5()
                .gap_1()
                .rounded_md()
                .border_1()
                .border_color(shade.opacity(if current { 1. } else { 0.28 }))
                .bg(if current { shade } else { shade.opacity(0.12) })
                .child(Icon::new(icon).size(IconSize::XSmall).color(if current {
                    Color::OnAccent
                } else {
                    color
                }))
                .child(
                    div().min_w_0().child(
                        Label::new(label)
                            .size(LabelSize::Small)
                            .medium()
                            .color(if current { Color::OnAccent } else { color })
                            .truncate(),
                    ),
                )
                .tooltip(Tooltip::text(tip))
                .into_any_element()
        })
        .collect();
    if !extra.is_empty() {
        out.push(
            div()
                .id(SharedString::from(format!("refs-{}", extra.join("-"))))
                .flex_none()
                .px_1p5()
                .rounded_md()
                .bg(colors.element)
                .child(
                    Label::new(format!("+{}", extra.len()))
                        .size(LabelSize::XSmall)
                        .color(Color::Muted),
                )
                .tooltip(Tooltip::text(extra.join(", ")))
                .into_any_element(),
        );
    }
    out
}

fn commit_menu(menu: ContextMenu, commit: &Commit, git: &WeakEntity<Git>) -> ContextMenu {
    let hash = commit.hash.to_string();
    let run =
        |menu: ContextMenu, label: String, icon: IconName, done: &'static str, command: &[&str]| {
            let (git, command) = (git.clone(), git::args(command));
            menu.entry(label, Some(icon), move |_, cx| {
                let command = command.clone();
                git.update(cx, |git, cx| git.act(done, vec![command], cx))
                    .ok();
            })
        };
    let mut menu = menu.header(commit.short());
    for name in &commit.refs {
        if let Some(name) = name.strip_prefix("refs/heads/") {
            menu = run(
                menu,
                format!("Switch to {name}"),
                IconName::GitBranch,
                "Switched",
                &["switch", name],
            );
            menu = run(
                menu,
                format!("Merge {name} into current"),
                IconName::Workflow,
                "Merged",
                &["merge", "--no-edit", name],
            );
        }
    }
    for name in commit
        .refs
        .iter()
        .filter_map(|name| name.strip_prefix("refs/remotes/"))
        .filter(|name| !name.ends_with("/HEAD"))
    {
        let local = name.split_once('/').map_or(name, |(_, rest)| rest);
        if !commit
            .refs
            .iter()
            .any(|other| other.ends_with(&format!("refs/heads/{local}")))
        {
            menu = run(
                menu,
                format!("Switch to {local}"),
                IconName::GitBranch,
                "Switched",
                &["switch", local],
            );
            menu = run(
                menu,
                format!("Merge {name} into current"),
                IconName::Workflow,
                "Merged",
                &["merge", "--no-edit", name],
            );
        }
    }
    for name in commit
        .refs
        .iter()
        .filter_map(|name| name.strip_prefix("refs/heads/"))
    {
        menu = run(
            menu,
            format!("Delete branch {name} if merged"),
            IconName::Trash,
            "Branch deleted",
            &["branch", "--delete", name],
        );
    }
    let (branch_hash, branch_git) = (hash.clone(), git.clone());
    let menu = menu.entry(
        "Create branch here…",
        Some(IconName::GitBranch),
        move |window, cx| {
            let (hash, git) = (branch_hash.clone(), branch_git.clone());
            act(window, cx, move |workspace, window, cx| {
                workspace.ask(
                    "Name of the new branch",
                    "",
                    window,
                    cx,
                    move |name, _, _, cx| {
                        let command = git::args(&["switch", "-c", &name, &hash]);
                        git.update(cx, |git, cx| git.act("Branch created", vec![command], cx))
                            .ok();
                    },
                );
            });
        },
    );
    let (tag_hash, tag_git) = (hash.clone(), git.clone());
    let menu = menu.entry(
        "Create tag here…",
        Some(IconName::Tag),
        move |window, cx| {
            let (hash, git) = (tag_hash.clone(), tag_git.clone());
            act(window, cx, move |workspace, window, cx| {
                workspace.ask(
                    "Name of the new tag",
                    "",
                    window,
                    cx,
                    move |name, _, _, cx| {
                        let command = git::args(&["tag", "--", &name, &hash]);
                        git.update(cx, |git, cx| git.act("Tag created", vec![command], cx))
                            .ok();
                    },
                );
            });
        },
    );
    let menu = run(
        menu,
        "Check out this commit".into(),
        IconName::Download,
        "Checked out",
        &["switch", "--detach", &hash],
    )
    .separator();
    let menu = run(
        menu,
        "Cherry-pick".into(),
        IconName::Copy,
        "Cherry-picked",
        &["cherry-pick", &hash],
    );
    let menu = run(
        menu,
        "Revert".into(),
        IconName::Undo,
        "Reverted",
        &["revert", "--no-edit", &hash],
    );
    let menu = run(
        menu,
        "Reset here, keep changes".into(),
        IconName::RotateCcw,
        "Reset",
        &["reset", "--mixed", "--quiet", &hash],
    );
    let (reset_hash, reset_git) = (hash.clone(), git.clone());
    menu.item(
        ContextMenuItem::new("Hard reset here…")
            .icon(IconName::AlertTriangle)
            .danger()
            .on_click(move |window, cx| {
                let answer = window.prompt(
                    PromptLevel::Critical,
                    "Hard reset the current branch to this commit?",
                    Some("Uncommitted changes are lost, and later commits leave this branch."),
                    &["Hard reset", "Cancel"],
                    cx,
                );
                let (hash, git) = (reset_hash.clone(), reset_git.clone());
                cx.spawn(async move |cx| {
                    if answer.await == Ok(0) {
                        let command = git::args(&["reset", "--hard", "--quiet", &hash]);
                        git.update(cx, |git, cx| git.act("Reset", vec![command], cx))
                            .ok();
                    }
                })
                .detach();
            }),
    )
    .separator()
    .entry("Copy hash", Some(IconName::Copy), move |_, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(hash.clone()))
    })
}

impl Render for GitGraph {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        if let Some(settings) = self.settings.clone() {
            let back = Button::new("graph-back", "Git graph")
                .icon(IconName::ArrowLeft)
                .style(ButtonStyle::Ghost)
                .size(ButtonSize::Compact);
            return v_flex()
                .size_full()
                .key_context("GitGraph")
                .track_focus(&self.focus)
                .on_action(cx.listener(|this, _: &Cancel, window, cx| {
                    window.focus(&this.focus);
                    this.show_settings(false, cx)
                }))
                .bg(colors.editor)
                .child(
                    h_flex()
                        .flex_none()
                        .h(ui::density_rems(40., 30., cx))
                        .px_2()
                        .border_b_1()
                        .border_color(colors.border_variant)
                        .child(
                            back.on_click(
                                cx.listener(|this, _, _, cx| this.show_settings(false, cx)),
                            ),
                        ),
                )
                .child(div().flex_1().min_h_0().w_full().child(settings));
        }
        let git = self.git.read(cx);
        let changes = git.status.entries.len();
        let branch = git.status.branch.clone();
        let busy = git.busy.is_some();
        let title = match &self.file {
            Some(file) => format!(
                "History of {}",
                file.file_name().unwrap_or_default().to_string_lossy()
            ),
            None => branch,
        };
        let count = self.shown.len();
        let git = self.git.clone();
        let beside = settings::text("git_details", cx) == "Right";
        let details = self.render_details(window, cx);
        let list = v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .when(beside, |this| this.h_full())
            .child(
                h_flex()
                    .flex_none()
                    .h(ui::density_rems(40., 30., cx))
                    .px_2()
                    .gap_2()
                    .overflow_hidden()
                    .border_b_1()
                    .border_color(colors.border_variant)
                    .child(
                        Button::new("graph-branch", title)
                            .icon(if self.file.is_some() {
                                IconName::History
                            } else {
                                IconName::GitBranch
                            })
                            .style(ButtonStyle::Ghost)
                            .size(ButtonSize::Compact)
                            .tooltip("Switch or create a branch")
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(crate::workspace::SwitchBranch), cx)
                            }),
                    )
                    .child(self.render_place(cx))
                    .child(div().flex_1())
                    .child(
                        div()
                            .w(rems_from_px(230.))
                            .min_w(rems_from_px(120.))
                            .child(self.filter.clone()),
                    )
                    .child(
                        IconButton::new("graph-head", IconName::Pin)
                            .size(ButtonSize::Compact)
                            .tooltip("Go to where you are")
                            .on_click(cx.listener(|this, _, _, cx| this.go_to_head(cx))),
                    )
                    .child(
                        Button::new("graph-fetch", "Fetch")
                            .icon(IconName::Refresh)
                            .size(ButtonSize::Compact)
                            .disabled(busy)
                            .on_click(move |_, _, cx| git.update(cx, |git, cx| git.fetch(cx))),
                    )
                    .child(
                        IconButton::new("graph-settings", IconName::Server)
                            .size(ButtonSize::Compact)
                            .tooltip("Remotes, author and Git configuration")
                            .on_click(cx.listener(|this, _, _, cx| this.show_settings(true, cx))),
                    )
                    .child(
                        IconButton::new("graph-options", IconName::Settings)
                            .size(ButtonSize::Compact)
                            .tooltip("Columns, branches and fetching")
                            .on_click(|event, window, cx| {
                                deploy_context_menu(event.position(), window, cx, |menu, _, cx| {
                                    options_menu(menu, cx)
                                })
                            }),
                    ),
            )
            .child(self.render_filters(cx))
            .child(self.render_columns(cx))
            .when(changes > 0 && self.file.is_none(), |this| {
                this.child(
                    h_flex()
                        .id("uncommitted")
                        .flex_none()
                        .h(ui::list_row_height(cx))
                        .cursor_pointer()
                        .hover(|style| style.bg(colors.element_hover))
                        .child(
                            div()
                                .w(px(self.graph_width()))
                                .flex_none()
                                .pl(px(4.))
                                .child(
                                    div()
                                        .size(px(9.))
                                        .rounded_full()
                                        .border_2()
                                        .border_color(colors.text_placeholder),
                                ),
                        )
                        .child(
                            div().px_2().child(
                                Label::new(format!("Uncommitted changes ({changes})"))
                                    .color(Color::Muted),
                            ),
                        )
                        .on_click(|_, window, cx| {
                            act(window, cx, |workspace, window, cx| {
                                workspace.show_source_control(window, cx)
                            })
                        }),
                )
            })
            .child(match (&self.issue, count) {
                (Some(issue), _) => div()
                    .flex_1()
                    .child(EmptyState::new(
                        IconName::AlertCircle,
                        "The history could not be read",
                        issue.clone(),
                    ))
                    .into_any_element(),
                (None, 0) => div()
                    .flex_1()
                    .child(EmptyState::new(
                        IconName::GitBranch,
                        "No commits",
                        "Nothing matches here yet.",
                    ))
                    .into_any_element(),
                _ => uniform_list(
                    "graph-rows",
                    count,
                    cx.processor(|this, range: Range<usize>, _, cx| this.render_rows(range, cx)),
                )
                .track_scroll(self.scroll.clone())
                .size_full()
                .into_any_element()
                .with_bar("graph-bar", &self.scroll)
                .into_any_element(),
            });
        div()
            .flex()
            .when(!beside, |this| this.flex_col())
            .size_full()
            .key_context("GitGraph")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &Cancel, _, cx| this.close_details(cx)))
            .on_action(cx.listener(|this, _: &crate::editor::Find, window, cx| {
                this.filter.read(cx).focus(window)
            }))
            .on_drag_move(cx.listener(|this, event, _, cx| this.resize(event, cx)))
            .bg(colors.editor)
            .child(list.when(!beside, |this| this.w_full()))
            .children(details)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(hash: &'static str, parents: &[&'static str]) -> Commit {
        Commit {
            hash: hash.into(),
            parents: parents.iter().map(|parent| (*parent).into()).collect(),
            author: "".into(),
            email: "".into(),
            time: 0,
            date: "".into(),
            refs: Vec::new(),
            subject: "".into(),
        }
    }

    #[test]
    fn merge_lanes() {
        let rows = lay_out(&[
            commit("m", &["a", "b"]),
            commit("b", &["c"]),
            commit("a", &["c"]),
            commit("c", &[]),
        ]);
        assert_eq!(
            rows[0],
            Lanes {
                node: 0,
                pass: vec![],
                join: vec![],
                fork: vec![0, 1]
            }
        );
        assert_eq!(
            rows[1],
            Lanes {
                node: 1,
                pass: vec![0],
                join: vec![1],
                fork: vec![1]
            }
        );
        assert_eq!(
            rows[2],
            Lanes {
                node: 0,
                pass: vec![1],
                join: vec![0],
                fork: vec![0]
            }
        );
        assert_eq!(
            rows[3],
            Lanes {
                node: 0,
                pass: vec![],
                join: vec![0, 1],
                fork: vec![]
            }
        );
    }

    #[test]
    fn name_status_records() {
        let files = parse_files("M\0a.rs\0R100\0old.rs\0new.rs\0D\0gone\0");
        assert_eq!(files[1], ('R', "new.rs".into(), Some("old.rs".into())));
        assert_eq!(files[2], ('D', "gone".into(), None));
    }
}
