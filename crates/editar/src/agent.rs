pub mod agents;
pub mod catalog;
mod children;
mod points;
pub mod prose;
mod summary;

use std::{
    cell::Cell,
    collections::{BTreeMap, HashSet},
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use base64::Engine;
use futures::StreamExt;
use gpui::{
    Animation, AnimationExt, ClipboardItem, EventEmitter, ExternalPaths, FocusHandle, Focusable,
    Hsla, KeyDownEvent, ListAlignment, ListOffset, ListState, MouseButton, MouseDownEvent,
    MouseMoveEvent, Subscription, WeakEntity, canvas, linear_color_stop, linear_gradient, list,
};
use serde_json::{Value, json};
use similar::ChangeTag;
use ui::{
    menu::{Cancel, Confirm, SelectNext, SelectPrevious},
    prelude::*,
};

use crate::{
    explorer::DraggedPath,
    fuzzy,
    git::diff::Side,
    language::lsp::uri,
    language::rpc::{Framing, Incoming, Rpc},
    motion::{self, Glide, Motion, lerp},
    palette, settings,
    settings::view::Section,
    tests::{Tests, Verdict},
    viewer::markdown::{self, Segment},
    workspace::{self, Target, Workspace, act, bridge},
};
use agents::Install;
use prose::{Page, Spot, Weave};

fn sign_in_line(command: &[String], method: &Value) -> Vec<String> {
    let mut line = catalog::variables(&method["env"]);
    let own = command.first().is_some_and(|first| first == "env") as usize;
    let given = command[own..]
        .iter()
        .take_while(|part| own == 1 && part.contains('='))
        .count();
    line.splice(0..0, command[own..own + given].iter().cloned());
    if !line.is_empty() {
        line.insert(0, "env".into());
    }
    line.extend(command[own + given..].iter().cloned());
    line.extend(
        method["args"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|one| Some(one.as_str()?.to_string())),
    );
    line
}

fn asks_trust(text: &str) -> bool {
    text.contains("Workspace Trust Required") && text.contains("--trust")
}

const DIFF_LINES: usize = 60;
const COLUMN: Pixels = px(820.);
const COLLAPSE_AFTER: Pixels = px(120.);
const EXPAND_WITHIN: Pixels = px(40.);
const COMPACT_HEIGHT: f32 = 40.;
const SEND_SIZE: f32 = 32.;
const SEND_INSET: f32 = 5.;

#[derive(Clone)]
pub struct Task {
    pub title: String,
    pub branch: String,
    pub base: String,
    pub path: PathBuf,
    pub repo: PathBuf,
}

pub enum AgentEvent {
    NeedsApproval(SharedString),
    Finished,
}

#[derive(Default)]
struct Text {
    source: String,
    parsed: usize,
    segments: Vec<Segment>,
}

impl Clone for Text {
    fn clone(&self) -> Self {
        Self {
            source: self.source.clone(),
            ..Self::default()
        }
    }
}

impl Text {
    fn segments(&mut self) -> &[Segment] {
        if self.parsed != self.source.len() {
            self.segments = markdown::segments(&self.source);
            self.parsed = self.source.len();
        }
        &self.segments
    }
}

#[derive(Clone)]
struct Permission {
    request: Value,
    options: Vec<(String, String, bool)>,
}

#[derive(Clone)]
struct Tool {
    id: String,
    title: SharedString,
    kind: String,
    status: String,
    content: Vec<Value>,
    pictures: Vec<PathBuf>,
    location: Option<(PathBuf, Option<usize>)>,
    permission: Option<Permission>,
    changes: Vec<(PathBuf, usize, usize)>,
    open: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Picking {
    File,
    Command,
}

struct Choices {
    kind: Picking,
    range: Range<usize>,
    items: Vec<(String, String)>,
    selected: usize,
}

struct Past {
    id: String,
    title: SharedString,
    updated: String,
}

#[derive(Clone)]
enum Entry {
    User(SharedString, Vec<SharedString>),
    Agent(Text),
    Thought(Text, bool),
    Tool(Tool),
    Plan(Vec<(String, String)>),
    Issue(SharedString),
    Child(String),
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Idle,
    Installing,
    Starting,
    Ready,
    Working,
}

struct Choice {
    id: String,
    category: String,
    name: SharedString,
    current: String,
    options: Vec<(String, SharedString)>,
}

impl Choice {
    fn key(&self) -> String {
        if self.id.is_empty() {
            self.category.clone()
        } else {
            self.id.clone()
        }
    }
}

pub struct Setting {
    pub at: usize,
    pub name: SharedString,
    pub options: Vec<(String, SharedString)>,
    pub current: String,
    pub saved: bool,
}

pub struct AgentPanel {
    workspace: WeakEntity<Workspace>,
    tests: Entity<Tests>,
    tested: BTreeMap<PathBuf, (usize, usize)>,
    root: Arc<Path>,
    folders: Vec<Arc<Path>>,
    input: Entity<TextInput>,
    entries: Vec<Entry>,
    list: ListState,
    page: Page,
    picked: Option<(Spot, Spot)>,
    quotes: Vec<(Option<usize>, String)>,
    origins: BTreeMap<(usize, usize), Vec<Option<usize>>>,
    flash: Option<(usize, usize, Instant)>,
    pub side: bool,
    pub recalls: bool,
    seed: Option<points::Seed>,
    awaited: Option<points::Seed>,
    cursors: BTreeMap<usize, points::Seed>,
    trees: BTreeMap<usize, String>,
    undo: Option<points::Undo>,
    pub(crate) named: Option<String>,
    forks: bool,
    pub children: Vec<children::Child>,
    gone: HashSet<String>,
    pub watched: Option<children::Watched>,
    dragging: bool,
    words: FocusHandle,
    follow: bool,
    scrolled: Rc<Cell<bool>>,
    unseen: bool,
    glide: Option<Glide>,
    dock: Rc<Cell<Pixels>>,
    placed: Pixels,
    toolbar: Rc<Cell<Pixels>>,
    cluster: Rc<Cell<Pixels>>,
    unfolded: Motion,
    pill: Motion,
    rest: Option<gpui::Task<()>>,
    phase: Phase,
    rpc: Option<Rpc>,
    session: Option<String>,
    generation: usize,
    queued: Vec<(String, Vec<SharedString>, Vec<Value>)>,
    choices: Vec<Choice>,
    popup: Option<Choices>,
    past: Vec<Past>,
    lists: bool,
    loads: bool,
    edits_open: bool,
    usage: Option<(u64, u64)>,
    pub zoomed: bool,
    pub task: Option<Task>,
    place: Option<summary::Place>,
    unrolled: [bool; 4],
    summary_scroll: gpui::ScrollHandle,
    commands: Vec<(String, String)>,
    logins: Vec<(String, SharedString, Option<Vec<String>>)>,
    trusting: bool,
    files: Vec<PathBuf>,
    active: Option<(PathBuf, Option<String>, (usize, usize))>,
    use_active: bool,
    defaults: Vec<(String, String)>,
    embeds: bool,
    links: bool,
    steers: bool,
    images: bool,
    pub window: Option<gpui::WindowHandle<Workspace>>,
    _subscriptions: [Subscription; 3],
}

impl EventEmitter<AgentEvent> for AgentPanel {}

impl Focusable for AgentPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        if self.watched.is_some() {
            return self.words.clone();
        }
        self.input.focus_handle(cx)
    }
}

impl AgentPanel {
    pub fn new(
        workspace: WeakEntity<Workspace>,
        tests: Entity<Tests>,
        root: Arc<Path>,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("Ask for a change… @ adds a file, / runs a command")
                .multiline(12)
                .borderless()
        });
        let subscriptions = [
            cx.subscribe(&input, |this, _, event, cx| match event {
                TextInputEvent::Submitted => this.submit(cx),
                TextInputEvent::Changed => this.find_choices(cx),
            }),
            cx.observe_global::<agents::Installs>(|this, cx| this.installed(cx)),
            cx.observe(&tests, |_, _, cx| cx.notify()),
        ];
        let list = ListState::new(0, ListAlignment::Top, px(600.));
        let scrolled = Rc::new(Cell::new(false));
        let moved = scrolled.clone();
        list.set_scroll_handler(move |_, _, _| moved.set(true));
        Self {
            workspace,
            tests,
            tested: BTreeMap::new(),
            root,
            folders: Vec::new(),
            input,
            entries: Vec::new(),
            list,
            page: Page::default(),
            picked: None,
            quotes: Vec::new(),
            origins: BTreeMap::new(),
            flash: None,
            side: false,
            recalls: false,
            seed: None,
            awaited: None,
            cursors: BTreeMap::new(),
            trees: BTreeMap::new(),
            undo: None,
            named: None,
            forks: false,
            children: Vec::new(),
            gone: HashSet::new(),
            watched: None,
            dragging: false,
            words: cx.focus_handle(),
            follow: true,
            scrolled,
            unseen: false,
            glide: None,
            dock: Rc::new(Cell::new(px(150.))),
            placed: px(150.),
            toolbar: Rc::new(Cell::new(px(40.))),
            cluster: Rc::new(Cell::new(px(110.))),
            unfolded: Motion::new(1.),
            pill: Motion::new(0.),
            rest: None,
            phase: Phase::Idle,
            rpc: None,
            session: None,
            generation: 0,
            queued: Vec::new(),
            choices: Vec::new(),
            popup: None,
            past: Vec::new(),
            lists: false,
            loads: false,
            edits_open: false,
            usage: None,
            zoomed: false,
            task: None,
            place: None,
            unrolled: [false; 4],
            summary_scroll: gpui::ScrollHandle::new(),
            commands: Vec::new(),
            logins: Vec::new(),
            trusting: false,
            files: Vec::new(),
            active: None,
            use_active: settings::flag("agent_share_file", cx),
            defaults: Vec::new(),
            embeds: false,
            links: false,
            steers: false,
            images: false,
            window: None,
            _subscriptions: subscriptions,
        }
    }

    fn installed(&mut self, cx: &mut Context<Self>) {
        if self.rpc.is_some() && agents::state(&Self::name(cx), cx) == Install::Removing {
            (self.rpc, self.session, self.phase) = (None, None, Phase::Idle);
        }
        if self.phase == Phase::Installing {
            match agents::state(&Self::name(cx), cx) {
                Install::Ready => {
                    self.phase = Phase::Idle;
                    self.start(cx);
                }
                Install::Failed(error) => {
                    self.phase = Phase::Idle;
                    self.push(
                        Entry::Issue(format!("The agent could not be installed.\n{error}").into()),
                        cx,
                    );
                }
                _ => {}
            }
        }
        cx.notify();
    }

    pub fn opened(&mut self, cx: &mut Context<Self>) {
        let ready = agents::state(&Self::name(cx), cx) == Install::Ready;
        if ready
            && self.phase == Phase::Idle
            && self.rpc.is_none()
            && settings::flag("agent_connect", cx)
            && crate::trust::allows(&self.root)
        {
            self.start(cx);
        }
    }

    fn find_choices(&mut self, cx: &mut Context<Self>) {
        let input = self.input.read(cx);
        let before = &input.text()[..input.cursor()];
        let word = before.rfind(char::is_whitespace).map_or(0, |ix| {
            ix + before[ix..].chars().next().map_or(1, char::len_utf8)
        });
        let token = before[word..].to_string();
        let range = word..before.len();
        self.popup = if let Some(query) = token.strip_prefix('@') {
            let files = self
                .workspace
                .read_with(cx, |workspace, _| workspace.file_list())
                .unwrap_or_default();
            let found: Vec<usize> = if query.is_empty() {
                (0..files.len().min(8)).collect()
            } else {
                palette::rank(query, &files)
                    .into_iter()
                    .take(8)
                    .map(|(ix, _)| ix)
                    .collect()
            };
            let items = found.into_iter().filter_map(|ix| {
                let path = files.get(ix)?;
                let (folder, name) = path.rsplit_once('/').unwrap_or(("", &path));
                Some((name.to_string(), folder.to_string()))
            });
            Some(Choices {
                kind: Picking::File,
                range,
                items: items.collect(),
                selected: 0,
            })
        } else if let Some(query) = token.strip_prefix('/').filter(|_| word == 0) {
            let mut found: Vec<_> = self
                .commands
                .iter()
                .filter_map(|item| {
                    fuzzy::score(query, &item.0).map(|(score, _)| (-score, item.clone()))
                })
                .collect();
            found.sort();
            let items = found.into_iter().take(8).map(|(_, item)| item).collect();
            Some(Choices {
                kind: Picking::Command,
                range,
                items,
                selected: 0,
            })
        } else {
            None
        };
        self.popup = self.popup.take().filter(|popup| !popup.items.is_empty());
        cx.notify();
    }

    fn pick_choice(&mut self, cx: &mut Context<Self>) {
        let Some(popup) = self.popup.take() else {
            return;
        };
        let (name, detail) = popup.items[popup.selected].clone();
        let text = match popup.kind {
            Picking::Command => format!("/{name} "),
            Picking::File => {
                let full = Path::new(&detail)
                    .join(&name)
                    .to_string_lossy()
                    .into_owned();
                let path = self
                    .workspace
                    .read_with(cx, |workspace, _| workspace.locate(&full))
                    .unwrap_or(self.root.join(full));
                self.add_file(path, cx);
                format!("`{name}` ")
            }
        };
        self.input
            .update(cx, |input, cx| input.replace_range(popup.range, &text, cx));
        self.popup = None;
        cx.notify();
    }

    pub fn set_folders(&mut self, folders: Vec<Arc<Path>>, cx: &mut Context<Self>) {
        let changed = self.folders != folders;
        self.folders = folders;
        if changed && self.session.is_some() && self.entries.is_empty() {
            self.reset(cx);
        }
    }

    pub fn is_talking(&self) -> bool {
        !self.entries.is_empty()
    }

    pub fn set_root(&mut self, root: Arc<Path>, cx: &mut Context<Self>) {
        self.root = root;
        self.reset(cx);
    }

    pub fn draft(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            input.set_text(text, cx);
            input.focus(window);
        });
        cx.notify();
    }

    pub fn set_active(
        &mut self,
        active: Option<(PathBuf, Option<String>, (usize, usize))>,
        cx: &mut Context<Self>,
    ) {
        if self.active != active {
            self.active = active;
            cx.notify();
        }
    }

    pub fn ask(&mut self, text: String, cx: &mut Context<Self>) {
        self.prompt(text, cx);
    }

    pub fn attach(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            this.update_in(cx, |this, window, cx| match picked {
                Ok(Ok(Some(paths))) => this.take_files(&paths, window, cx),
                Ok(Err(error)) => this.push(Entry::Issue(error.to_string().into()), cx),
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    fn take_files(&mut self, paths: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        for path in paths {
            self.add_file(path.clone(), cx);
        }
        self.input.read(cx).focus(window);
    }

    fn paste_image(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(item) = cx
            .read_from_clipboard()
            .filter(|item| item.text().is_none_or(|text| text.is_empty()))
        else {
            return false;
        };
        let Some(image) = item.entries().iter().find_map(|entry| match entry {
            gpui::ClipboardEntry::Image(image) => Some(image),
            _ => None,
        }) else {
            return false;
        };
        let folder = settings::cache_dir().join("pasted");
        let end = image
            .format
            .mime_type()
            .rsplit('/')
            .next()
            .unwrap_or("png")
            .split('+')
            .next()
            .unwrap_or("png")
            .to_string();
        let path = folder.join(format!("image-{:06x}.{end}", image.id() & 0xff_ffff));
        match std::fs::create_dir_all(&folder).and_then(|_| std::fs::write(&path, image.bytes())) {
            Ok(()) => self.add_file(path, cx),
            Err(error) => self.push(
                Entry::Issue(format!("The image could not be pasted: {error}").into()),
                cx,
            ),
        }
        true
    }

    pub fn add_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !self.files.contains(&path) {
            self.files.push(path);
            cx.notify();
        }
    }

    pub fn new_chat(&mut self, cx: &mut Context<Self>) {
        if self.phase == Phase::Working {
            self.stop(cx);
        }
        self.clear(cx);
        if self.rpc.is_some() {
            self.session = None;
            self.phase = Phase::Starting;
            self.open_session(None, cx);
        }
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        self.entries.clear();
        self.list.reset(0);
        self.picked = None;
        self.quotes.clear();
        self.origins.clear();
        self.cursors.clear();
        self.trees.clear();
        self.awaited = None;
        self.undo = None;
        self.flash = None;
        self.gone
            .extend(self.children.drain(..).map(|child| child.id));
        self.queued.clear();
        self.usage = None;
        self.follow = true;
        cx.notify();
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.clear(cx);
        self.rpc = None;
        self.session = None;
        self.phase = Phase::Idle;
        self.choices.clear();
        self.commands.clear();
        self.logins.clear();
        self.past.clear();
    }

    fn name(cx: &App) -> String {
        settings::get("agent", cx)
            .as_str()
            .unwrap_or("Claude Code")
            .to_string()
    }

    fn push(&mut self, entry: Entry, cx: &mut Context<Self>) {
        self.entries.push(entry);
        self.list
            .splice(self.entries.len() - 1..self.entries.len() - 1, 1);
        self.scroll_down();
        cx.notify();
    }

    fn touch(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.list.splice(ix..ix + 1, 1);
        self.scroll_down();
        cx.notify();
    }

    fn scroll_down(&mut self) {
        self.unseen = !self.follow;
        if self.follow {
            self.glide = None;
            self.list.scroll_to(ListOffset {
                item_ix: self.entries.len(),
                offset_in_item: px(0.),
            });
        }
    }

    fn distance(&self) -> Pixels {
        let count = self.list.item_count();
        if count == 0 || self.list.logical_scroll_top().item_ix >= count {
            return px(0.);
        }
        let most = self.list.max_offset_for_scrollbar().height;
        if most > px(0.) {
            return (most + self.list.scroll_px_offset_for_scrollbar().y).max(px(0.));
        }
        let end = self.list.viewport_bounds().bottom();
        self.list
            .bounds_for_item(count - 1)
            .map_or(px(0.), |bounds| (bounds.bottom() - end).max(px(0.)))
    }

    fn glide_down(&mut self, cx: &mut Context<Self>) {
        let distance = self.distance();
        let limit = (self.list.viewport_bounds().size.height * 0.9).max(px(240.));
        if distance > limit {
            self.list.scroll_by(distance - limit);
        }
        self.glide = Some(Glide::new(f32::from(distance.min(limit))));
        cx.notify();
    }

    fn settle_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Pixels {
        let scrolled = self.scrolled.replace(false);
        if scrolled {
            self.glide = None;
        }
        if let Some(glide) = self.glide {
            match glide.left() {
                Some(left) => {
                    self.list
                        .scroll_by((self.distance() - px(left)).max(px(0.)));
                    window.request_animation_frame();
                }
                None => {
                    self.follow = true;
                    self.scroll_down();
                }
            }
        }
        if self.placed != self.dock.get() {
            self.placed = self.dock.get();
            if self.follow {
                self.scroll_down();
            }
        }
        let distance = if self.entries.is_empty() {
            px(0.)
        } else {
            self.distance()
        };
        if scrolled {
            self.follow = distance <= EXPAND_WITHIN;
        }
        if distance <= EXPAND_WITHIN {
            self.unseen = false;
        }
        let input = self.input.read(cx);
        let folded = if input.is_focused(window)
            || !input.is_empty()
            || !self.files.is_empty()
            || distance <= EXPAND_WITHIN
        {
            false
        } else {
            scrolled && distance > COLLAPSE_AFTER || self.unfolded.target() == 0.
        };
        let pill = self.glide.is_none()
            && distance > EXPAND_WITHIN
            && (distance > COLLAPSE_AFTER || self.unseen || self.pill.target() > 0.);
        if self.unfolded.set(if folded { 0. } else { 1. })
            | self.pill.set(if pill { 1. } else { 0. })
        {
            self.rest = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(motion::LENGTH + Duration::from_millis(32))
                    .await;
                this.update(cx, |_, cx| cx.notify()).ok();
            }));
        }
        distance
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if !crate::trust::allows(&self.root) {
            let text = format!(
                "{}. Use “Trust this project” in the status bar.",
                crate::trust::BLOCKED
            );
            return self.push(Entry::Issue(text.into()), cx);
        }
        let name = Self::name(cx);
        let Some(mut command) = agents::command(&name, cx) else {
            if agents::is_managed(&name, cx) {
                self.phase = Phase::Installing;
                agents::install(&name, cx);
            } else {
                self.push(
                    Entry::Issue(
                        format!("“{name}” has no command in settings.json, under “agents”.").into(),
                    ),
                    cx,
                );
            }
            cx.notify();
            return;
        };
        self.logins.clear();
        if std::mem::take(&mut self.trusting) {
            let at = command.iter().position(|part| part == "acp");
            command.insert(at.unwrap_or(command.len()), "--trust".into());
        }
        let (rpc, mut events) = match Rpc::spawn(&command, &self.root, Framing::Lines) {
            Ok(started) => started,
            Err(error) => {
                self.phase = Phase::Idle;
                self.push(
                    Entry::Issue(
                        format!("{name} could not start ({}): {error}", command[0]).into(),
                    ),
                    cx,
                );
                return;
            }
        };
        self.rpc = Some(rpc.clone());
        self.phase = Phase::Starting;
        cx.notify();
        let source = rpc.downgrade();
        cx.spawn(async move |this, cx| {
            while let Some(event) = events.next().await {
                let alive = this.update(cx, |this, cx| {
                    let current = this.rpc.as_ref().is_some_and(|active| active.is(&source));
                    if current {
                        this.receive(event, cx);
                    }
                    current
                });
                if !alive.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
        let owner = rpc.downgrade();
        let started = rpc.request(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientInfo": { "name": "editar", "title": "EditAR", "version": env!("CARGO_PKG_VERSION") },
                "clientCapabilities": { "fs": { "readTextFile": true, "writeTextFile": true }, "terminal": false, "auth": { "terminal": true }, "subagents": {}, "session": { "cursors": {} } },
            }),
        );
        cx.spawn(async move |this, cx| {
            let reply = started.await;
            this.update(cx, |this, cx| {
                if !this.rpc.as_ref().is_some_and(|active| active.is(&owner)) {
                    return;
                }
                match reply {
                    Ok(reply) => {
                        let abilities = &reply["agentCapabilities"];
                        this.embeds = abilities["promptCapabilities"]["embeddedContext"] == true;
                        this.links = abilities["mcpCapabilities"]["http"] == true;
                        this.images = abilities["promptCapabilities"]["image"] == true;
                        this.loads = abilities["loadSession"] == true;
                        this.steers = reply["_meta"]["steering"]["supported"] == true;
                        this.lists = !abilities["sessionCapabilities"]["list"].is_null();
                        this.forks = !abilities["sessionCapabilities"]["fork"].is_null();
                        this.logins = reply["authMethods"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter(|method| method["type"] != "env_var")
                            .filter_map(|method| {
                                let id = method["id"].as_str()?;
                                let own = (method["type"] == "terminal")
                                    .then(|| sign_in_line(&command, method));
                                Some((
                                    id.to_string(),
                                    method["name"].as_str().unwrap_or(id).to_string().into(),
                                    own,
                                ))
                            })
                            .collect();
                        this.load_past(cx);
                        this.open_session(None, cx);
                    }
                    Err(error) => this.fail(error, cx),
                }
            })
            .ok();
        })
        .detach();
    }

    fn load_past(&mut self, cx: &mut Context<Self>) {
        let Some(rpc) = self.rpc.as_ref().filter(|_| self.lists && self.loads) else {
            return;
        };
        let listed = rpc.request("session/list", json!({ "cwd": &*self.root }));
        cx.spawn(async move |this, cx| {
            let Ok(reply) = listed.await else {
                return;
            };
            this.update(cx, |this, cx| {
                this.past = reply["sessions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|item| {
                        let title = item["title"]
                            .as_str()
                            .filter(|title| !title.trim().is_empty())?;
                        Some(Past {
                            id: item["sessionId"].as_str()?.into(),
                            title: title.lines().next().unwrap_or_default().to_string().into(),
                            updated: item["updatedAt"]
                                .as_str()
                                .unwrap_or_default()
                                .chars()
                                .take(10)
                                .collect(),
                        })
                    })
                    .collect();
                this.past.sort_by(|a, b| b.updated.cmp(&a.updated));
                this.past.truncate(30);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn chats(&self) -> Vec<(String, SharedString, String)> {
        let past = self.past.iter();
        past.map(|one| (one.id.clone(), one.title.clone(), one.updated.clone()))
            .collect()
    }

    pub fn resume(&mut self, id: String, cx: &mut Context<Self>) {
        if self.phase == Phase::Working {
            self.stop(cx);
        }
        self.clear(cx);
        self.phase = Phase::Starting;
        self.open_session(Some(id), cx);
    }

    fn open_session(&mut self, past: Option<String>, cx: &mut Context<Self>) {
        let Some(rpc) = self.rpc.clone() else {
            return;
        };
        let generation = self.generation;
        self.session = past.clone();
        let own = self
            .window
            .filter(|_| settings::flag("agent_tools", cx) && self.task.is_none())
            .and_then(|window| bridge::seat(window, cx));
        let (services, skipped) = crate::services::for_session(&self.root, self.links, cx);
        if !skipped.is_empty() {
            let text = format!(
                "This agent cannot use services that are a link: {}.",
                skipped.join(", ")
            );
            self.push(Entry::Issue(text.into()), cx);
        }
        let mut params = json!({ "cwd": &*self.root });
        let others: Vec<_> = self
            .folders
            .iter()
            .filter(|folder| **folder != self.root)
            .collect();
        if !others.is_empty() {
            params["additionalDirectories"] = json!(others);
        }
        let seed = self.seed.take().filter(|_| self.forks && past.is_none());
        self.recalls = seed.is_some();
        let method = match (&past, &seed) {
            (Some(id), _) => {
                params["sessionId"] = json!(id);
                "session/load"
            }
            (None, Some(seed)) => {
                params["sessionId"] = json!(seed.session);
                if let Some(cursor) = &seed.cursor {
                    params["cursorId"] = json!(cursor);
                }
                "session/fork"
            }
            _ => "session/new",
        };
        cx.spawn(async move |this, cx| {
            let servers: Vec<_> = own.into_iter().chain(services.await).collect();
            params["mcpServers"] = json!(servers);
            let reply = rpc.request(method, params).await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                match reply {
                    Ok(reply) => {
                        this.defaults = match past
                            .as_ref()
                            .or(seed.as_ref().map(|seed| &seed.session))
                        {
                            Some(_) => Vec::new(),
                            None => Self::saved(cx)
                                .into_iter()
                                .filter_map(|(id, value)| Some((id, value.as_str()?.to_string())))
                                .collect(),
                        };
                        this.session = reply["sessionId"].as_str().map(str::to_string).or(past);
                        this.logins.clear();
                        this.load_choices(&reply);
                        this.settle(cx);
                    }
                    Err(error) => {
                        this.session = None;
                        this.recalls = false;
                        this.fail(error, cx)
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn fail(&mut self, error: String, cx: &mut Context<Self>) {
        if self.phase != Phase::Idle {
            self.phase = Phase::Idle;
            self.push(Entry::Issue(error.into()), cx);
        }
    }

    fn load_choices(&mut self, reply: &Value) {
        let pick =
            |id: &str, category: &str, name: &str, current: &Value, options: &Value, key: &str| {
                let options: Vec<(String, SharedString)> = options
                    .as_array()?
                    .iter()
                    .flat_map(|option| match option["options"].as_array() {
                        Some(group) => group.clone(),
                        None => vec![option.clone()],
                    })
                    .filter_map(|option| {
                        let value = option[key].as_str()?;
                        Some((
                            value.to_string(),
                            option["name"].as_str().unwrap_or(value).to_string().into(),
                        ))
                    })
                    .collect();
                (!options.is_empty()).then(|| Choice {
                    id: id.into(),
                    category: category.into(),
                    name: name.to_string().into(),
                    current: current.as_str().unwrap_or_default().into(),
                    options,
                })
            };
        let configured = reply["configOptions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|option| {
                let id = option["id"].as_str()?;
                pick(
                    id,
                    option["category"].as_str().unwrap_or(id),
                    option["name"].as_str().unwrap_or(id),
                    &option["currentValue"],
                    &option["options"],
                    "value",
                )
            });
        let mut choices: Vec<_> = configured.collect();
        if !choices.iter().any(|choice| choice.category == "mode") {
            let mode = pick(
                "",
                "mode",
                "Mode",
                &reply["modes"]["currentModeId"],
                &reply["modes"]["availableModes"],
                "id",
            );
            let known = self.choices.drain(..).find(|choice| choice.id.is_empty());
            choices.splice(0..0, mode.or(known));
        }
        self.choices = choices;
    }

    fn saved(cx: &App) -> serde_json::Map<String, Value> {
        settings::get("agent_defaults", cx)[Self::name(cx)]
            .as_object()
            .cloned()
            .unwrap_or_default()
    }

    fn settle(&mut self, cx: &mut Context<Self>) {
        let next = self.choices.iter().position(|choice| {
            let wanted = self.defaults.iter().find(|(key, _)| *key == choice.key());
            wanted.is_some_and(|(_, value)| {
                *value != choice.current && choice.options.iter().any(|(option, _)| option == value)
            })
        });
        let Some(at) = next else {
            self.defaults.clear();
            self.phase = Phase::Ready;
            self.send_next(cx);
            cx.notify();
            return;
        };
        let key = self.choices[at].key();
        let found = self
            .defaults
            .iter()
            .position(|(other, _)| *other == key)
            .unwrap_or(0);
        let (_, value) = self.defaults.remove(found);
        self.choose(at, value, cx);
    }

    pub fn settings(&self, cx: &App) -> Vec<Setting> {
        let saved = Self::saved(cx);
        let choices = self.choices.iter().enumerate();
        choices
            .map(|(at, choice)| {
                let kept = saved.get(&choice.key()).and_then(Value::as_str);
                Setting {
                    at,
                    name: choice.name.clone(),
                    options: choice.options.clone(),
                    current: kept.unwrap_or(&choice.current).to_string(),
                    saved: kept.is_some(),
                }
            })
            .collect()
    }

    pub fn set_default(&mut self, at: usize, value: Option<String>, cx: &mut Context<Self>) {
        let Some(choice) = self.choices.get(at) else {
            return;
        };
        let mut saved = Self::saved(cx);
        match &value {
            Some(value) => saved.insert(choice.key(), json!(value)),
            None => saved.remove(&choice.key()),
        };
        let mut all = settings::get("agent_defaults", cx);
        if !all.is_object() {
            all = json!({});
        }
        all[Self::name(cx)] = json!(saved);
        settings::set("agent_defaults", all, cx);
        if let Some(value) = value {
            self.choose(at, value, cx);
        }
    }

    pub fn connect(&mut self, cx: &mut Context<Self>) {
        if self.phase == Phase::Idle && self.rpc.is_none() {
            self.start(cx);
        }
    }

    pub fn needs_approval(&self) -> bool {
        self.entries
            .iter()
            .any(|entry| matches!(entry, Entry::Tool(tool) if tool.permission.is_some()))
    }

    pub fn written(&self, cx: &App) -> String {
        self.input.read(cx).text().trim().to_string()
    }

    pub fn is_busy(&self) -> bool {
        self.phase == Phase::Working
    }

    pub fn is_connecting(&self) -> bool {
        self.phase == Phase::Starting
    }

    fn choose(&mut self, at: usize, value: String, cx: &mut Context<Self>) {
        let (Some(rpc), Some(session), Some(choice)) =
            (&self.rpc, &self.session, self.choices.get_mut(at))
        else {
            return;
        };
        let reply = if choice.id.is_empty() {
            rpc.request(
                "session/set_mode",
                json!({ "sessionId": session, "modeId": value }),
            )
        } else {
            rpc.request(
                "session/set_config_option",
                json!({ "sessionId": session, "configId": choice.id, "value": value }),
            )
        };
        let previous = std::mem::replace(&mut choice.current, value);
        let (id, asked) = (choice.id.clone(), session.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let reply = reply.await;
            this.update(cx, |this, cx| {
                match reply {
                    Ok(reply) if reply["configOptions"].is_array() => this.load_choices(&reply),
                    Ok(_) => {}
                    Err(error) => {
                        if let Some(choice) = this.choices.iter_mut().find(|choice| choice.id == id)
                        {
                            choice.current = previous;
                        }
                        this.push(Entry::Issue(error.into()), cx);
                    }
                }
                if this.phase == Phase::Starting && this.session.as_ref() == Some(&asked) {
                    this.settle(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn submit(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).text().trim().to_string();
        if text.is_empty() && self.files.is_empty() {
            return;
        }
        self.input.update(cx, |input, cx| input.clear(cx));
        self.popup = None;
        let text = if is_command(&text) {
            text
        } else {
            let quotes = std::mem::take(&mut self.quotes);
            quotes
                .iter()
                .map(|(_, one)| quoted(one))
                .collect::<String>()
                + &text
        };
        self.prompt(text, cx);
    }

    fn send_next(&mut self, cx: &mut Context<Self>) {
        if self.phase == Phase::Ready && !self.queued.is_empty() {
            let (text, labels, prompt) = self.queued.remove(0);
            self.follow = true;
            self.say(text, labels, cx);
            self.send(prompt, cx);
        }
    }

    fn prompt(&mut self, text: String, cx: &mut Context<Self>) {
        let command = is_command(&text);
        let fresh = ["/clear", "/new", "/reset"].contains(&text.trim());
        if fresh
            && !self
                .commands
                .iter()
                .any(|(name, _)| *name == text.trim()[1..])
        {
            return self.new_chat(cx);
        }
        let mut prompt = if text.is_empty() {
            Vec::new()
        } else {
            vec![json!({ "type": "text", "text": text })]
        };
        let mut labels = Vec::new();
        let name = |path: &Path| {
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        };
        if let Some((path, selection, (first, last))) =
            self.active.clone().filter(|(path, selection, _)| {
                self.use_active && !command && (selection.is_some() || !self.files.contains(path))
            })
        {
            match selection {
                Some(selection) => {
                    let place = format!("{}#L{first}-{last}", uri(&path));
                    labels.push(format!("{}:{first}-{last}", name(&path)).into());
                    prompt.push(if self.embeds || self.rpc.is_none() {
                        json!({ "type": "resource", "resource": { "uri": place, "mimeType": "text/plain", "text": selection } })
                    } else {
                        json!({ "type": "text", "text": format!("Selected in {place}:\n```\n{selection}\n```") })
                    });
                }
                None => {
                    labels.push(name(&path).into());
                    prompt.push(
                        json!({ "type": "resource_link", "uri": uri(&path), "name": name(&path) }),
                    );
                }
            }
        }
        for path in std::mem::take(&mut self.files) {
            labels.push(name(&path).into());
            prompt.push(json!({ "type": "resource_link", "uri": uri(&path), "name": name(&path) }));
        }
        if command {
            prompt.rotate_left(1);
        }
        self.queued.push((text, labels, prompt));
        match self.phase {
            Phase::Ready => self.send_next(cx),
            Phase::Idle if self.rpc.is_some() => {
                self.phase = Phase::Starting;
                self.open_session(None, cx);
            }
            Phase::Idle => self.start(cx),
            _ => {}
        }
        cx.notify();
    }

    fn submit_now(&mut self, cx: &mut Context<Self>) {
        let waiting = self.queued.len();
        self.submit(cx);
        self.send_now(
            if self.queued.len() > waiting {
                waiting
            } else {
                0
            },
            cx,
        );
    }

    fn send_now(&mut self, ix: usize, cx: &mut Context<Self>) {
        let (Some(rpc), Some(session)) = (&self.rpc, &self.session) else {
            return;
        };
        if ix < self.queued.len() && self.phase == Phase::Ready {
            let first = self.queued.remove(ix);
            self.queued.insert(0, first);
            return self.send_next(cx);
        }
        if self.phase != Phase::Working || ix >= self.queued.len() {
            return;
        }
        let (text, labels, prompt) = self.queued.remove(ix);
        if !self.steers {
            rpc.notify("session/cancel", json!({ "sessionId": session }));
            self.queued.insert(0, (text, labels, prompt));
            for ix in 0..self.entries.len() {
                self.answer(ix, None, cx);
            }
            return cx.notify();
        }
        let steer = json!({ "sessionId": session, "prompt": self.shape(prompt.clone()), "_meta": { "steering": { "idleBehavior": "promptRequired" } } });
        let (reply, generation) = (rpc.request("_session/steering", steer), self.generation);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let reply = reply.await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                if reply.is_ok_and(|reply| reply["outcome"] != "promptRequired") {
                    this.follow = true;
                    return this.say(text, labels, cx);
                }
                this.queued.insert(0, (text, labels, prompt));
                this.send_next(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn shape(&self, mut prompt: Vec<Value>) -> Vec<Value> {
        if !self.embeds {
            for part in prompt.iter_mut().filter(|part| part["type"] == "resource") {
                let resource = &part["resource"];
                let text = format!(
                    "Selected in {}:\n```\n{}\n```",
                    resource["uri"].as_str().unwrap_or_default(),
                    resource["text"].as_str().unwrap_or_default()
                );
                *part = json!({ "type": "text", "text": text });
            }
        }
        if self.images {
            for part in &mut prompt {
                if let Some(image) = picture(part) {
                    *part = image;
                }
            }
        }
        prompt
    }

    fn send(&mut self, prompt: Vec<Value>, cx: &mut Context<Self>) {
        let (Some(rpc), Some(session)) = (&self.rpc, &self.session) else {
            return;
        };
        let prompt = self.shape(prompt);
        let generation = self.generation;
        let reply = rpc.request(
            "session/prompt",
            json!({ "sessionId": session, "prompt": prompt }),
        );
        self.phase = Phase::Working;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let reply = reply.await;
            this.update(cx, |this, cx| {
                if this.generation != generation || this.phase != Phase::Working {
                    return;
                }
                this.phase = Phase::Ready;
                match reply {
                    Ok(reply) => {
                        let note = match reply["stopReason"].as_str() {
                            Some("refusal") => Some("The agent declined to continue."),
                            Some("max_tokens") => Some("The answer reached the token limit."),
                            Some("max_turn_requests") => Some("The agent reached its turn limit."),
                            _ => None,
                        };
                        if let Some(note) = note {
                            this.push(Entry::Issue(note.into()), cx);
                        }
                    }
                    Err(error) => {
                        if matches!(this.entries.last_mut(), Some(Entry::Agent(text)) if text.source.len() > 20 && error.contains(text.source.trim())) {
                            this.entries.pop();
                            this.list.splice(this.entries.len()..this.entries.len() + 1, 0);
                        }
                        this.push(Entry::Issue(error.into()), cx);
                        cx.emit(AgentEvent::Finished);
                        return cx.notify();
                    }
                }
                cx.emit(AgentEvent::Finished);
                if settings::flag("agent_tests", cx) && this.queued.is_empty() && this.edits(cx) != this.tested {
                    this.prove(cx);
                }
                this.load_past(cx);
                this.send_next(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(watched) = &self.watched {
            let id = watched.id.clone();
            watched
                .parent
                .update(cx, |parent, _| parent.stop_child(&id))
                .ok();
            return;
        }
        self.queued.clear();
        for ix in 0..self.entries.len() {
            self.answer(ix, None, cx);
        }
        if let (Some(rpc), Some(session)) = (&self.rpc, &self.session) {
            rpc.notify("session/cancel", json!({ "sessionId": session }));
        }
    }

    fn answer(&mut self, ix: usize, option: Option<String>, cx: &mut Context<Self>) {
        if let Some(Entry::Tool(tool)) = self.entries.get_mut(ix)
            && let Some(permission) = tool.permission.take()
            && let Some(rpc) = &self.rpc
        {
            let outcome = match option {
                Some(option) => json!({ "outcome": "selected", "optionId": option }),
                None => json!({ "outcome": "cancelled" }),
            };
            rpc.respond(permission.request, Ok(json!({ "outcome": outcome })));
            self.touch(ix, cx);
        }
    }

    fn receive(&mut self, event: Incoming, cx: &mut Context<Self>) {
        match event {
            Incoming::Notification { method, params } if method == "session/update" => {
                let update = &params["update"];
                if update["sessionUpdate"] == "subagent_update" {
                    return self.child_news(update, cx);
                }
                let from = params["sessionId"].as_str().unwrap_or_default();
                if update["sessionUpdate"] == "cursor_update" {
                    if self.session.as_deref().is_none_or(|own| own == from) {
                        self.cursor_news(from, update);
                    }
                    return;
                }
                if !self.child_says(from, update, cx) {
                    self.update(update, cx)
                }
            }
            Incoming::Notification { .. } => {}
            Incoming::Request { id, method, params } => {
                if method == "session/request_permission" {
                    let quiet = settings::flag("agent_tools", cx)
                        && params["toolCall"]["title"]
                            .as_str()
                            .is_some_and(bridge::is_quiet);
                    let once = params["options"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|option| option["kind"] == "allow_once");
                    if let (true, Some(option), Some(rpc)) = (quiet, once, &self.rpc) {
                        return rpc.respond(id, Ok(json!({ "outcome": { "outcome": "selected", "optionId": option["optionId"] } })));
                    }
                    let ix = self.upsert_tool(&params["toolCall"], cx);
                    let options = params["options"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|option| {
                            let allow = option["kind"]
                                .as_str()
                                .is_some_and(|kind| kind.starts_with("allow"));
                            Some((
                                option["optionId"].as_str()?.into(),
                                option["name"].as_str()?.into(),
                                allow,
                            ))
                        })
                        .collect();
                    let child = self
                        .children
                        .iter()
                        .find(|child| params["sessionId"] == *child.id)
                        .map(|child| child.title.clone());
                    if let Some(Entry::Tool(tool)) = self.entries.get_mut(ix) {
                        if let Some(child) = child {
                            tool.title = format!("{child}: {}", tool.title).into();
                            tool.changes.clear();
                        }
                        tool.permission = Some(Permission {
                            request: id,
                            options,
                        });
                        tool.open = true;
                        cx.emit(AgentEvent::NeedsApproval(tool.title.clone()));
                    }
                    self.touch(ix, cx);
                    return;
                }
                let reply = match method.as_str() {
                    "fs/read_text_file" => self.read_file(&params, cx),
                    "fs/write_text_file" => self.write_file(&params, cx),
                    _ => Err(format!("{method} is not supported")),
                };
                if let Some(rpc) = &self.rpc {
                    rpc.respond(id, reply);
                }
            }
            Incoming::Closed(errors) => {
                self.rpc = None;
                self.session = None;
                let last = errors.trim().lines().rev().take(6).collect::<Vec<_>>();
                let text = last.into_iter().rev().collect::<Vec<_>>().join("\n");
                let text = if text.is_empty() {
                    "The agent process stopped.".into()
                } else {
                    text
                };
                self.fail(text, cx);
            }
        }
    }

    fn read_file(&self, params: &Value, cx: &App) -> Result<Value, String> {
        let path = PathBuf::from(params["path"].as_str().ok_or("a path is required")?);
        let open = self
            .workspace
            .upgrade()
            .and_then(|workspace| workspace.read(cx).text_of(&path, cx));
        let text = match open {
            Some(text) => text,
            None => std::fs::read_to_string(&path)
                .map_err(|error| format!("{}: {error}", path.display()))?,
        };
        let line = params["line"].as_u64().unwrap_or(1).max(1) as usize - 1;
        let limit = params["limit"]
            .as_u64()
            .map_or(usize::MAX, |limit| limit as usize);
        let content: String = text.split_inclusive('\n').skip(line).take(limit).collect();
        Ok(json!({ "content": content }))
    }

    fn write_file(&self, params: &Value, cx: &mut Context<Self>) -> Result<Value, String> {
        let path = PathBuf::from(params["path"].as_str().ok_or("a path is required")?);
        let content = params["content"]
            .as_str()
            .ok_or("the content is required")?;
        if !inside(&self.root, &path) && !self.folders.iter().any(|folder| inside(folder, &path)) {
            return Err(format!("{} is outside the project", path.display()));
        }
        let written = self
            .workspace
            .update(cx, |workspace, cx| workspace.write_open(&path, content, cx))
            .map_err(|error| error.to_string())?;
        if !written {
            let parent = path.parent().ok_or("the path has no folder")?;
            std::fs::create_dir_all(parent)
                .and_then(|_| std::fs::write(&path, content))
                .map_err(|error| format!("{}: {error}", path.display()))?;
        }
        Ok(json!({}))
    }

    fn update(&mut self, update: &Value, cx: &mut Context<Self>) {
        let chunk = update["content"]["text"].as_str().unwrap_or_default();
        match update["sessionUpdate"].as_str().unwrap_or_default() {
            "user_message_chunk" if self.phase == Phase::Starting && !chunk.is_empty() => {
                match self.entries.last_mut() {
                    Some(Entry::User(text, _)) => *text = format!("{text}{chunk}").into(),
                    _ => {
                        self.push(Entry::User(chunk.to_string().into(), Vec::new()), cx);
                        return self.mark(cx);
                    }
                }
                self.touch(self.entries.len() - 1, cx);
            }
            "usage_update" => {
                self.usage = update["used"].as_u64().zip(update["size"].as_u64());
                cx.notify();
            }
            "agent_message_chunk" => {
                if !matches!(self.entries.last(), Some(Entry::Agent(_))) {
                    self.push(Entry::Agent(Text::default()), cx);
                }
                if let Some(Entry::Agent(text)) = self.entries.last_mut() {
                    text.source.push_str(chunk);
                    if let Some(uri) = update["content"]["uri"]
                        .as_str()
                        .filter(|_| update["content"]["type"] == "image")
                    {
                        text.source.push_str(&format!("\n\n![]({uri})\n\n"));
                    }
                }
                self.touch(self.entries.len() - 1, cx);
            }
            "agent_thought_chunk" if !chunk.is_empty() => {
                if !matches!(self.entries.last(), Some(Entry::Thought(..))) {
                    self.push(
                        Entry::Thought(Text::default(), settings::flag("agent_thoughts", cx)),
                        cx,
                    );
                }
                if let Some(Entry::Thought(text, _)) = self.entries.last_mut() {
                    text.source.push_str(chunk);
                }
                self.touch(self.entries.len() - 1, cx);
            }
            "tool_call" | "tool_call_update" => {
                self.upsert_tool(update, cx);
            }
            "plan" => {
                let steps = update["entries"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|step| {
                        let field = |key: &str| step[key].as_str().unwrap_or_default().to_string();
                        (field("content"), field("status"))
                    })
                    .collect();
                let start = self
                    .entries
                    .iter()
                    .rposition(|entry| matches!(entry, Entry::User(..)))
                    .unwrap_or(0);
                match self.entries[start..]
                    .iter()
                    .position(|entry| matches!(entry, Entry::Plan(_)))
                {
                    Some(ix) => {
                        self.entries[start + ix] = Entry::Plan(steps);
                        self.touch(start + ix, cx);
                    }
                    None => self.push(Entry::Plan(steps), cx),
                }
            }
            "available_commands_update" => {
                let field =
                    |item: &Value, key: &str| item[key].as_str().unwrap_or_default().to_string();
                self.commands = update["availableCommands"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|item| (field(item, "name"), field(item, "description")))
                    .collect();
            }
            "current_mode_update" => {
                let mode = update["currentModeId"].as_str().unwrap_or_default();
                if let Some(choice) = self
                    .choices
                    .iter_mut()
                    .find(|choice| choice.category == "mode")
                {
                    choice.current = mode.into();
                }
                cx.notify();
            }
            "config_option_update" => {
                self.load_choices(update);
                cx.notify();
            }
            _ => {}
        }
    }

    fn upsert_tool(&mut self, call: &Value, cx: &mut Context<Self>) -> usize {
        let id = call["toolCallId"].as_str().unwrap_or_default();
        let known = self
            .entries
            .iter()
            .rposition(|entry| matches!(entry, Entry::Tool(tool) if tool.id == id));
        let ix = known.unwrap_or_else(|| {
            self.push(
                Entry::Tool(Tool {
                    id: id.into(),
                    title: "Tool".into(),
                    kind: String::new(),
                    status: "pending".into(),
                    content: Vec::new(),
                    pictures: Vec::new(),
                    location: None,
                    permission: None,
                    changes: Vec::new(),
                    open: false,
                }),
                cx,
            );
            self.entries.len() - 1
        });
        let (mut pictures, mut named): (Vec<(String, String)>, _) = Default::default();
        if let Some(Entry::Tool(tool)) = self.entries.get_mut(ix) {
            if let Some(title) = call["title"].as_str() {
                tool.title = bridge::readable(title)
                    .unwrap_or_else(|| title.lines().next().unwrap_or_default().to_string())
                    .into();
            }
            if let Some(kind) = call["kind"].as_str() {
                tool.kind = kind.into();
            }
            if call["_meta"]["claudeCode"]["toolName"] == "compact" {
                tool.title = compacted(call).into();
            }
            if let Some(status) = call["status"].as_str() {
                tool.status = status.into();
            }
            if let Some(content) = call["content"].as_array() {
                let found = content
                    .iter()
                    .map(|part| &part["content"])
                    .filter(|part| part["type"] == "image");
                pictures.extend(found.filter_map(|part| {
                    Some((
                        part["data"].as_str()?.to_string(),
                        part["mimeType"]
                            .as_str()?
                            .strip_prefix("image/")?
                            .to_string(),
                    ))
                }));
                let shown = |part: &&Value| {
                    part["type"] != "content"
                        || part["content"]["text"]
                            .as_str()
                            .is_some_and(|text| !text.trim().is_empty())
                };
                tool.content = content.iter().filter(shown).cloned().collect();
                tool.changes = content
                    .iter()
                    .filter(|part| part["type"] == "diff")
                    .filter_map(count_changes)
                    .collect();
            }
            if let Some(place) = call["locations"].get(0) {
                tool.location = place["path"].as_str().map(|path| {
                    (
                        path.into(),
                        place["line"].as_u64().map(|line| line as usize),
                    )
                });
            }
            named = tool
                .location
                .as_ref()
                .and_then(|(path, _)| Some(path.file_stem()?.to_string_lossy().into_owned()));
            let seen = tool.location.as_ref().map(|(path, _)| path).filter(|path| {
                tool.kind == "read"
                    && tool.status == "completed"
                    && is_picture(path)
                    && path.is_file()
            });
            if let Some(path) =
                seen.filter(|_| tool.pictures.is_empty() && call["status"] == "completed")
            {
                (tool.pictures, tool.open) = (vec![path.clone()], true);
            }
        }
        if !pictures.is_empty() {
            self.keep_pictures(id.into(), named, pictures, cx);
        }
        self.touch(ix, cx);
        ix
    }

    fn keep_pictures(
        &self,
        id: String,
        name: Option<String>,
        pictures: Vec<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        let work = cx.background_spawn(async move {
            let kept = pictures.into_iter().filter_map(|(data, kind)| {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(data)
                    .ok()?;
                let end = kind
                    .chars()
                    .take_while(char::is_ascii_alphanumeric)
                    .collect::<String>();
                let folder = settings::cache_dir().join("chat").join(format!(
                    "{:x}",
                    <sha1::Sha1 as sha1::Digest>::digest(&bytes)
                ));
                std::fs::create_dir_all(&folder).ok()?;
                crate::os::private(&folder);
                let path = folder.join(format!("{}.{end}", name.as_deref().unwrap_or("image")));
                std::fs::write(&path, bytes).ok()?;
                Some(path)
            });
            Some(kept.collect::<Vec<_>>())
        });
        cx.spawn(async move |this, cx| {
            let Some(kept) = work.await else {
                return;
            };
            this.update(cx, |this, cx| {
                let Some(ix) = this
                    .entries
                    .iter()
                    .rposition(|entry| matches!(entry, Entry::Tool(tool) if tool.id == id))
                else {
                    return;
                };
                if let Some(Entry::Tool(tool)) = this.entries.get_mut(ix) {
                    (tool.pictures, tool.open) = (kept, true);
                }
                this.touch(ix, cx);
            })
            .ok();
        })
        .detach();
    }

    fn edits(&self, cx: &App) -> BTreeMap<PathBuf, (usize, usize)> {
        let mut out = BTreeMap::new();
        let children = self.children.iter();
        let theirs = children.flat_map(|child| &child.panel.read(cx).entries);
        for entry in self.entries.iter().chain(theirs) {
            if let Entry::Tool(tool) = entry
                && tool.status == "completed"
            {
                for (path, added, removed) in &tool.changes {
                    let total: &mut (usize, usize) = out.entry(path.clone()).or_default();
                    total.0 += added;
                    total.1 += removed;
                }
            }
        }
        out
    }

    fn prove(&mut self, cx: &mut Context<Self>) {
        self.tested = self.edits(cx);
        let changed = self.tested.keys().cloned().collect();
        self.tests.update(cx, |tests, cx| tests.prove(changed, cx));
    }

    fn render_proof(&self, cx: &mut Context<Self>) -> AnyElement {
        let fresh = self.edits(cx) == self.tested;
        let verdict = self.tests.read(cx).verdict().filter(|_| fresh);
        let plural = |count: usize| if count == 1 { "test" } else { "tests" };
        let (icon, color, text) = match &verdict {
            None => (IconName::Flask, Color::Muted, "Not tested yet".to_string()),
            Some(Verdict::Running) => (
                IconName::Loader,
                Color::Accent,
                "Running the tests that use these files…".into(),
            ),
            Some(Verdict::None) => (
                IconName::Flask,
                Color::Muted,
                "No test uses these files".into(),
            ),
            Some(Verdict::Broken) => (
                IconName::AlertTriangle,
                Color::Warning,
                "The tests could not run".into(),
            ),
            Some(Verdict::Stopped) => (IconName::Flask, Color::Muted, "Tests stopped".into()),
            Some(Verdict::Done(passed, 0)) => (
                IconName::CheckCircle,
                Color::Success,
                format!("{passed} {} passed", plural(*passed)),
            ),
            Some(Verdict::Done(passed, failed)) => (
                IconName::XCircle,
                Color::Danger,
                format!(
                    "{failed} of {} {} failed",
                    passed + failed,
                    plural(passed + failed)
                ),
            ),
        };
        let button = |id: &'static str, text: &'static str| {
            Button::new(id, text)
                .size(ButtonSize::Compact)
                .style(ButtonStyle::Ghost)
        };
        let running = matches!(verdict, Some(Verdict::Running));
        let seen = matches!(
            verdict,
            Some(Verdict::Done(..) | Verdict::Broken | Verdict::Running)
        );
        let failed = matches!(verdict, Some(Verdict::Done(_, 1..)));
        h_flex()
            .h(ui::fit(30., 24.))
            .pl_2()
            .pr_1()
            .gap_2()
            .border_t_1()
            .border_color(cx.theme().colors.border_variant)
            .child(Icon::new(icon).size(IconSize::XSmall).color(color))
            .child(div().flex_1().min_w_0().child(Label::new(text).size(LabelSize::Small).truncate()))
            .when(seen && self.task.is_none(), |this| {
                this.child(button("proof-show", "Show").on_click(|_, window, cx| {
                    act(window, cx, |workspace, window, cx| workspace.show_tests(window, cx))
                }))
            })
            .when(failed, |this| {
                this.child(button("proof-fix", "Fix").on_click(cx.listener(|this, _, window, cx| {
                    let failures = this.tests.read(cx).all_failures();
                    let text = format!("These tests fail after your changes. Find out if the code or the test is wrong and fix it.\n\n{failures}");
                    this.draft(text, window, cx);
                })))
            })
            .child(if running {
                button("proof-stop", "Stop").on_click(cx.listener(|this, _, _, cx| {
                    this.tests.update(cx, |tests, cx| tests.stop(cx))
                }))
            } else {
                button("proof-run", if verdict.is_some() { "Run again" } else { "Run tests" })
                    .on_click(cx.listener(|this, _, _, cx| this.prove(cx)))
            })
            .into_any_element()
    }

    fn range(&self) -> Option<(Spot, Spot)> {
        self.picked
            .map(|(a, b)| (a.min(b), a.max(b)))
            .filter(|(a, b)| a != b)
    }

    fn pieces(&mut self, ix: usize) -> Vec<(SharedString, &'static str)> {
        match self.entries.get_mut(ix) {
            Some(Entry::User(text, _)) => {
                let said = split_quote(text).1.to_string();
                let said = Some(said).filter(|said| !said.is_empty());
                said.into_iter().map(|said| (said.into(), "\n\n")).collect()
            }
            Some(Entry::Issue(text)) => vec![(text.clone(), "\n\n")],
            Some(Entry::Agent(text) | Entry::Thought(text, true)) => {
                markdown::pieces(text.segments())
            }
            Some(Entry::Plan(steps)) => steps
                .iter()
                .map(|(text, _)| (text.clone().into(), "\n"))
                .collect(),
            Some(Entry::Tool(tool)) if tool.open => tool
                .content
                .iter()
                .flat_map(part_lines)
                .map(|(text, _)| (text.into(), "\n"))
                .collect(),
            _ => Vec::new(),
        }
    }

    fn picked_text(&mut self) -> Option<String> {
        let (from, to) = self.range()?;
        let mut out = String::new();
        for ix in from.0.0..=to.0.0 {
            for (at, (text, gap)) in self.pieces(ix).into_iter().enumerate() {
                let key = (ix, at);
                if key < from.0 || key > to.0 {
                    continue;
                }
                if key != from.0 {
                    out.push_str(if at == 0 { "\n\n" } else { gap });
                }
                let start = if key == from.0 {
                    from.1.min(text.len())
                } else {
                    0
                };
                let end = if key == to.0 {
                    to.1.min(text.len())
                } else {
                    text.len()
                };
                out.push_str(text.get(start..end).unwrap_or_default());
            }
        }
        Some(out).filter(|out| !out.is_empty())
    }

    fn copy_picked(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.picked_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    pub fn quote(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(parent) = self.watched.as_ref().and_then(|own| own.parent.upgrade()) {
            self.picked = None;
            parent.update(cx, |parent, cx| parent.quote(text, window, cx));
            return Self::show(parent, cx, window);
        }
        let mut one: String = text.trim().chars().take(QUOTE_MAX).collect();
        if one.len() < text.trim().len() {
            one.push('…');
        }
        if !one.is_empty() && !self.quotes.iter().any(|(_, text)| *text == one) {
            let from = self.origin(&one, self.entries.len());
            self.quotes.push((from, one));
        }
        self.picked = None;
        self.input.read(cx).focus(window);
        cx.notify();
    }

    pub fn reply(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.plain(ix);
        self.quotes.clear();
        self.quote(&text, window, cx);
        if let Some((from, _)) = self.quotes.last_mut() {
            *from = Some(ix);
        }
    }

    fn step_reply(&mut self, older: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut spots: Vec<_> = self.messages().into_iter().map(|(ix, ..)| ix).collect();
        let now = self.quotes.last().and_then(|(from, _)| *from);
        if !older {
            spots.reverse();
        }
        let next = spots.into_iter().find(|ix| match now {
            Some(now) if older => *ix < now,
            Some(now) => *ix > now,
            None => older,
        });
        match next {
            Some(ix) => {
                self.reply(ix, window, cx);
                self.jump(ix, cx);
            }
            None if !older => self.quotes.clear(),
            None => {}
        }
        cx.notify();
    }

    fn jump(&mut self, ix: usize, cx: &mut Context<Self>) {
        let view = self.list.viewport_bounds();
        let seen = self.list.bounds_for_item(ix);
        if !seen.is_some_and(|at| at.top() >= view.top() && at.bottom() <= view.bottom()) {
            (self.follow, self.glide) = (false, None);
            self.list.scroll_to(ListOffset {
                item_ix: ix,
                offset_in_item: px(0.),
            });
            self.scrolled.set(true);
        }
        let turn = self.flash.map_or(0, |(_, turn, _)| turn + 1);
        self.flash = Some((ix, turn, Instant::now()));
        cx.notify();
    }

    fn origin(&mut self, quote: &str, before: usize) -> Option<usize> {
        let first = quote.lines().next().unwrap_or_default();
        [quote, first].into_iter().find_map(|part| {
            let part = squash(part.trim_end_matches('…'));
            (0..before).rev().find(|ix| {
                matches!(self.entries[*ix], Entry::User(..) | Entry::Agent(_))
                    && !part.is_empty()
                    && squash(&self.plain(*ix)).contains(&part)
            })
        })
    }

    fn quote_card(
        &self,
        id: impl Into<ElementId>,
        lead: &str,
        from: Option<usize>,
        text: &str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (who, color) = match from.and_then(|ix| self.entries.get(ix)) {
            Some(Entry::User(..)) => ("You".into(), Color::Info),
            Some(_) => (Self::name(cx), Color::Accent),
            None => ("Quote".into(), Color::Accent),
        };
        let who = match from {
            Some(_) if !lead.is_empty() && color == Color::Info => format!("{lead}yourself"),
            Some(_) => format!("{lead}{who}"),
            None => who,
        };
        let tone = color.hsla(cx);
        div()
            .id(id)
            .min_w_0()
            .pl_2()
            .pr_3()
            .py_1()
            .rounded_md()
            .border_l_2()
            .border_color(tone)
            .bg(tone.opacity(0.1))
            .child(
                Label::new(who)
                    .size(LabelSize::XSmall)
                    .color(color)
                    .semibold(),
            )
            .child(
                div()
                    .text_size(rems_from_px(12.))
                    .line_height(rems_from_px(17.))
                    .text_color(cx.theme().colors.text_muted)
                    .line_clamp(2)
                    .text_ellipsis()
                    .child(squash(text)),
            )
            .when_some(from, |this, ix| {
                this.cursor_pointer()
                    .hover(|style| style.bg(tone.opacity(0.18)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.jump(ix, cx)
                    }))
            })
    }

    fn quote_picked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.picked_text() {
            self.quote(&text, window, cx);
        }
    }

    fn plain(&mut self, ix: usize) -> String {
        if let Some(Entry::User(text, _)) = self.entries.get(ix) {
            return split_quote(text).1.trim().to_string();
        }
        let mut out = String::new();
        for (text, gap) in self.pieces(ix) {
            out.push_str(if out.is_empty() { "" } else { gap });
            out.push_str(&text);
        }
        out.trim().to_string()
    }

    pub fn messages(&mut self) -> Vec<(usize, bool, String)> {
        let said: Vec<_> = (0..self.entries.len())
            .rev()
            .filter_map(|ix| match self.entries[ix] {
                Entry::User(..) => Some((ix, true)),
                Entry::Agent(_) => Some((ix, false)),
                _ => None,
            })
            .collect();
        let said = said
            .into_iter()
            .map(|(ix, yours)| (ix, yours, self.plain(ix)));
        said.filter(|(.., text)| !text.is_empty()).collect()
    }

    pub fn has_answer(&self) -> bool {
        let mut entries = self.entries.iter();
        entries.any(|entry| matches!(entry, Entry::Agent(_)))
    }

    pub fn title(&self) -> Option<String> {
        if let Some(watched) = &self.watched {
            return Some(watched.title.to_string());
        }
        if self.named.is_some() {
            return self.named.clone();
        }
        self.entries.iter().find_map(|entry| match entry {
            Entry::User(text, _) => {
                let first = split_quote(text).1.lines().next().unwrap_or_default();
                Some(first.chars().take(60).collect())
            }
            _ => None,
        })
    }

    pub fn branch_off(&self) -> (Arc<Path>, Vec<Arc<Path>>, Option<points::Seed>) {
        let seed = self.session.clone().filter(|_| self.is_talking());
        let seed = seed.map(|session| points::Seed {
            session,
            cursor: None,
        });
        (self.root.clone(), self.folders.clone(), seed)
    }

    pub fn begin_aside(&mut self, seed: Option<points::Seed>) {
        self.side = true;
        self.recalls = seed.is_some();
        self.seed = seed;
    }

    pub fn ask_aside(&mut self, text: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.picked = None;
        let parent = self.watched.as_ref().and_then(|own| own.parent.upgrade());
        let (workspace, panel) = (self.workspace.clone(), parent.unwrap_or(cx.entity()));
        window.defer(cx, move |window, cx| {
            workspace
                .update(cx, |this, cx| this.open_side(panel, text, window, cx))
                .ok();
        });
        cx.notify();
    }

    fn render_picked_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let (from, to) = self.range().filter(|_| !self.dragging)?;
        let colors = cx.theme().colors;
        let page = self.page.clone();
        let button = |id: &'static str, text: &'static str, icon: IconName| {
            Button::new(id, text)
                .icon(icon)
                .size(ButtonSize::Compact)
                .style(ButtonStyle::Ghost)
        };
        let bar = h_flex()
            .occlude()
            .p_0p5()
            .gap_0p5()
            .rounded_md()
            .border_1()
            .border_color(colors.border)
            .bg(colors.elevated)
            .shadow_md()
            .child(
                button("picked-quote", "Quote", IconName::Quote)
                    .on_click(cx.listener(|this, _, window, cx| this.quote_picked(window, cx))),
            )
            .child(
                button(
                    "picked-aside",
                    "Ask in side chat",
                    IconName::MessageSquarePlus,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    let text = this.picked_text();
                    this.ask_aside(text, window, cx)
                })),
            );
        Some(
            canvas(
                move |bounds, window, cx| {
                    let first = page.place(from.0, from.1);
                    let last = page.place(to.0, to.1);
                    let above = last.is_some_and(|at| at.y < bounds.top());
                    let below = first.is_some_and(|at| at.y > bounds.bottom());
                    if above || below || first.or(last).is_none() {
                        return None;
                    }
                    let mut bar = bar.into_any_element();
                    let room = gpui::AvailableSpace::MinContent;
                    let size = bar.layout_as_root(gpui::size(room, room), window, cx);
                    let at = first.unwrap_or(bounds.origin);
                    let right = (bounds.right() - size.width - px(8.)).max(bounds.left());
                    let place = gpui::point(
                        at.x.min(right),
                        (at.y - size.height - px(4.)).max(bounds.top() + px(4.)),
                    );
                    bar.prepaint_at(place, window, cx);
                    Some(bar)
                },
                |_, bar, window, cx| {
                    if let Some(mut bar) = bar {
                        bar.paint(window, cx);
                    }
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
    }

    fn pick_all(&mut self, cx: &mut Context<Self>) {
        let last = (0..self.entries.len()).rev().find_map(|ix| {
            let pieces = self.pieces(ix);
            pieces
                .last()
                .map(|(text, _)| ((ix, pieces.len() - 1), text.len()))
        });
        self.picked = last.map(|last| (((0, 0), 0), last));
        cx.notify();
    }

    fn words_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some((spot, exact)) = self.page.spot(event.position) else {
            return;
        };
        window.focus(&self.words);
        let text = self
            .pieces(spot.0.0)
            .get(spot.0.1)
            .map(|(text, _)| text.clone())
            .unwrap_or_default();
        self.picked = Some(match (event.click_count, self.picked) {
            (_, Some((from, _))) if event.modifiers.shift => (from, spot),
            (2, _) if exact => {
                let word = prose::word(&text, spot.1.min(text.len()));
                ((spot.0, word.start), (spot.0, word.end))
            }
            (3, _) if exact => ((spot.0, 0), (spot.0, text.len())),
            _ => (spot, spot),
        });
        self.dragging = event.click_count == 1;
        cx.notify();
    }

    fn words_drag(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.dragging &= event.pressed_button == Some(MouseButton::Left);
        if !self.dragging {
            return;
        }
        let view = self.list.viewport_bounds();
        let past = if event.position.y < view.top() + px(24.) {
            event.position.y - view.top() - px(24.)
        } else {
            (event.position.y - view.bottom() + px(24.)).max(px(0.))
        };
        if past != px(0.) {
            self.list.scroll_by(past / 2.);
            self.scrolled.set(true);
            let event = event.clone();
            cx.on_next_frame(window, move |this, window, cx| {
                this.words_drag(&event, window, cx)
            });
            cx.notify();
        }
        if let (Some((spot, _)), Some((_, to))) = (self.page.spot(event.position), &mut self.picked)
            && *to != spot
        {
            *to = spot;
            cx.notify();
        }
    }

    fn words_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let held = event.keystroke.modifiers;
        let typed = event.keystroke.key_char.clone().filter(|typed| {
            !held.control && !held.alt && !held.platform && !typed.chars().any(char::is_control)
        });
        match (event.keystroke.key.as_str(), typed) {
            ("c", None) if held.secondary() => self.copy_picked(cx),
            ("a", None) if held.secondary() => self.pick_all(cx),
            ("escape", _) if self.range().is_some() => self.picked = None,
            ("enter", _) if self.range().is_some() => self.quote_picked(window, cx),
            (_, Some(typed)) if self.watched.is_none() => self.input.update(cx, |input, cx| {
                let end = input.cursor();
                input.replace_range(end..end, &typed, cx);
                input.focus(window);
            }),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn words_menu(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.prevent_default();
        window.focus(&self.words);
        let (picked, this) = (self.range().is_some(), cx.entity());
        let near = self.page.spot(event.position).map(|((key, _), _)| key.0);
        let near = near.filter(|ix| {
            let entry = self.entries.get(*ix);
            matches!(entry, Some(Entry::User(..) | Entry::Agent(_)))
        });
        let back = near.filter(|ix| self.can_go_back(*ix));
        let branch = near.filter(|ix| self.can_branch(*ix));
        ui::deploy_context_menu(event.position, window, cx, move |menu, _, _| {
            let (copy, all) = (this.clone(), this.clone());
            let (quote, aside, reply) = (this.clone(), this.clone(), this.clone());
            let (branches, backs) = (this.clone(), this.clone());
            let menu = match near {
                Some(ix) => menu.item(
                    ui::ContextMenuItem::new("Reply")
                        .icon(IconName::Reply)
                        .key(format!("{} ↑", ui::MAIN_KEY))
                        .on_click(move |window, cx| {
                            reply.update(cx, |this, cx| this.reply(ix, window, cx))
                        }),
                ),
                None => menu,
            };
            let menu = match branch {
                Some(ix) => menu.item(
                    ui::ContextMenuItem::new("Continue from here in another chat")
                        .icon(IconName::GitBranch)
                        .on_click(move |window, cx| {
                            branches.update(cx, |this, cx| this.branch(ix, window, cx))
                        }),
                ),
                None => menu,
            };
            let menu = match back {
                Some(ix) => menu.item(
                    ui::ContextMenuItem::new("Go back to before this message")
                        .icon(IconName::History)
                        .on_click(move |window, cx| {
                            backs.update(cx, |this, cx| this.go_back(ix, window, cx))
                        }),
                ),
                None => menu,
            };
            menu.item(
                ui::ContextMenuItem::new("Copy")
                    .icon(IconName::Copy)
                    .key(format!("{} C", ui::MAIN_KEY))
                    .disabled(!picked)
                    .on_click(move |_, cx| copy.update(cx, |this, cx| this.copy_picked(cx))),
            )
            .item(
                ui::ContextMenuItem::new("Quote")
                    .icon(IconName::Quote)
                    .key("Enter")
                    .disabled(!picked)
                    .on_click(move |window, cx| {
                        quote.update(cx, |this, cx| this.quote_picked(window, cx))
                    }),
            )
            .item(
                ui::ContextMenuItem::new("Ask in side chat")
                    .icon(IconName::MessageSquarePlus)
                    .disabled(!picked)
                    .on_click(move |window, cx| {
                        aside.update(cx, |this, cx| {
                            let text = this.picked_text();
                            this.ask_aside(text, window, cx)
                        })
                    }),
            )
            .item(
                ui::ContextMenuItem::new("Select all")
                    .key(format!("{} A", ui::MAIN_KEY))
                    .on_click(move |_, cx| all.update(cx, |this, cx| this.pick_all(cx))),
            )
        });
    }

    fn render_entry(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors;
        let (mut cards, mut origins) = (Vec::new(), Vec::new());
        if let Some(Entry::User(text, _)) = self.entries.get(ix)
            && text.starts_with('>')
        {
            let key = (ix, text.len());
            let quotes = split_quote(text).0;
            origins = match self.origins.get(&key) {
                Some(known) => known.clone(),
                None => quotes.iter().map(|one| self.origin(one, ix)).collect(),
            };
            self.origins.insert(key, origins.clone());
            for (at, (from, quote)) in origins.iter().zip(&quotes).enumerate() {
                let id = SharedString::from(format!("quoted-{ix}-{at}"));
                cards.push(self.quote_card(id, "", *from, quote, cx).mb_1());
            }
        }
        let small = |id: &'static str, icon, tip: &'static str| {
            IconButton::new((id, ix), icon)
                .size(ButtonSize::Compact)
                .icon_size(IconSize::XSmall)
                .tooltip(tip)
        };
        let back = self.can_go_back(ix).then(|| {
            small(
                "go-back",
                IconName::History,
                "Go back to before this message",
            )
            .on_click(cx.listener(move |this, _, window, cx| this.go_back(ix, window, cx)))
        });
        let branch = self.can_branch(ix).then(|| {
            small(
                "branch",
                IconName::GitBranch,
                "Continue from here in another chat",
            )
            .on_click(cx.listener(move |this, _, window, cx| this.branch(ix, window, cx)))
        });
        let flash = self
            .flash
            .filter(|(at, _, since)| *at == ix && since.elapsed() < FLASH)
            .map(|(_, turn, _)| {
                div()
                    .absolute()
                    .inset_0()
                    .rounded_lg()
                    .bg(colors.accent)
                    .with_animation(("flash", turn), Animation::new(FLASH), |this, past| {
                        this.opacity(0.28 * (1. - past).powi(2))
                    })
            });
        let mut weave = Weave {
            page: self.page.clone(),
            entry: ix,
            next: 0,
            picked: self.range(),
            root: self.root.clone(),
            window,
        };
        let last = ix + 1 == self.entries.len();
        let working = self.phase == Phase::Working && last;
        let after_tool = ix > 0 && matches!(self.entries.get(ix - 1), Some(Entry::Tool(_)));
        let Some(entry) = self.entries.get_mut(ix) else {
            return div().into_any_element();
        };
        let close = after_tool && matches!(entry, Entry::Tool(_));
        let body = match entry {
            Entry::User(text, labels) => {
                let copied = text.to_string();
                let (quotes, said) = split_quote(text);
                let edited = said.to_string();
                let group = SharedString::from(format!("user-{ix}"));
                v_flex()
                    .group(group.clone())
                    .w_full()
                    .items_end()
                    .gap_1()
                    .when(!labels.is_empty(), |this| {
                        this.child(h_flex().flex_wrap().justify_end().gap_1().children(
                            labels.iter().map(|label| {
                                h_flex()
                                    .gap_1()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(colors.border_variant)
                                    .bg(colors.element)
                                    .child(
                                        Icon::new(IconName::FileCode)
                                            .size(IconSize::XSmall)
                                            .color(Color::Info),
                                    )
                                    .child(
                                        Label::new(label.clone())
                                            .size(LabelSize::XSmall)
                                            .color(Color::Muted),
                                    )
                            }),
                        ))
                    })
                    .child(
                        div()
                            .max_w(relative(0.88))
                            .px_3()
                            .py_2()
                            .rounded_lg()
                            .bg(colors.bubble_user)
                            .children(cards)
                            .when(!said.is_empty(), |this| {
                                this.child(weave.text(said, Vec::new(), 20., false, cx))
                            }),
                    )
                    .child(
                        h_flex()
                            .invisible()
                            .group_hover(group, |style| style.visible())
                            .child(
                                IconButton::new(("edit-message", ix), IconName::Pencil)
                                    .size(ButtonSize::Compact)
                                    .icon_size(IconSize::XSmall)
                                    .tooltip("Put back in the message box")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.input.update(cx, |input, cx| {
                                            input.set_text(edited.clone(), cx);
                                            input.focus(window);
                                        });
                                        let quotes = quotes.iter().cloned();
                                        this.quotes = origins.iter().copied().zip(quotes).collect();
                                        cx.notify();
                                    })),
                            )
                            .children(back)
                            .children(branch)
                            .child(reply_button(("reply-user", ix), ix, cx))
                            .child(copy_button(("copy-user", ix), copied)),
                    )
                    .into_any_element()
            }
            Entry::Agent(text) => {
                let copied = text.source.clone();
                let group = SharedString::from(format!("agent-{ix}"));
                v_flex()
                    .group(group.clone())
                    .w_full()
                    .gap_1()
                    .child(markdown::render(
                        format!("message-{ix}").into(),
                        text.segments(),
                        &mut weave,
                        cx,
                    ))
                    .when(!working, |this| {
                        this.child(
                            h_flex()
                                .invisible()
                                .group_hover(group, |style| style.visible())
                                .children(branch)
                                .child(reply_button(("reply-message", ix), ix, cx))
                                .child(copy_button(("copy-message", ix), copied)),
                        )
                    })
                    .into_any_element()
            }
            Entry::Thought(text, open) => {
                let shown = *open;
                v_flex()
                    .w_full()
                    .gap_1()
                    .child(
                        h_flex()
                            .id(("thought", ix))
                            .gap_1p5()
                            .cursor_pointer()
                            .child(
                                Icon::new(IconName::Brain)
                                    .size(IconSize::XSmall)
                                    .color(Color::Muted),
                            )
                            .child(
                                Label::new(if working { "Thinking…" } else { "Thought" })
                                    .size(LabelSize::Small)
                                    .color(Color::Muted),
                            )
                            .child(
                                Icon::new(if shown {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .size(IconSize::XSmall),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(Entry::Thought(_, open)) = this.entries.get_mut(ix) {
                                    *open = !*open;
                                }
                                this.touch(ix, cx);
                            })),
                    )
                    .when(shown, |this| {
                        this.child(
                            div()
                                .pl_3()
                                .border_l_2()
                                .border_color(colors.border)
                                .text_size(rems_from_px(12.))
                                .opacity(0.8)
                                .child(markdown::render(
                                    format!("thought-{ix}").into(),
                                    text.segments(),
                                    &mut weave,
                                    cx,
                                )),
                        )
                    })
                    .into_any_element()
            }
            Entry::Plan(steps) => {
                let done = steps
                    .iter()
                    .filter(|(_, status)| status == "completed")
                    .count();
                v_flex()
                    .w_full()
                    .p_3()
                    .gap_1p5()
                    .rounded_lg()
                    .border_1()
                    .border_color(colors.border_variant)
                    .bg(colors.element.opacity(0.6))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Label::new("Plan")
                                    .size(LabelSize::XSmall)
                                    .semibold()
                                    .color(Color::Muted),
                            )
                            .child(
                                Label::new(format!("{done} of {}", steps.len()))
                                    .size(LabelSize::XSmall)
                                    .color(Color::Placeholder),
                            ),
                    )
                    .children(steps.iter().map(|(text, status)| {
                        let (icon, color) = match status.as_str() {
                            "completed" => (IconName::CheckCircle, Color::Success),
                            "in_progress" => (IconName::PlayCircle, Color::Accent),
                            _ => (IconName::Clock, Color::Placeholder),
                        };
                        h_flex()
                            .items_start()
                            .gap_2()
                            .child(
                                div()
                                    .pt_0p5()
                                    .child(Icon::new(icon).size(IconSize::XSmall).color(color)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(rems_from_px(12.5))
                                    .when(status == "completed", |this| {
                                        this.text_color(colors.text_muted)
                                    })
                                    .child(weave.text(text.as_str(), Vec::new(), 19., false, cx)),
                            )
                    }))
                    .into_any_element()
            }
            Entry::Child(id) => {
                let id = id.clone();
                self.child_row(&id, cx)
                    .unwrap_or_else(|| div().into_any_element())
            }
            Entry::Issue(text) => {
                let copied = text.to_string();
                let (limit, running) = (is_limit(text), self.session.is_some());
                let trust = asks_trust(text) && !running;
                let (tone, icon, color) = if limit {
                    (colors.warning, IconName::Clock, Color::Warning)
                } else {
                    (colors.danger, IconName::AlertCircle, Color::Danger)
                };
                v_flex()
                    .w_full()
                    .gap_2()
                    .p_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(tone.opacity(0.3))
                    .bg(tone.opacity(0.07))
                    .child(
                        h_flex()
                            .items_start()
                            .gap_2()
                            .child(Icon::new(icon).size(IconSize::Small).color(color))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(rems_from_px(12.))
                                    .child(weave.text(text.as_ref(), Vec::new(), 18., false, cx)),
                            ),
                    )
                    .when(last, |this| {
                        this.child(
                            h_flex()
                                .gap_1p5()
                                .child(if limit && running {
                                    Button::new("agent-continue", "Continue")
                                        .icon(IconName::Play)
                                        .size(ButtonSize::Compact)
                                        .tooltip("Asks the agent to go on from where it stopped")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            let waiting = std::mem::take(&mut this.queued);
                                            this.prompt("Continue where you left off.".into(), cx);
                                            this.queued.extend(waiting);
                                        }))
                                } else if trust {
                                    Button::new("agent-trust", "Trust this folder")
                                        .icon(IconName::Shield)
                                        .size(ButtonSize::Compact)
                                        .tooltip("This agent asks once per folder. It will be able to read, change and run what is inside")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.trusting = true;
                                            this.entries.remove(ix);
                                            this.list.splice(ix..ix + 1, 0);
                                            this.signed_in(cx);
                                        }))
                                } else {
                                    Button::new("agent-retry", "Try again")
                                        .icon(IconName::RotateCcw)
                                        .size(ButtonSize::Compact)
                                        .on_click(cx.listener(|this, _, _, cx| this.retry(cx)))
                                })
                                .when(!running && !limit && !trust, |this| {
                                    this.child(
                                        Button::new("agent-reinstall", "Reinstall agent")
                                            .icon(IconName::Download)
                                            .size(ButtonSize::Compact)
                                            .on_click(
                                                cx.listener(|this, _, _, cx| this.reinstall(cx)),
                                            ),
                                    )
                                })
                                .child(copy_button(("copy-issue", ix), copied)),
                        )
                    })
                    .into_any_element()
            }
            Entry::Tool(tool) => render_tool(ix, tool, &self.root, &mut weave, cx),
        };
        h_flex()
            .w_full()
            .justify_center()
            .px(if self.zoomed { px(24.) } else { px(12.) })
            .map(|this| if close { this.pt_1() } else { this.pt_3() })
            .when(last, |this| this.pb_4())
            .child(
                div()
                    .w_full()
                    .relative()
                    .when(self.zoomed, |this| this.max_w(COLUMN))
                    .child(body)
                    .children(flash),
            )
            .into_any_element()
    }

    pub fn signed_in(&mut self, cx: &mut Context<Self>) {
        if self.phase == Phase::Idle && self.session.is_none() {
            self.rpc = None;
            self.retry(cx);
        }
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        let text = self.entries.iter().rev().find_map(|entry| match entry {
            Entry::User(text, _) => Some(text.to_string()),
            _ => None,
        });
        match text {
            Some(text) => self.prompt(text, cx),
            None => self.start(cx),
        }
    }

    fn reinstall(&mut self, cx: &mut Context<Self>) {
        let name = Self::name(cx);
        self.reset(cx);
        if agents::is_managed(&name, cx) {
            self.phase = Phase::Installing;
            agents::install(&name, cx);
        } else {
            self.start(cx);
        }
        cx.notify();
    }

    fn render_empty(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme().colors;
        let name = Self::name(cx);
        let state = agents::state(&name, cx);
        let file = self.active.as_ref().map(|(path, ..)| file_name(path));
        let mut ideas = vec![
            (
                IconName::Workflow,
                "Give me a tour of this project and its main parts".to_string(),
            ),
            (
                IconName::GitCompare,
                "Review my uncommitted changes and point out bugs".into(),
            ),
        ];
        if let Some(file) = file {
            ideas.insert(
                0,
                (
                    IconName::FileCode,
                    format!("Explain {file} and how to improve it"),
                ),
            );
            ideas.push((IconName::CheckCircle, format!("Write tests for {file}")));
        }
        let install =
            (state == Install::Missing || matches!(state, Install::Failed(_))).then(|| {
                v_flex()
                    .w_full()
                    .gap_3()
                    .p_4()
                    .rounded_lg()
                    .border_1()
                    .border_color(colors.border_variant)
                    .bg(colors.element.opacity(0.6))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Icon::new(IconName::Download)
                                    .size(IconSize::Small)
                                    .color(Color::Accent),
                            )
                            .child(Label::new(format!("Set up {name}")).semibold()),
                    )
                    .child(
                        div()
                            .text_size(rems_from_px(12.5))
                            .line_height(rems_from_px(18.))
                            .text_color(colors.text_muted)
                            .child(format!(
                                "{} {}",
                                agents::describe(&name, cx),
                                if agents::needs_adapter(&name) {
                                    "EditAR only downloads a small adapter, once."
                                } else {
                                    "EditAR downloads it once, it can be a few hundred MB."
                                }
                            )),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("agent-install", format!("Install {name}"))
                                    .style(ButtonStyle::Filled)
                                    .size(ButtonSize::Compact)
                                    .on_click(cx.listener(|this, _, _, cx| this.start(cx))),
                            )
                            .child(
                                Button::new("agent-others", "Other agents")
                                    .style(ButtonStyle::Ghost)
                                    .size(ButtonSize::Compact)
                                    .on_click(|_, window, cx| {
                                        act(window, cx, |workspace, window, cx| {
                                            workspace.show_settings(Section::Agent, window, cx)
                                        })
                                    }),
                            ),
                    )
            });
        let ready = install.is_none();
        let past = self.past.iter().take(4).enumerate().map(|(ix, past)| {
            let id = past.id.clone();
            h_flex()
                .id(("past", ix))
                .w_full()
                .h(ui::fit(30., 24.))
                .px_2()
                .gap_2()
                .rounded_md()
                .cursor_pointer()
                .hover(|style| style.bg(colors.element_hover))
                .child(Icon::new(IconName::MessageSquare).size(IconSize::XSmall))
                .child(
                    div().flex_1().min_w_0().child(
                        Label::new(past.title.clone())
                            .size(LabelSize::Small)
                            .truncate(),
                    ),
                )
                .child(
                    Label::new(past.updated.clone())
                        .size(LabelSize::XSmall)
                        .color(Color::Placeholder),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.resume(id.clone(), cx)))
        });
        let past: Vec<_> = past.collect();
        ui::Faded::new(
            "agent-empty",
            div().size_full().child(
                h_flex().w_full().justify_center().child(
                    v_flex()
                        .w_full()
                        .max_w(COLUMN)
                        .items_center()
                        .px_4()
                        .pt(ui::fit(32., 20.))
                        .pb_4()
                        .gap(ui::fit(16., 10.))
                        .child(ui::logo(60, cx))
                        .child(
                            v_flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    Label::new("What should we build?")
                                        .size(LabelSize::Large)
                                        .semibold(),
                                )
                                .child(
                                    Label::new(format!("{name} can read and edit this project"))
                                        .size(LabelSize::Small)
                                        .color(Color::Muted),
                                ),
                        )
                        .children(install)
                        .when(ready, |this| {
                            this.child(v_flex().w_full().gap_2().children(
                                ideas.into_iter().enumerate().map(|(ix, (icon, idea))| {
                                    let text = idea.clone();
                                    h_flex()
                                        .id(("idea", ix))
                                        .w_full()
                                        .gap_2p5()
                                        .px_3()
                                        .py(ui::fit(8., 5.))
                                        .rounded_lg()
                                        .border_1()
                                        .border_color(colors.border_variant)
                                        .bg(colors.element.opacity(0.6))
                                        .cursor_pointer()
                                        .hover(|style| {
                                            style
                                                .bg(colors.element_hover)
                                                .border_color(colors.border)
                                        })
                                        .child(Icon::new(icon).size(IconSize::Small))
                                        .child(div().flex_1().min_w_0().child(idea))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.prompt(text.clone(), cx)
                                        }))
                                }),
                            ))
                        })
                        .when(!past.is_empty(), |this| {
                            this.child(
                                v_flex()
                                    .w_full()
                                    .gap_0p5()
                                    .child(
                                        div().px_2().pb_1().child(
                                            Label::new("Recent chats")
                                                .size(LabelSize::XSmall)
                                                .semibold()
                                                .color(Color::Muted),
                                        ),
                                    )
                                    .children(past),
                            )
                        }),
                ),
            ),
        )
        .color(cx.theme().colors.surface)
        .flex_1()
        .min_h_0()
        .w_full()
    }

    fn render_popup(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let popup = self.popup.as_ref()?;
        let colors = cx.theme().colors;
        Some(
            v_flex()
                .w_full()
                .p_1()
                .elevation_1(cx)
                .children(popup.items.iter().enumerate().map(|(ix, (name, detail))| {
                    let (icon, color) = match popup.kind {
                        Picking::File => crate::explorer::file_icon(name),
                        Picking::Command => (IconName::Command, Color::Accent),
                    };
                    h_flex()
                        .id(("agent-choice-row", ix))
                        .w_full()
                        .h(ui::menu_row_height(cx))
                        .px_2()
                        .gap_2()
                        .rounded_md()
                        .cursor_pointer()
                        .when(ix == popup.selected, |this| {
                            this.bg(colors.element_selected)
                        })
                        .hover(|style| style.bg(colors.element_hover))
                        .child(Icon::new(icon).size(IconSize::Small).color(color))
                        .child(Label::new(name.clone()).size(LabelSize::Small))
                        .child(
                            div().flex_1().min_w_0().child(
                                Label::new(detail.clone())
                                    .size(LabelSize::XSmall)
                                    .color(Color::Placeholder)
                                    .truncate(),
                            ),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(popup) = &mut this.popup {
                                popup.selected = ix;
                            }
                            this.pick_choice(cx);
                        }))
                }))
                .into_any_element(),
        )
    }

    fn step_choice(&mut self, by: usize, cx: &mut Context<Self>) {
        if let Some(popup) = &mut self.popup {
            popup.selected = (popup.selected + by) % popup.items.len();
            cx.notify();
        }
    }

    fn render_edits(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let edits = self.edits(cx);
        if edits.is_empty() {
            return None;
        }
        let colors = cx.theme().colors;
        let open = self.edits_open;
        let total = edits
            .values()
            .fold((0, 0), |sum, count| (sum.0 + count.0, sum.1 + count.1));
        let count = edits.len();
        let stat = |(added, removed): (usize, usize)| {
            h_flex()
                .gap_1()
                .child(
                    Label::new(format!("+{added}"))
                        .size(LabelSize::XSmall)
                        .color(Color::Success)
                        .mono(),
                )
                .child(
                    Label::new(format!("−{removed}"))
                        .size(LabelSize::XSmall)
                        .color(Color::Danger)
                        .mono(),
                )
        };
        Some(
            v_flex()
                .w_full()
                .rounded_lg()
                .border_1()
                .border_color(colors.border_variant)
                .bg(colors.element.opacity(0.6))
                .child(
                    h_flex()
                        .id("agent-edits")
                        .h(ui::fit(30., 24.))
                        .pl_2()
                        .pr_1()
                        .gap_2()
                        .cursor_pointer()
                        .child(
                            Icon::new(if open {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .size(IconSize::XSmall),
                        )
                        .child(
                            Label::new(if count == 1 {
                                "1 file changed".into()
                            } else {
                                format!("{count} files changed")
                            })
                            .size(LabelSize::Small),
                        )
                        .child(stat(total))
                        .child(div().flex_1())
                        .child(
                            Button::new("agent-review", "Review")
                                .size(ButtonSize::Compact)
                                .style(ButtonStyle::Ghost)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    cx.stop_propagation();
                                    if this.task.is_some() {
                                        this.edits_open = true;
                                        return cx.notify();
                                    }
                                    act(window, cx, |workspace, window, cx| {
                                        workspace.show_source_control(window, cx)
                                    })
                                })),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.edits_open = !this.edits_open;
                            cx.notify();
                        })),
                )
                .when(self.phase != Phase::Working, |this| {
                    this.child(self.render_proof(cx))
                })
                .when(open, |this| {
                    this.child(ui::Faded::new(
                        "agent-edit-list",
                        v_flex().max_h(rems_from_px(160.)).px_1().pb_1().children(
                            edits.into_iter().enumerate().map(|(ix, (path, count))| {
                                let base = self.task.as_ref().and_then(|task| {
                                    let inside = path.strip_prefix(&task.path).ok()?;
                                    Some(format!("{}:{}", task.base, crate::os::slashed(inside)))
                                });
                                let name = file_name(&path);
                                let (icon, color) = crate::explorer::file_icon(&name);
                                h_flex()
                                    .id(("agent-edit", ix))
                                    .h(ui::fit(26., 22.))
                                    .px_2()
                                    .gap_2()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .hover(|style| style.bg(colors.element_hover))
                                    .child(Icon::new(icon).size(IconSize::Small).color(color))
                                    .child(
                                        div().flex_1().min_w_0().child(
                                            Label::new(name).size(LabelSize::Small).truncate(),
                                        ),
                                    )
                                    .child(stat(count))
                                    .on_click(move |_, window, cx| {
                                        let (path, base) = (path.clone(), base.clone());
                                        act(window, cx, move |workspace, window, cx| match base {
                                            Some(base) => workspace.open_diff(
                                                path.clone(),
                                                "task",
                                                Side::Object(base),
                                                Side::Disk(path),
                                                window,
                                                cx,
                                            ),
                                            None => workspace.diff_with_head(path, window, cx),
                                        });
                                    })
                            }),
                        ),
                    ))
                })
                .into_any_element(),
        )
    }

    fn render_choice(&self, at: usize, icon: Option<IconName>, cx: &mut Context<Self>) -> Select {
        let choice = &self.choices[at];
        let weak = cx.entity().downgrade();
        let label = choice
            .options
            .iter()
            .find(|(value, _)| *value == choice.current)
            .map(|(_, name)| name.clone());
        let label = match label {
            Some(label) if label == "On" || label == "Off" => {
                format!("{}: {label}", choice.name).into()
            }
            Some(label) => label,
            None => choice.name.clone(),
        };
        let select = Select::new(("agent-choice", at), label)
            .size(ButtonSize::Compact)
            .style(ButtonStyle::Ghost)
            .tooltip(choice.name.clone())
            .options(choice.options.iter().map(|(value, label)| {
                let (picked, weak) = (value.clone(), weak.clone());
                SelectOption::new(label.clone())
                    .selected(*value == choice.current)
                    .on_select(move |_, cx| {
                        weak.update(cx, |this, cx| this.choose(at, picked.clone(), cx))
                            .ok();
                    })
            }));
        match icon {
            Some(icon) => select.icon(icon),
            None => select,
        }
    }

    fn render_composer(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme().colors;
        let (motion, open) = (self.unfolded, self.unfolded.value());
        let (unfolded, folded) = (motion.rests_at(1.), motion.rests_at(0.));
        let probe = move |kept: &Rc<Cell<Pixels>>, wide: bool, on: bool| {
            let kept = kept.clone();
            canvas(
                move |bounds, window, _| {
                    let now = if wide {
                        bounds.size.width
                    } else {
                        bounds.size.height
                    };
                    if on && (kept.get() - now).abs() > px(0.5) {
                        kept.set(now);
                        window.request_animation_frame();
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
        };
        let name = Self::name(cx);
        let find = |category: &str| {
            self.choices
                .iter()
                .position(|choice| choice.category == category)
        };
        let mode = find("mode").map(|at| self.render_choice(at, Some(IconName::Shield), cx));
        let model = find("model").map(|at| self.render_choice(at, Some(IconName::Cpu), cx));
        let others: Vec<_> = (0..self.choices.len())
            .filter(|at| !["mode", "model"].contains(&self.choices[*at].category.as_str()))
            .take(2)
            .map(|at| self.render_choice(at, None, cx))
            .collect();
        let agent = self.choices.is_empty().then(|| {
            let weak = cx.entity().downgrade();
            Select::new("agent-select", name.clone())
                .icon(IconName::Bot)
                .size(ButtonSize::Compact)
                .style(ButtonStyle::Ghost)
                .tooltip("Agent")
                .options(agents::names(cx).into_iter().map(|key| {
                    let weak = weak.clone();
                    SelectOption::new(key.clone())
                        .selected(key == name)
                        .on_select(move |_, cx| {
                            weak.update(cx, |this, cx| this.switch_agent(key.clone(), cx))
                                .ok();
                        })
                }))
        });
        let active = self
            .active
            .as_ref()
            .filter(|(path, selection, _)| {
                self.use_active && (selection.is_some() || !self.files.contains(path))
            })
            .map(|(path, selection, (first, last))| {
                let text = if selection.is_some() {
                    format!("{}:{first}-{last}", file_name(path))
                } else {
                    file_name(path)
                };
                Chip::new("context-active", text)
                    .icon(IconName::FileCode)
                    .color(Color::Accent)
                    .on_remove(cx.listener(|this, _, _, cx| {
                        this.use_active = false;
                        cx.notify();
                    }))
            });
        let working = self.phase == Phase::Working;
        let empty = self.input.read(cx).is_empty() && self.files.is_empty();
        let usage = self
            .usage
            .filter(|(_, size)| *size > 0)
            .map(|(used, size)| format!("{}% of context used", used * 100 / size));
        let note = match self.phase {
            Phase::Installing => format!("Installing {name}, the first time takes a minute…"),
            Phase::Starting => format!("Connecting to {name}…"),
            Phase::Working if empty => "Working… you can already write the next message".into(),
            Phase::Working => format!(
                "Enter waits for its turn, {} Enter sends it now",
                ui::MAIN_KEY
            ),
            _ => usage.unwrap_or_else(|| "Shift Enter for a new line".into()),
        };
        let busy = !matches!(self.phase, Phase::Idle | Phase::Ready);
        let context = if self.popup.is_some() {
            "AgentChoices"
        } else {
            "AgentComposer"
        };
        let sending = if working {
            SEND_SIZE * 2. + 4.
        } else {
            SEND_SIZE
        } + 14.;
        let cluster_width = (self.cluster.get() / window.rem_size()) * 16.;
        let toolbar_height = self.toolbar.get();
        let toolbar = (!folded).then(|| {
            let bar = h_flex()
                .relative()
                .flex_none()
                .w_full()
                .min_h(rems_from_px(SEND_SIZE + 10.))
                .items_end()
                .pl_1p5()
                .pr(rems_from_px(sending))
                .pt_1()
                .pb_2()
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .flex_wrap()
                        .gap_0p5()
                        .child(
                            IconButton::new("attach-files", IconName::Paperclip)
                                .size(ButtonSize::Compact)
                                .tooltip(
                                    "Attach files. You can also drop them here or paste an image",
                                )
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.attach(window, cx)),
                                ),
                        )
                        .child(
                            IconButton::new("add-context", IconName::AtSign)
                                .size(ButtonSize::Compact)
                                .tooltip("Mention a file of the project")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.use_active = true;
                                    this.input.update(cx, |input, cx| {
                                        let end = input.cursor();
                                        let gap = if input.text()[..end]
                                            .ends_with(|c: char| !c.is_whitespace())
                                        {
                                            " @"
                                        } else {
                                            "@"
                                        };
                                        input.replace_range(end..end, gap, cx);
                                        input.focus(window);
                                    });
                                    this.find_choices(cx);
                                })),
                        )
                        .children(agent)
                        .children(mode)
                        .children(model)
                        .children(others),
                )
                .child(probe(&self.toolbar, false, unfolded));
            motion.animate(
                "agent-toolbar",
                v_flex().w_full().justify_end().overflow_hidden().child(bar),
                move |this, open| {
                    let this = this.opacity(open * open);
                    if open >= 1. {
                        this
                    } else {
                        this.h(toolbar_height * open)
                    }
                },
            )
        });
        let cluster = (!unfolded).then(|| {
            let model = find("model").map(|at| self.render_choice(at, Some(IconName::Cpu), cx));
            let row = h_flex()
                .relative()
                .children(model)
                .child(probe(&self.cluster, true, true));
            motion.animate(
                "agent-cluster",
                div()
                    .id("agent-folded")
                    .absolute()
                    .right(rems_from_px(sending))
                    .bottom(rems_from_px((COMPACT_HEIGHT - 24.) / 2.))
                    .child(row),
                |this, open| this.opacity(1. - open),
            )
        });
        let send = motion.animate(
            "agent-send-place",
            h_flex()
                .absolute()
                .gap_1()
                .when(working, |this| {
                    this.child(
                        IconButton::new("agent-stop", IconName::Stop)
                            .style(ButtonStyle::Subtle)
                            .tooltip("Stop")
                            .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
                    )
                })
                .child(
                    IconButton::new("agent-send", IconName::ArrowUp)
                        .style(ButtonStyle::Filled)
                        .disabled(empty)
                        .tooltip_with_key(if working { "Send next" } else { "Send" }, "Enter")
                        .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                ),
            |this, open| {
                let inset = rems_from_px(lerp(SEND_INSET, 7., open));
                this.right(inset).bottom(inset)
            },
        );
        v_flex()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .items_center()
            .px(if self.zoomed { px(24.) } else { px(12.) })
            .pb_2()
            .on_scroll_wheel(
                cx.listener(|this, event: &gpui::ScrollWheelEvent, window, cx| {
                    this.list
                        .scroll_by(-event.delta.pixel_delta(window.line_height()).y);
                    this.scrolled.set(true);
                    cx.notify();
                }),
            )
            .child(probe(&self.dock, false, true))
            .children(self.render_logins(cx))
            .child(
                v_flex()
                    .key_context(context)
                    .w_full()
                    .when(self.zoomed, |this| this.max_w(COLUMN))
                    .gap_1p5()
                    .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step_choice(1, cx)))
                    .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| {
                        let count = this.popup.as_ref().map_or(1, |popup| popup.items.len());
                        this.step_choice(count - 1, cx)
                    }))
                    .on_action(cx.listener(|this, _: &Confirm, _, cx| this.pick_choice(cx)))
                    .on_action(cx.listener(|this, _: &Cancel, _, cx| {
                        this.popup = None;
                        cx.notify();
                    }))
                    .when(!self.has_summary(window, cx), |this| {
                        this.children(self.render_edits(cx))
                    })
                    .children(self.queued.iter().enumerate().map(|(ix, (text, ..))| {
                        h_flex()
                            .w_full()
                            .h(ui::fit(28., 23.))
                            .pl_2()
                            .pr_1()
                            .gap_2()
                            .rounded_md()
                            .bg(colors.element)
                            .child(Icon::new(IconName::Clock).size(IconSize::XSmall))
                            .child(
                                div().flex_1().min_w_0().child(
                                    Label::new(
                                        split_quote(text)
                                            .1
                                            .lines()
                                            .next()
                                            .unwrap_or_default()
                                            .to_string(),
                                    )
                                    .size(LabelSize::Small)
                                    .color(Color::Muted)
                                    .truncate(),
                                ),
                            )
                            .when(working || self.phase == Phase::Ready, |this| {
                                this.child(
                                    Button::new(("send-now", ix), "Send now")
                                        .icon(IconName::Zap)
                                        .size(ButtonSize::Compact)
                                        .style(ButtonStyle::Ghost)
                                        .tooltip(if !working {
                                            "Send it"
                                        } else if self.steers {
                                            "The agent reads it now and keeps working"
                                        } else {
                                            "Stops what the agent is doing and sends this"
                                        })
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.send_now(ix, cx);
                                            this.input.read(cx).focus(window);
                                        })),
                                )
                            })
                            .child(
                                IconButton::new(("unqueue", ix), IconName::Close)
                                    .size(ButtonSize::Compact)
                                    .icon_size(IconSize::XSmall)
                                    .tooltip("Remove")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.queued.remove(ix);
                                        this.input.read(cx).focus(window);
                                        cx.notify();
                                    })),
                            )
                    }))
                    .children(self.render_popup(cx))
                    .child(
                        v_flex()
                            .id("agent-composer")
                            .relative()
                            .overflow_hidden()
                            .w_full()
                            .rounded(px(12.))
                            .border_1()
                            .border_color(colors.border)
                            .bg(colors.elevated)
                            .shadow(vec![gpui::BoxShadow {
                                color: colors.shadow.opacity(0.35),
                                offset: gpui::point(px(0.), px(6.)),
                                blur_radius: px(18.),
                                spread_radius: px(-4.),
                            }])
                            .cursor_text()
                            .capture_key_down(cx.listener(
                                |this, event: &KeyDownEvent, window, cx| {
                                    let key = event.keystroke.key.as_str();
                                    let held = event.keystroke.modifiers.secondary();
                                    let free = !cfg!(target_os = "macos")
                                        || !this.quotes.is_empty()
                                        || this.input.read(cx).is_empty();
                                    if held && free && ["up", "down"].contains(&key) {
                                        this.step_reply(key == "up", window, cx);
                                        return cx.stop_propagation();
                                    }
                                    if key == "escape"
                                        && this.popup.is_none()
                                        && !this.quotes.is_empty()
                                    {
                                        this.quotes.clear();
                                        cx.notify();
                                        return cx.stop_propagation();
                                    }
                                    if event.keystroke.key == "enter"
                                        && event.keystroke.modifiers.secondary()
                                        && this.popup.is_none()
                                    {
                                        this.submit_now(cx);
                                        cx.stop_propagation();
                                    }
                                },
                            ))
                            .capture_action(cx.listener(
                                |this, _: &ui::input_actions::Paste, _, cx| {
                                    if this.paste_image(cx) {
                                        cx.stop_propagation();
                                    }
                                },
                            ))
                            .on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.input.read(cx).focus(window)
                                }),
                            )
                            .when(
                                !folded && active.is_some() || !self.files.is_empty(),
                                |this| {
                                    this.child(
                                        h_flex()
                                            .flex_wrap()
                                            .px_2()
                                            .pt_2()
                                            .gap_1()
                                            .children(active)
                                            .children(self.files.iter().enumerate().map(
                                                |(ix, path)| {
                                                    Chip::new(("context", ix), file_name(path))
                                                        .icon(
                                                            crate::explorer::file_icon(&file_name(
                                                                path,
                                                            ))
                                                            .0,
                                                        )
                                                        .color(Color::Info)
                                                        .on_remove(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.files.remove(ix);
                                                                cx.notify();
                                                            },
                                                        ))
                                                },
                                            )),
                                    )
                                },
                            )
                            .children(self.quotes.iter().enumerate().map(|(ix, (from, quote))| {
                                h_flex()
                                    .px_2()
                                    .pt_2()
                                    .gap_2()
                                    .child(
                                        Icon::new(IconName::Reply)
                                            .size(IconSize::Small)
                                            .color(Color::Accent),
                                    )
                                    .child(
                                        self.quote_card(
                                            ("quote", ix),
                                            "Reply to ",
                                            *from,
                                            quote,
                                            cx,
                                        )
                                        .flex_1(),
                                    )
                                    .child(
                                        IconButton::new(("unquote", ix), IconName::Close)
                                            .size(ButtonSize::Compact)
                                            .icon_size(IconSize::XSmall)
                                            .tooltip_with_key("Do not reply to it", "Esc")
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.quotes.remove(ix);
                                                this.input.read(cx).focus(window);
                                                cx.notify();
                                            })),
                                    )
                            }))
                            .child(
                                div()
                                    .w_full()
                                    .pl_3()
                                    .pr(rems_from_px(lerp(sending + cluster_width + 6., 12., open)))
                                    .pt(rems_from_px(lerp(3., 8., open)))
                                    .min_h(rems_from_px(lerp(
                                        COMPACT_HEIGHT,
                                        if self.zoomed { 64. } else { 56. },
                                        open,
                                    )))
                                    .child(self.input.clone()),
                            )
                            .children(toolbar)
                            .children(cluster)
                            .child(send),
                    )
                    .child(
                        h_flex()
                            .h(rems_from_px(16.))
                            .px_1()
                            .gap_1p5()
                            .when(busy, |this| {
                                this.child(Spinner::new().id("agent-busy").size(IconSize::XSmall))
                            })
                            .child(Label::new(note).size(LabelSize::XSmall).color(if busy {
                                Color::Muted
                            } else {
                                Color::Placeholder
                            })),
                    ),
            )
    }

    fn render_logins(&self, cx: &mut Context<Self>) -> Option<Div> {
        (self.phase == Phase::Idle && self.rpc.is_some() && !self.logins.is_empty()).then(|| {
            h_flex()
                .flex_wrap()
                .pb_2()
                .gap_1p5()
                .children(
                    self.logins
                        .iter()
                        .enumerate()
                        .map(|(ix, (id, name, line))| {
                            let (id, line) = (id.clone(), line.clone());
                            Button::new(("agent-login", ix), name.clone())
                                .icon(IconName::Key)
                                .size(ButtonSize::Compact)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if let Some(line) = line.clone() {
                                        let name = Self::name(cx);
                                        return act(window, cx, |workspace, window, cx| {
                                            workspace.sign_in_agent(name, line, window, cx)
                                        });
                                    }
                                    let Some(rpc) = this.rpc.clone() else {
                                        return;
                                    };
                                    this.phase = Phase::Starting;
                                    let reply =
                                        rpc.request("authenticate", json!({ "methodId": id }));
                                    cx.spawn(async move |this, cx| {
                                        let reply = reply.await;
                                        this.update(cx, |this, cx| match reply {
                                            Ok(_) => this.open_session(None, cx),
                                            Err(error) => this.fail(error, cx),
                                        })
                                        .ok();
                                    })
                                    .detach();
                                    cx.notify();
                                }))
                        }),
                )
        })
    }

    fn render_pill(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let colors = cx.theme().colors;
        let unseen = self.unseen;
        (!self.pill.rests_at(0.)).then(|| {
            let button = h_flex()
                .id("agent-end")
                .h(ui::fit(28., 23.))
                .pl_2()
                .pr_3()
                .gap_1p5()
                .rounded_full()
                .border_1()
                .border_color(if unseen {
                    colors.accent.opacity(0.55)
                } else {
                    colors.border
                })
                .bg(colors.elevated)
                .shadow(vec![gpui::BoxShadow {
                    color: colors.shadow.opacity(0.45),
                    offset: gpui::point(px(0.), px(4.)),
                    blur_radius: px(14.),
                    spread_radius: px(-2.),
                }])
                .cursor_pointer()
                .hover(|style| style.bg(colors.elevated.blend(colors.element_hover)))
                .child(
                    Icon::new(IconName::ArrowDown)
                        .size(IconSize::XSmall)
                        .color(if unseen {
                            Color::Accent
                        } else {
                            Color::Default
                        }),
                )
                .child(
                    Label::new(if unseen {
                        "New messages"
                    } else {
                        "Scroll to the end"
                    })
                    .size(LabelSize::Small),
                )
                .on_click(cx.listener(|this, _, _, cx| this.glide_down(cx)));
            self.pill.animate(
                "agent-end-place",
                h_flex()
                    .absolute()
                    .left_0()
                    .right_0()
                    .justify_center()
                    .child(button),
                |this, shown| this.bottom(px(lerp(2., 10., shown))).opacity(shown),
            )
        })
    }

    fn switch_agent(&mut self, name: String, cx: &mut Context<Self>) {
        settings::set("agent", json!(name), cx);
        self.reset(cx);
        self.opened(cx);
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme().colors;
        let weak = cx.entity().downgrade();
        let title = self.title().unwrap_or("New chat".into());
        let history = weak.clone();
        let chats = Select::new("agent-chats", title.clone())
            .icon(IconName::MessageSquare)
            .size(ButtonSize::Compact)
            .style(ButtonStyle::Ghost)
            .full_width()
            .tooltip("Switch chat")
            .option(
                SelectOption::new("New chat")
                    .icon(IconName::MessageSquarePlus)
                    .on_select({
                        let weak = weak.clone();
                        move |_, cx| {
                            weak.update(cx, |this, cx| this.new_chat(cx)).ok();
                        }
                    }),
            )
            .options(self.past.iter().map(|past| {
                let (id, weak) = (past.id.clone(), history.clone());
                SelectOption::new(past.title.chars().take(60).collect::<String>())
                    .detail(past.updated.clone())
                    .selected(self.session.as_deref() == Some(&past.id))
                    .on_select(move |_, cx| {
                        weak.update(cx, |this, cx| this.resume(id.clone(), cx)).ok();
                    })
            }));
        h_flex()
            .flex_none()
            .h(ui::toolbar_height(cx))
            .px_2()
            .gap_0p5()
            .border_b_1()
            .border_color(colors.border_variant)
            .child(div().flex_1().min_w_0().overflow_hidden().child(chats))
            .child(
                IconButton::new("agent-new", IconName::MessageSquarePlus)
                    .size(ButtonSize::Compact)
                    .tooltip("New chat")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.new_chat(cx);
                        this.input.read(cx).focus(window);
                    })),
            )
            .child(
                IconButton::new("agent-parallel", IconName::GitBranch)
                    .size(ButtonSize::Compact)
                    .tooltip_with_action(
                        "Do what you wrote in parallel, in its own copy of the project",
                        &workspace::StartParallel,
                        cx,
                    )
                    .on_click(|_, window, cx| {
                        window.dispatch_action(Box::new(workspace::StartParallel), cx)
                    }),
            )
            .when(self.zoomed, |this| {
                let shown = settings::flag("agent_summary", cx);
                this.child(
                    IconButton::new("agent-summary-toggle", IconName::PanelRight)
                        .size(ButtonSize::Compact)
                        .selected(shown)
                        .tooltip(if shown {
                            "Hide the summary"
                        } else {
                            "Show the summary"
                        })
                        .on_click(|_, _, cx| settings::toggle("agent_summary", cx)),
                )
            })
            .child(
                IconButton::new(
                    "agent-zoom",
                    if self.zoomed {
                        IconName::Minimize2
                    } else {
                        IconName::Maximize2
                    },
                )
                .size(ButtonSize::Compact)
                .selected(self.zoomed)
                .tooltip_with_action(
                    if self.zoomed {
                        "Back to the side"
                    } else {
                        "Full width"
                    },
                    &workspace::ZoomAgent,
                    cx,
                )
                .on_click(|_, window, cx| {
                    window.dispatch_action(Box::new(workspace::ZoomAgent), cx)
                }),
            )
            .child(
                IconButton::new("agent-menu", IconName::Ellipsis)
                    .size(ButtonSize::Compact)
                    .tooltip("Agent")
                    .on_click(move |event, window, cx| {
                        let weak = weak.clone();
                        ui::deploy_context_menu(
                            event.position(),
                            window,
                            cx,
                            move |menu, _, cx| {
                                let current = Self::name(cx);
                                let menu = agents::names(cx).into_iter().fold(
                                    menu.header("Agent"),
                                    |menu, name| {
                                        let (weak, picked) = (weak.clone(), name.clone());
                                        menu.item(
                                            ContextMenuItem::new(name.clone())
                                                .checked(name == current)
                                                .on_click(move |_, cx| {
                                                    weak.update(cx, |this, cx| {
                                                        this.switch_agent(picked.clone(), cx)
                                                    })
                                                    .ok();
                                                }),
                                        )
                                    },
                                );
                                let (restarted, updated) = (weak.clone(), weak.clone());
                                menu.separator()
                                    .entry(
                                        "Restart agent",
                                        Some(IconName::RotateCcw),
                                        move |_, cx| {
                                            restarted
                                                .update(cx, |this, cx| {
                                                    this.reset(cx);
                                                    this.start(cx);
                                                })
                                                .ok();
                                        },
                                    )
                                    .entry(
                                        "Update agent",
                                        Some(IconName::Download),
                                        move |_, cx| {
                                            updated.update(cx, |this, cx| this.reinstall(cx)).ok();
                                        },
                                    )
                                    .entry(
                                        "Agent settings",
                                        Some(IconName::Settings),
                                        |window, cx| {
                                            act(window, cx, |workspace, window, cx| {
                                                workspace.show_settings(Section::Agent, window, cx)
                                            })
                                        },
                                    )
                            },
                        );
                    }),
            )
            .child(
                IconButton::new("agent-close", IconName::Close)
                    .size(ButtonSize::Compact)
                    .tooltip_with_action("Close", &workspace::ToggleAgent, cx)
                    .on_click(|_, window, cx| {
                        window.dispatch_action(Box::new(workspace::ToggleAgent), cx)
                    }),
            )
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn reply_button(id: impl Into<ElementId>, ix: usize, cx: &mut Context<AgentPanel>) -> IconButton {
    IconButton::new(id, IconName::Reply)
        .size(ButtonSize::Compact)
        .icon_size(IconSize::XSmall)
        .tooltip("Reply")
        .on_click(cx.listener(move |this, _, window, cx| this.reply(ix, window, cx)))
}

fn copy_button(id: impl Into<ElementId>, text: String) -> IconButton {
    IconButton::new(id, IconName::Copy)
        .size(ButtonSize::Compact)
        .icon_size(IconSize::XSmall)
        .tooltip("Copy")
        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone())))
}

fn count_changes(part: &Value) -> Option<(PathBuf, usize, usize)> {
    let field = |key: &str| part[key].as_str().unwrap_or_default();
    let diff = similar::TextDiff::from_lines(field("oldText"), field("newText"));
    let count = |tag: ChangeTag| {
        diff.iter_all_changes()
            .filter(|change| change.tag() == tag)
            .count()
    };
    Some((
        part["path"].as_str()?.into(),
        count(ChangeTag::Insert),
        count(ChangeTag::Delete),
    ))
}

fn is_limit(text: &str) -> bool {
    let text = text.to_lowercase();
    [
        "usage limit",
        "-hour limit",
        "weekly limit",
        "rate limit",
        "usage credits",
        "credit balance",
        "quota",
        "hit your",
    ]
    .iter()
    .any(|part| text.contains(part))
}

pub fn inside(root: &Path, path: &Path) -> bool {
    let plain = path.is_absolute()
        && path
            .components()
            .all(|part| !matches!(part, std::path::Component::ParentDir));
    let real = path
        .ancestors()
        .find_map(|parent| crate::os::real(parent).ok());
    plain && path.starts_with(root) && real.is_some_and(|real| real.starts_with(root))
}

fn render_tool(
    ix: usize,
    tool: &Tool,
    root: &Path,
    weave: &mut Weave,
    cx: &mut Context<AgentPanel>,
) -> AnyElement {
    let colors = cx.theme().colors;
    let icon = match tool.kind.as_str() {
        "read" => IconName::Eye,
        "edit" => IconName::Pencil,
        "delete" => IconName::Trash,
        "move" => IconName::ArrowRight,
        "search" => IconName::Search,
        "execute" => IconName::Terminal,
        "think" => IconName::Brain,
        "fetch" => IconName::Globe,
        _ => IconName::Wrench,
    };
    let asking = tool.permission.is_some();
    let state = match tool.status.as_str() {
        _ if asking => Icon::new(IconName::Shield)
            .size(IconSize::XSmall)
            .color(Color::Warning)
            .into_any_element(),
        "completed" => Icon::new(IconName::Check)
            .size(IconSize::XSmall)
            .color(Color::Success)
            .into_any_element(),
        "failed" => Icon::new(IconName::Close)
            .size(IconSize::XSmall)
            .color(Color::Danger)
            .into_any_element(),
        _ => Spinner::new()
            .id(SharedString::from(format!("tool-spinner-{ix}")))
            .size(IconSize::XSmall)
            .into_any_element(),
    };
    let location = tool.location.clone();
    let expandable = !tool.content.is_empty() || !tool.pictures.is_empty();
    let open = tool.open && expandable;
    let title = tool.title.replace(&format!("{}/", root.display()), "");
    let (added, removed) = tool
        .changes
        .iter()
        .fold((0, 0), |sum, (_, added, removed)| {
            (sum.0 + added, sum.1 + removed)
        });
    let group = SharedString::from(format!("tool-row-{ix}"));
    v_flex()
        .w_full()
        .rounded_lg()
        .border_1()
        .overflow_hidden()
        .map(|this| match (asking, open) {
            (true, _) => this
                .border_color(colors.warning.opacity(0.5))
                .bg(colors.warning.opacity(0.05)),
            (_, true) => this
                .border_color(colors.border_variant)
                .bg(colors.element.opacity(0.4)),
            _ => this.border_color(gpui::transparent_black()),
        })
        .child(
            h_flex()
                .id(("tool", ix))
                .group(group.clone())
                .h(ui::fit(28., 23.))
                .px_2()
                .gap_2()
                .rounded_lg()
                .when(expandable, |this| {
                    this.cursor_pointer()
                        .hover(|style| style.bg(colors.element_hover))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(Entry::Tool(tool)) = this.entries.get_mut(ix) {
                                tool.open = !tool.open;
                            }
                            this.touch(ix, cx);
                        }))
                })
                .child(Icon::new(icon).size(IconSize::Small).color(Color::Muted))
                .child(
                    div().flex_1().min_w_0().child(
                        Label::new(title)
                            .size(LabelSize::Small)
                            .color(if asking { Color::Default } else { Color::Muted })
                            .truncate(),
                    ),
                )
                .when(added + removed > 0, |this| {
                    this.child(
                        Label::new(format!("+{added}"))
                            .size(LabelSize::XSmall)
                            .color(Color::Success)
                            .mono(),
                    )
                    .child(
                        Label::new(format!("−{removed}"))
                            .size(LabelSize::XSmall)
                            .color(Color::Danger)
                            .mono(),
                    )
                })
                .when_some(location, |this, (path, line)| {
                    this.child(
                        div()
                            .invisible()
                            .group_hover(group, |style| style.visible())
                            .child(
                                IconButton::new(("tool-open", ix), IconName::ArrowUpRight)
                                    .size(ButtonSize::Compact)
                                    .icon_size(IconSize::XSmall)
                                    .tooltip("Open file")
                                    .on_click(move |_, window, cx| {
                                        cx.stop_propagation();
                                        let (path, target) =
                                            (path.clone(), line.map(|line| Target::Line(line, 1)));
                                        act(window, cx, move |workspace, window, cx| {
                                            workspace.leave_chat(cx);
                                            workspace.open(path, target, window, cx)
                                        });
                                    }),
                            ),
                    )
                })
                .child(state),
        )
        .when(open && !tool.pictures.is_empty(), |this| {
            this.child(v_flex().w_full().p_2().gap_2().children(
                tool.pictures.iter().enumerate().map(|(at, path)| {
                    crate::viewer::image_view::thumbnail(
                        SharedString::from(format!("tool-picture-{ix}-{at}")),
                        path.clone(),
                        cx,
                    )
                }),
            ))
        })
        .when(open && !tool.content.is_empty(), |this| {
            this.child(
                ui::Faded::new(
                    ("tool-body", ix),
                    v_flex()
                        .w_full()
                        .max_h(rems_from_px(300.))
                        .border_t_1()
                        .border_color(colors.border_variant)
                        .bg(colors.code_block)
                        .p_2()
                        .font_mono(cx)
                        .text_size(rems_from_px(11.5))
                        .line_height(rems_from_px(17.))
                        .children(tool.content.iter().map(|part| render_part(part, weave, cx))),
                )
                .color(colors.code_block),
            )
        })
        .when_some(tool.permission.as_ref(), |this, permission| {
            this.child(
                v_flex()
                    .p_2()
                    .gap_2()
                    .border_t_1()
                    .border_color(colors.border_variant)
                    .child(
                        Label::new("Waiting for your approval")
                            .size(LabelSize::XSmall)
                            .color(Color::Warning),
                    )
                    .child(
                        h_flex().flex_wrap().gap_1p5().children(
                            permission
                                .options
                                .iter()
                                .enumerate()
                                .map(|(at, (id, name, allow))| {
                                    let id = id.clone();
                                    let first = *allow
                                        && permission.options.iter().position(|option| option.2)
                                            == Some(at);
                                    Button::new(
                                        SharedString::from(format!("permission-{ix}-{at}")),
                                        name.clone(),
                                    )
                                    .size(ButtonSize::Compact)
                                    .style(if first {
                                        ButtonStyle::Filled
                                    } else {
                                        ButtonStyle::Subtle
                                    })
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| this.answer(ix, Some(id.clone()), cx),
                                    ))
                                }),
                        ),
                    ),
            )
        })
        .into_any_element()
}

fn part_lines(part: &Value) -> Vec<(String, Option<ChangeTag>)> {
    if part["type"] != "diff" {
        let text = part["content"]["text"].as_str().unwrap_or_default();
        return vec![(
            text.lines()
                .filter(|line| !line.starts_with("```"))
                .take(200)
                .collect::<Vec<_>>()
                .join("\n"),
            None,
        )];
    }
    let field = |key: &str| part[key].as_str().unwrap_or_default().to_string();
    let (old, new) = (field("oldText"), field("newText"));
    let diff = similar::TextDiff::from_lines(&old, &new);
    let groups = diff.grouped_ops(2);
    let changes = groups
        .iter()
        .flatten()
        .flat_map(|op| diff.iter_changes(op))
        .take(DIFF_LINES)
        .map(|change| {
            let sign = match change.tag() {
                ChangeTag::Insert => "+",
                ChangeTag::Delete => "-",
                ChangeTag::Equal => " ",
            };
            (
                format!(
                    "{sign} {}",
                    change.value().trim_end_matches('\n').replace('\t', "    ")
                ),
                Some(change.tag()),
            )
        });
    std::iter::once((field("path"), None))
        .chain(changes)
        .collect()
}

fn render_part(part: &Value, weave: &mut Weave, cx: &App) -> AnyElement {
    let colors = cx.theme().colors;
    let id = format!("part-{}-{}", weave.entry, weave.next);
    let lines = part_lines(part).into_iter().map(|(text, tag)| {
        let color = match tag {
            Some(ChangeTag::Insert) => Some(colors.success),
            Some(ChangeTag::Delete) => Some(colors.danger),
            Some(ChangeTag::Equal) => None,
            None => {
                return div()
                    .w_full()
                    .text_color(colors.text_muted)
                    .child(weave.text(text, Vec::new(), 17., false, cx));
            }
        };
        div()
            .min_w_full()
            .px_1()
            .whitespace_nowrap()
            .when_some(color, |this, color| {
                this.bg(color.opacity(0.12)).text_color(color)
            })
            .child(weave.text(text, Vec::new(), 17., true, cx))
    });
    let mut lines = lines.collect::<Vec<_>>();
    if part["type"] != "diff" {
        return v_flex().w_full().children(lines).into_any_element();
    }
    let path = lines.remove(0);
    v_flex()
        .w_full()
        .child(path.pb_1())
        .child(ui::Sideways::new(id, v_flex().children(lines)))
        .into_any_element()
}

const QUOTE_MAX: usize = 2000;
const FLASH: Duration = Duration::from_millis(1500);

fn quoted(text: &str) -> String {
    let lines = text.lines().map(|line| format!("> {line}\n"));
    lines.collect::<String>() + "\n"
}

fn split_quote(text: &str) -> (Vec<String>, &str) {
    let (mut quotes, mut end, mut fresh) = (Vec::<String>::new(), 0, true);
    for line in text.split_inclusive('\n') {
        if let Some(said) = line.strip_prefix('>') {
            let said = said.strip_prefix(' ').unwrap_or(said);
            match quotes.last_mut().filter(|_| !fresh) {
                Some(last) => last.push_str(said),
                None => quotes.push(said.into()),
            }
            fresh = false;
        } else if end > 0 && line.trim().is_empty() {
            fresh = true;
        } else {
            break;
        }
        end += line.len();
    }
    let quotes = quotes.iter().map(|one| one.trim().to_string());
    (quotes.collect(), &text[end..])
}

fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_command(text: &str) -> bool {
    text.strip_prefix('/')
        .and_then(|rest| rest.split_whitespace().next())
        .is_some_and(|name| text[1..].starts_with(name) && !name.contains('/'))
}

fn compacted(call: &Value) -> String {
    let facts = &call["rawOutput"];
    let how = if facts["trigger"] == "automatic" {
        " on its own"
    } else {
        ""
    };
    if let Some((from, to)) = facts["preTokens"]
        .as_u64()
        .zip(facts["postTokens"].as_u64())
    {
        let [from, to] = [from, to].map(|tokens| tokens.div_ceil(1000));
        return format!("Conversation compacted{how}, from {from}k to {to}k tokens");
    }
    match call["status"].as_str() {
        Some("completed") => "Conversation compacted",
        Some("failed") => "The conversation could not be compacted",
        _ => "Compacting the conversation…",
    }
    .into()
}

pub fn is_picture(path: &Path) -> bool {
    path.extension()
        .and_then(|end| end.to_str())
        .is_some_and(|end| {
            end.eq_ignore_ascii_case("svg")
                || crate::viewer::image_view::KINDS
                    .iter()
                    .any(|kind| end.eq_ignore_ascii_case(kind))
        })
}

fn picture(part: &Value) -> Option<Value> {
    let path = crate::language::lsp::from_uri(
        part["uri"]
            .as_str()
            .filter(|_| part["type"] == "resource_link")?,
    )?;
    let kind = match path.extension()?.to_str()?.to_lowercase().as_str() {
        "png" => "png",
        "jpg" | "jpeg" => "jpeg",
        "gif" => "gif",
        "webp" => "webp",
        _ => return None,
    };
    let small = std::fs::metadata(&path).is_ok_and(|meta| meta.len() <= 3_700_000);
    let bytes = std::fs::read(&path).ok().filter(|_| small)?;
    Some(
        json!({ "type": "image", "mimeType": format!("image/{kind}"), "data": base64::engine::general_purpose::STANDARD.encode(bytes), "uri": part["uri"] }),
    )
}

impl Render for AgentPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let hidden = self.settle_view(window, cx);
        self.page.clear();
        let solid = Hsla {
            a: 1.,
            ..colors.surface
        };
        let drop_hint = || {
            div()
                .absolute()
                .inset_0()
                .p_3()
                .invisible()
                .hover(|style| style)
                .child(
                    h_flex()
                        .size_full()
                        .justify_center()
                        .gap_2()
                        .rounded_lg()
                        .border_2()
                        .border_dashed()
                        .border_color(colors.accent)
                        .bg(colors.elevated.opacity(0.94))
                        .child(Icon::new(IconName::Paperclip).color(Color::Accent))
                        .child(Label::new("Drop to attach").medium()),
                )
        };
        v_flex()
            .size_full()
            .id("agent-drop")
            .relative()
            .group("agent-drop")
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.take_files(paths.paths(), window, cx)
            }))
            .on_drop(cx.listener(|this, path: &DraggedPath, window, cx| {
                this.take_files(std::slice::from_ref(&path.0), window, cx)
            }))
            .when(self.watched.is_none(), |this| {
                this.child(self.render_header(cx))
            })
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(
                                v_flex()
                                    .id("agent-words")
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .right_0()
                                    .bottom(self.dock.get())
                                    .track_focus(&self.words)
                                    .on_key_down(cx.listener(Self::words_key))
                                    .on_mouse_down(MouseButton::Left, cx.listener(Self::words_down))
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(Self::words_menu),
                                    )
                                    .on_mouse_move(cx.listener(Self::words_drag))
                                    .on_mouse_up(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, _| this.dragging = false),
                                    )
                                    .map(|this| {
                                        if self.entries.is_empty() && self.watched.is_none() {
                                            return this.child(self.render_empty(cx));
                                        }
                                        this.child(
                                            list(
                                                self.list.clone(),
                                                cx.processor(|this, ix: usize, window, cx| {
                                                    this.render_entry(ix, window, cx)
                                                }),
                                            )
                                            .size_full(),
                                        )
                                    })
                                    .when(hidden > px(4.), |this| {
                                        let fade = linear_gradient(
                                            180.,
                                            linear_color_stop(solid.opacity(0.), 0.),
                                            linear_color_stop(solid, 1.),
                                        );
                                        this.child(
                                            div()
                                                .absolute()
                                                .left_0()
                                                .right_0()
                                                .bottom_0()
                                                .h(px(40.))
                                                .opacity((hidden / px(32.)).min(1.))
                                                .bg(fade),
                                        )
                                    })
                                    .children(self.render_pill(cx))
                                    .children(self.render_picked_bar(cx)),
                            )
                            .when(self.watched.is_none(), |this| {
                                this.child(self.render_composer(window, cx))
                            }),
                    )
                    .when(self.has_summary(window, cx), |this| {
                        this.child(self.render_summary(cx))
                    }),
            )
            .child(
                drop_hint().group_drag_over::<ExternalPaths>("agent-drop", |style| style.visible()),
            )
            .child(
                drop_hint().group_drag_over::<DraggedPath>("agent-drop", |style| style.visible()),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{asks_trust, compacted, inside, is_command, is_limit};
    use std::path::Path;

    #[test]
    fn quotes_are_told_from_what_you_say() {
        let sent = super::quoted("one\n\ntwo") + &super::quoted("three") + "why?\n> no";
        assert_eq!(
            super::split_quote(&sent),
            (vec!["one\n\ntwo".into(), "three".into()], "why?\n> no")
        );
        assert_eq!(super::split_quote("hi"), (Vec::new(), "hi"));
    }

    #[test]
    fn commands_are_told_from_paths() {
        assert!(is_command("/compact") && is_command("/mcp:docs:find two words"));
        assert!(!is_command("/home/me/a.rs is broken") && !is_command("/ compact"));
        assert!(!is_command("look at /compact") && !is_command("/"));
    }

    #[test]
    fn compacting_says_what_it_did() {
        let call = serde_json::json!({ "status": "completed", "rawOutput": { "trigger": "automatic", "preTokens": 812_400, "postTokens": 31_000 } });
        assert_eq!(
            compacted(&call),
            "Conversation compacted on its own, from 813k to 31k tokens"
        );
    }

    #[test]
    fn limits_are_not_failures() {
        assert!(
            is_limit("You've hit your 5-hour limit · resets 2:50pm · out of usage credits")
                && is_limit("429 rate limit exceeded")
        );
        assert!(
            !is_limit("The agent could not start: no such file")
                && !is_limit("The answer reached the token limit.")
        );
    }

    #[test]
    fn knows_when_an_agent_wants_trust() {
        assert!(asks_trust(
            "Invalid request: Workspace Trust Required: /a is not trusted. Start the ACP server with --trust"
        ));
        assert!(!asks_trust("Authentication required"));
    }

    #[test]
    fn writes_stay_in_the_project() {
        let root = crate::os::real(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
        assert!(inside(&root, &root.join("src/new/file.rs")));
        assert!(!inside(&root, &root.join("../other.rs")));
        assert!(!inside(&root, Path::new("/etc/passwd")));
        assert!(!inside(&root, Path::new("src/main.rs")));
    }
}
