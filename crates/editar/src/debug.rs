pub mod agent;
mod launch;
pub mod view;

use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    net::TcpStream,
    path::{Path, PathBuf},
    rc::Rc,
    sync::OnceLock,
    time::Duration,
};

use futures::{
    FutureExt, StreamExt,
    channel::{mpsc, oneshot},
    future::{Either, LocalBoxFuture, select},
};
use gpui::{EventEmitter, FocusHandle, Task, UniformListScrollHandle};
use regex::Regex;
use serde_json::{Value, json};
use ui::prelude::*;

pub use launch::{Adapter, Launch, configured, is_adapter, names};

use crate::{
    editor::Editor,
    git,
    language::rpc::{Incoming, Rpc},
    settings,
};

const LINES: usize = 5000;
const CHILDREN: usize = 500;

pub enum DebugEvent {
    Started,
    Halted(PathBuf, usize),
    Ended,
    Missing(Launch),
    Choose(Launch, Vec<PathBuf>),
    Message(String, bool),
    Terminal(String, PathBuf, String),
}

#[derive(Clone, Default, PartialEq)]
pub struct Break {
    pub line: usize,
    pub condition: String,
    pub log: String,
    pub off: bool,
    pub refused: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Tone {
    Plain,
    Error,
    Note,
    Input,
}

struct Line {
    text: SharedString,
    tone: Tone,
}

struct Frame {
    id: u64,
    name: SharedString,
    path: Option<PathBuf>,
    line: usize,
    faint: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum What {
    Scope(bool),
    Value,
    Watch(usize),
}

struct Node {
    what: What,
    trail: String,
    depth: usize,
    name: SharedString,
    value: SharedString,
    kind: SharedString,
    reference: u64,
    parent: u64,
    expression: Option<String>,
    open: bool,
}

#[derive(Clone, PartialEq)]
pub enum Phase {
    Starting(&'static str),
    Running,
    Stopped(SharedString),
}

struct Link {
    rpc: Rpc,
    can: Value,
    ready: Option<oneshot::Sender<()>>,
    _task: Task<()>,
}

struct Session {
    launch: Launch,
    phase: Phase,
    links: Vec<Link>,
    port: u16,
    active: usize,
    turn: usize,
    thread: u64,
    threads: Vec<(u64, SharedString)>,
    frames: Vec<Frame>,
    frame: usize,
    filters: Vec<(String, SharedString, bool)>,
    placed: HashMap<(usize, u64), (PathBuf, usize)>,
    until: Option<(PathBuf, usize)>,
    quiet: bool,
    pausing: bool,
    code: Option<i64>,
    work: Option<Task<()>>,
}

pub struct Debugger {
    root: Option<PathBuf>,
    breaks: BTreeMap<PathBuf, Vec<Break>>,
    watches: Vec<String>,
    session: Option<Session>,
    last: Option<Launch>,
    pub chosen: Option<String>,
    nodes: Vec<Node>,
    flipped: HashSet<String>,
    lines: VecDeque<Line>,
    unfinished: bool,
    selected: [usize; 2],
    scrolls: [UniformListScrollHandle; 3],
    pub focus: [FocusHandle; 2],
    input: Entity<ui::TextInput>,
    _input: gpui::Subscription,
}

impl EventEmitter<DebugEvent> for Debugger {}

pub fn can_break(path: &Path) -> bool {
    let extension = path.extension().unwrap_or_default().to_string_lossy();
    "rs c h cc cpp cxx hpp hh m mm odin zig py js mjs cjs jsx ts mts cts tsx vue svelte astro go php"
        .split(' ')
        .any(|known| extension.eq_ignore_ascii_case(known))
}

fn plain(text: &str) -> String {
    static CODES: OnceLock<Regex> = OnceLock::new();
    let codes = CODES.get_or_init(|| {
        Regex::new(r"\x1b(?:\[[0-9;?]*[A-Za-z]|\][^\x07\x1b]*(?:\x07|\x1b\\))")
            .expect("valid pattern")
    });
    codes
        .replace_all(text, "")
        .replace('\t', "    ")
        .replace('\r', "")
}

fn one_line(value: &Value) -> SharedString {
    let text = value.as_str().unwrap_or_default();
    let short: String = text.chars().take(400).collect();
    short
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .into()
}

fn grow(
    rpc: Rpc,
    reference: u64,
    depth: usize,
    trail: String,
    flipped: Rc<HashSet<String>>,
) -> LocalBoxFuture<'static, Vec<Node>> {
    async move {
        let reply = rpc
            .request("variables", json!({ "variablesReference": reference }))
            .await;
        let found = match reply {
            Ok(mut reply) => reply["variables"].take(),
            Err(issue) => json!([{ "name": "", "value": issue }]),
        };
        let mut out = Vec::new();
        let all = found.as_array().cloned().unwrap_or_default();
        for item in all.iter().take(CHILDREN) {
            let name = item["name"].as_str().unwrap_or_default();
            let trail = format!("{trail}\u{1}{name}");
            let children = item["variablesReference"].as_u64().unwrap_or(0);
            let open = children > 0 && flipped.contains(&trail) && depth < 12;
            out.push(Node {
                what: What::Value,
                trail: trail.clone(),
                depth,
                name: name.to_string().into(),
                value: one_line(&item["value"]),
                kind: one_line(&item["type"]),
                reference: children,
                parent: reference,
                expression: item["evaluateName"].as_str().map(str::to_string),
                open,
            });
            if open {
                out.extend(grow(rpc.clone(), children, depth + 1, trail, flipped.clone()).await);
            }
        }
        if all.len() > CHILDREN {
            out.push(Node {
                what: What::Value,
                trail: String::new(),
                depth,
                name: format!("{} more", all.len() - CHILDREN).into(),
                value: "".into(),
                kind: "".into(),
                reference: 0,
                parent: 0,
                expression: None,
                open: false,
            });
        }
        out
    }
    .boxed_local()
}

fn watch_node(ix: usize, text: &str, value: SharedString) -> Node {
    Node {
        what: What::Watch(ix),
        trail: format!("watch\u{1}{text}"),
        depth: 0,
        name: text.to_string().into(),
        value,
        kind: "".into(),
        reference: 0,
        parent: 0,
        expression: Some(text.into()),
        open: false,
    }
}

impl Debugger {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            ui::TextInput::new(cx)
                .placeholder("Evaluate an expression")
                .mono()
                .borderless()
        });
        let subscription = cx.subscribe(&input, |this, input, event, cx| {
            if *event == ui::TextInputEvent::Submitted {
                let text = input.read(cx).text().trim().to_string();
                input.update(cx, |input, cx| input.clear(cx));
                this.evaluate(text, cx);
            }
        });
        Self {
            root: None,
            breaks: BTreeMap::new(),
            watches: Vec::new(),
            session: None,
            last: None,
            chosen: None,
            nodes: Vec::new(),
            flipped: HashSet::new(),
            lines: VecDeque::new(),
            unfinished: false,
            selected: [0; 2],
            scrolls: Default::default(),
            focus: [
                cx.focus_handle().tab_stop(true),
                cx.focus_handle().tab_stop(true),
            ],
            input,
            _input: subscription,
        }
    }

    pub fn set_root(&mut self, root: Option<&Path>, cx: &mut Context<Self>) {
        if self.root.as_deref() == root {
            return;
        }
        self.close(cx);
        (self.breaks, self.watches, self.last, self.chosen) = Default::default();
        self.lines.clear();
        self.root = root.map(Path::to_path_buf);
        if let Some(root) = root {
            let mut saved = settings::state()["debug"][root.to_string_lossy().as_ref()].take();
            self.watches = crate::language::lsp::strings(&saved["watches"]).unwrap_or_default();
            for (path, list) in saved["breaks"].as_object_mut().into_iter().flatten() {
                let list = list.as_array().into_iter().flatten().map(|one| Break {
                    line: one["line"].as_u64().unwrap_or(0) as usize,
                    condition: one["condition"].as_str().unwrap_or_default().into(),
                    log: one["log"].as_str().unwrap_or_default().into(),
                    off: one["off"] == true,
                    refused: false,
                });
                self.breaks.insert(path.into(), list.collect());
            }
        }
        self.idle_nodes();
        cx.notify();
    }

    fn save(&self, cx: &mut Context<Self>) {
        let Some(root) = &self.root else { return };
        let root = root.to_string_lossy().into_owned();
        let breaks: serde_json::Map<_, _> = self
            .breaks
            .iter()
            .map(|(path, list)| {
                let list: Vec<_> = list
                    .iter()
                    .map(|one| json!({ "line": one.line, "condition": one.condition, "log": one.log, "off": one.off }))
                    .collect();
                (path.to_string_lossy().into_owned(), list.into())
            })
            .collect();
        let saved = json!({ "breaks": breaks, "watches": self.watches });
        git::query(cx, move || {
            settings::update_state(|state| {
                if !state["debug"].is_object() {
                    state["debug"] = json!({});
                }
                state["debug"][root] = saved;
            })
        })
        .detach();
    }

    pub fn is_active(&self) -> bool {
        self.session.is_some()
    }

    pub fn phase(&self) -> Option<&Phase> {
        self.session.as_ref().map(|session| &session.phase)
    }

    pub fn is_stopped(&self) -> bool {
        matches!(self.phase(), Some(Phase::Stopped(_)))
    }

    pub fn title(&self) -> Option<&str> {
        Some(&self.session.as_ref()?.launch.name)
    }

    pub fn breaks_in(&self, path: &Path) -> &[Break] {
        self.breaks.get(path).map_or(&[], Vec::as_slice)
    }

    pub fn place(&self, path: &Path) -> Option<(usize, bool)> {
        let session = self.session.as_ref()?;
        let frame = session.frames.get(session.frame)?;
        (frame.path.as_deref() == Some(path) && frame.line > 0).then(|| {
            let above = &session.frames[..session.frame];
            (frame.line - 1, above.iter().all(|frame| frame.faint))
        })
    }

    pub fn locals(&self) -> Vec<(SharedString, SharedString)> {
        let mut scope = false;
        let mut out = Vec::new();
        for node in &self.nodes {
            match node.what {
                What::Scope(locals) => scope = locals,
                What::Watch(_) => scope = false,
                What::Value
                    if scope
                        && node.depth == 1
                        && !node.value.is_empty()
                        && !node.value.starts_with("0x") =>
                {
                    out.push((node.name.clone(), node.value.clone()))
                }
                What::Value => {}
            }
        }
        out
    }

    pub fn toggle_break(&mut self, path: &Path, line: usize, cx: &mut Context<Self>) {
        let list = self.breaks.entry(path.into()).or_default();
        match list.iter().position(|one| one.line == line) {
            Some(ix) => drop(list.remove(ix)),
            None => {
                list.push(Break {
                    line,
                    ..Default::default()
                });
                list.sort_by_key(|one| one.line);
            }
        }
        self.breaks_changed(path, cx);
    }

    pub fn change_break(
        &mut self,
        path: &Path,
        line: usize,
        change: impl FnOnce(&mut Break),
        cx: &mut Context<Self>,
    ) {
        if !self.breaks_in(path).iter().any(|one| one.line == line) {
            self.toggle_break(path, line, cx);
        }
        if let Some(one) = self
            .breaks
            .get_mut(path)
            .and_then(|list| list.iter_mut().find(|one| one.line == line))
        {
            change(one);
        }
        self.breaks_changed(path, cx);
    }

    fn clear_breaks(&mut self, cx: &mut Context<Self>) {
        for path in self.breaks.keys().cloned().collect::<Vec<_>>() {
            self.breaks.insert(path.clone(), Vec::new());
            self.breaks_changed(&path, cx);
        }
    }

    pub fn move_breaks(&mut self, path: &Path, lines: &[usize], cx: &mut Context<Self>) {
        let Some(list) = self.breaks.get_mut(path) else {
            return;
        };
        for (one, line) in list.iter_mut().zip(lines) {
            one.line = *line;
        }
        list.dedup_by_key(|one| one.line);
        self.save(cx);
        cx.notify();
    }

    fn breaks_changed(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self.session.is_some() {
            for ix in 0..self
                .session
                .as_ref()
                .map_or(0, |session| session.links.len())
            {
                let sent = self.send_breaks(ix, path, cx);
                cx.spawn(async move |_, _| sent.await).detach();
            }
        }
        if self.breaks_in(path).is_empty() {
            self.breaks.remove(path);
        }
        self.save(cx);
        cx.notify();
    }

    fn send_breaks(&mut self, ix: usize, path: &Path, cx: &mut Context<Self>) -> Task<()> {
        let Some((session, link)) = self
            .session
            .as_ref()
            .and_then(|session| Some((session, session.links.get(ix)?)))
        else {
            return Task::ready(());
        };
        let known = self.breaks_in(path).iter().filter(|one| !one.off).cloned();
        let mut wanted: Vec<Break> = known.collect();
        if let Some((_, line)) = session.until.as_ref().filter(|(place, _)| place == path)
            && !wanted.iter().any(|one| one.line == *line)
        {
            wanted.push(Break {
                line: *line,
                ..Default::default()
            });
        }
        let list: Vec<_> = wanted
            .iter()
            .map(|one| {
                let mut out = json!({ "line": one.line + 1 });
                if !one.condition.is_empty() {
                    out["condition"] = one.condition.clone().into();
                }
                if !one.log.is_empty() {
                    out["logMessage"] = one.log.clone().into();
                }
                out
            })
            .collect();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let reply = link.rpc.request(
            "setBreakpoints",
            json!({ "source": { "path": path, "name": name }, "breakpoints": list, "sourceModified": false }),
        );
        let path = path.to_path_buf();
        cx.spawn(async move |this, cx| {
            let reply = reply.await;
            this.update(cx, |this, cx| {
                let Ok(reply) = reply else { return };
                let results = reply["breakpoints"].as_array().cloned().unwrap_or_default();
                for (one, result) in wanted.iter().zip(&results) {
                    if let (Some(session), Some(id)) = (&mut this.session, result["id"].as_u64()) {
                        session.placed.insert((ix, id), (path.clone(), one.line));
                    }
                    this.judge(&path, one.line, result);
                }
                cx.notify();
            })
            .ok();
        })
    }

    fn judge(&mut self, path: &Path, line: usize, result: &Value) {
        if let Some(one) = self
            .breaks
            .get_mut(path)
            .and_then(|list| list.iter_mut().find(|one| one.line == line))
        {
            one.refused = result["verified"] == false;
        }
    }

    fn print(&mut self, text: &str, tone: Tone) {
        let text = plain(text);
        for part in text.split_inclusive('\n') {
            let line = part.trim_end_matches('\n');
            match self
                .lines
                .back_mut()
                .filter(|last| self.unfinished && last.tone == tone)
            {
                Some(last) => last.text = format!("{}{line}", last.text).into(),
                None => self.lines.push_back(Line {
                    text: line.to_string().into(),
                    tone,
                }),
            }
            self.unfinished = !part.ends_with('\n');
        }
        while self.lines.len() > LINES {
            self.lines.pop_front();
        }
        self.scrolls[2].scroll_to_item(
            self.lines.len().saturating_sub(1),
            gpui::ScrollStrategy::Bottom,
        );
    }

    fn say(&mut self, text: impl AsRef<str>, tone: Tone) {
        self.unfinished = false;
        self.print(&format!("{}\n", text.as_ref()), tone);
    }

    pub fn restart(&mut self, cx: &mut Context<Self>) {
        if let Some(launch) = self.last.clone() {
            self.start(launch, cx);
        }
    }

    pub fn start(&mut self, launch: Launch, cx: &mut Context<Self>) {
        let again = self.session.is_some();
        self.close(cx);
        self.lines.clear();
        self.last = Some(launch.clone());
        self.say(format!("Debugging {}", launch.name), Tone::Note);
        if let Some(note) = &launch.note {
            self.say(note, Tone::Error);
        }
        let task = cx.spawn({
            let launch = launch.clone();
            async move |this, cx| {
                if again {
                    cx.background_executor()
                        .timer(Duration::from_millis(400))
                        .await;
                }
                if let Err(issue) = Self::begin(launch, &this, cx).await {
                    this.update(cx, |this, cx| this.fail(issue, cx)).ok();
                }
            }
        });
        self.session = Some(Session {
            phase: Phase::Starting(if launch.build.is_some() {
                "Building…"
            } else {
                "Starting…"
            }),
            quiet: false,
            pausing: false,
            launch,
            links: Vec::new(),
            port: 0,
            active: 0,
            turn: 0,
            thread: 0,
            threads: Vec::new(),
            frames: Vec::new(),
            frame: 0,
            filters: Vec::new(),
            placed: HashMap::new(),
            until: None,
            code: None,
            work: Some(task),
        });
        cx.emit(DebugEvent::Started);
        cx.notify();
    }

    async fn begin(
        mut launch: Launch,
        this: &gpui::WeakEntity<Self>,
        cx: &mut gpui::AsyncApp,
    ) -> Result<(), String> {
        let gone = |_| "The debugger was closed".to_string();
        let rust = launch
            .build
            .as_ref()
            .is_some_and(|command| command[0] == "cargo");
        if let Some(command) = launch.build.take() {
            let (sender, mut lines) = mpsc::unbounded();
            let cwd = launch.cwd.clone();
            let work = cx.background_spawn(async move { launch::build(&command, &cwd, &sender) });
            while let Some(line) = lines.next().await {
                this.update(cx, |this, cx| {
                    this.say(line, Tone::Plain);
                    cx.notify();
                })
                .map_err(gone)?;
            }
            let mut made = work.await?;
            if launch.config["program"].is_null() {
                match made.len() {
                    0 => return Err("There is no program to run here".into()),
                    1 => launch.config["program"] = json!(made.remove(0)),
                    _ => {
                        return this
                            .update(cx, |this, cx| {
                                this.close(cx);
                                cx.emit(DebugEvent::Choose(launch, made));
                            })
                            .map_err(gone);
                    }
                }
            }
        }
        let adapter = launch.adapter;
        let cwd = launch.cwd.clone();
        let opened = cx.background_spawn(async move {
            let start = adapter.start(rust)?;
            let quiet =
                matches!(&start, launch::Start::Pipe(command) if command[0].contains("gdb"));
            Some(launch::open(start, &cwd).map(|open| (open, quiet)))
        });
        let Some(opened) = opened.await else {
            return this
                .update(cx, |this, cx| {
                    let whole = this.last.clone().unwrap_or(launch);
                    this.close(cx);
                    cx.emit(DebugEvent::Missing(whole));
                })
                .map_err(gone);
        };
        let ((wire, port), quiet) = opened?;
        this.update(cx, |this, cx| {
            if let Some(session) = &mut this.session {
                (session.port, session.quiet) = (port, quiet);
                session.phase = Phase::Starting("Starting…");
            }
            this.link(wire, launch.config, cx);
        })
        .map_err(gone)
    }

    fn link(
        &mut self,
        (rpc, mut incoming): (Rpc, mpsc::UnboundedReceiver<Incoming>),
        config: Value,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = &mut self.session else {
            return;
        };
        let ix = session.links.len();
        let (ready, is_ready) = oneshot::channel();
        let listen = cx.spawn(async move |this, cx| {
            while let Some(first) = incoming.next().await {
                let mut batch = vec![first];
                while let Ok(next) = incoming.try_recv() {
                    batch.push(next);
                }
                let kept = this.update(cx, |this, cx| {
                    for message in batch {
                        this.handle(ix, message, cx);
                    }
                    cx.notify();
                });
                if kept.is_err() {
                    break;
                }
            }
        });
        session.links.push(Link {
            rpc: rpc.clone(),
            can: Value::Null,
            ready: Some(ready),
            _task: listen,
        });
        let asked = config["request"].as_str().unwrap_or("launch").to_string();
        let work = cx.spawn(async move |this, cx| {
            let outcome: Result<(), String> = async {
                let can = rpc
                    .request(
                        "initialize",
                        json!({
                            "clientID": "editar", "clientName": "EditAR", "adapterID": config["type"].as_str().unwrap_or("editar"),
                            "locale": "en", "pathFormat": "path", "linesStartAt1": true, "columnsStartAt1": true,
                            "supportsVariableType": true, "supportsRunInTerminalRequest": true, "supportsStartDebuggingRequest": true,
                        }),
                    )
                    .await?;
                this.update(cx, |this, _| this.learn(ix, can)).ok();
                let launched = Box::pin(rpc.request(&asked, config));
                let launched = match select(launched, is_ready).await {
                    Either::Left((reply, waiting)) => {
                        reply?;
                        waiting.await.ok();
                        None
                    }
                    Either::Right((_, launched)) => Some(launched),
                };
                let sent = this.update(cx, |this, cx| {
                    let paths: Vec<_> = this.breaks.keys().cloned().collect();
                    let filters = this.filters();
                    let mut sent: Vec<_> = paths.iter().map(|path| this.send_breaks(ix, path, cx)).collect();
                    if let Some(filters) = filters {
                        let reply = rpc.request("setExceptionBreakpoints", filters);
                        sent.push(cx.spawn(async move |_, _| drop(reply.await)));
                    }
                    sent
                });
                futures::future::join_all(sent.map_err(|_| String::new())?).await;
                let done = rpc.request("configurationDone", json!({}));
                if let Some(launched) = launched {
                    launched.await?;
                }
                done.await.ok();
                Ok(())
            }
            .await;
            this.update(cx, |this, cx| match outcome {
                Ok(()) => {
                    if let Some(session) = &mut this.session
                        && matches!(session.phase, Phase::Starting(_))
                    {
                        session.phase = Phase::Running;
                    }
                    cx.notify();
                }
                Err(issue) if ix == 0 => this.fail(issue, cx),
                Err(issue) => {
                    this.say(issue, Tone::Error);
                    cx.notify();
                }
            })
            .ok();
        });
        if ix == 0 {
            session.work = Some(work);
        } else {
            work.detach();
        }
    }

    fn learn(&mut self, ix: usize, can: Value) {
        let Some(session) = &mut self.session else {
            return;
        };
        if session.filters.is_empty() {
            let filters = can["exceptionBreakpointFilters"].as_array();
            session.filters = filters
                .into_iter()
                .flatten()
                .filter_map(|one| {
                    let id = one["filter"].as_str()?.to_string();
                    let label = one["label"].as_str().unwrap_or(&id).to_string();
                    let known = !label.starts_with("Ada ");
                    known.then(|| (id, label.into(), one["default"] == true))
                })
                .collect();
        }
        if let Some(link) = session.links.get_mut(ix) {
            link.can = can;
        }
    }

    fn filters(&self) -> Option<Value> {
        let filters = &self.session.as_ref()?.filters;
        let on: Vec<_> = filters
            .iter()
            .filter(|(.., on)| *on)
            .map(|(id, ..)| id)
            .collect();
        (!filters.is_empty()).then(|| json!({ "filters": on }))
    }

    fn flip_filter(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(session) = &mut self.session {
            session.filters[ix].2 = !session.filters[ix].2;
            if let Some(filters) = self.filters() {
                for link in self.session.iter().flat_map(|session| &session.links) {
                    drop(link.rpc.request("setExceptionBreakpoints", filters.clone()));
                }
            }
            cx.notify();
        }
    }

    fn fail(&mut self, issue: String, cx: &mut Context<Self>) {
        if self.session.is_some() {
            self.say(&issue, Tone::Error);
            self.close(cx);
            cx.emit(DebugEvent::Message(issue, true));
        }
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.session.take() else {
            return;
        };
        let end = !session.launch.attaches();
        let waiting: Vec<_> = session
            .links
            .iter()
            .rev()
            .map(|link| {
                link.rpc.request(
                    "disconnect",
                    json!({ "restart": false, "terminateDebuggee": end }),
                )
            })
            .collect();
        let rpcs: Vec<_> = session.links.into_iter().map(|link| link.rpc).collect();
        let timer = cx.background_executor().timer(Duration::from_secs(2));
        cx.background_spawn(async move {
            select(
                Box::pin(futures::future::join_all(waiting)),
                Box::pin(timer),
            )
            .await;
            drop(rpcs);
        })
        .detach();
        for one in self.breaks.values_mut().flatten() {
            one.refused = false;
        }
        self.idle_nodes();
        cx.emit(DebugEvent::Ended);
        cx.notify();
    }

    fn idle_nodes(&mut self) {
        let list = self.watches.iter().enumerate();
        self.nodes = list
            .map(|(ix, text)| watch_node(ix, text, "".into()))
            .collect();
    }

    fn handle(&mut self, ix: usize, message: Incoming, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        match message {
            Incoming::Closed(tail) if ix == 0 => {
                if !tail.trim().is_empty() && session.code.is_none() {
                    self.say(tail.trim(), Tone::Error);
                }
                self.fail("The debugger closed".into(), cx);
            }
            Incoming::Closed(_) => {}
            Incoming::Request { id, method, params } => {
                let Some(rpc) = session.links.get(ix).map(|link| link.rpc.clone()) else {
                    return;
                };
                match method.as_str() {
                    "runInTerminal" => {
                        let args =
                            crate::language::lsp::strings(&params["args"]).unwrap_or_default();
                        let set = params["env"].as_object().into_iter().flatten();
                        let set =
                            set.filter_map(|(name, value)| Some((name.as_str(), value.as_str()?)));
                        let command = terminal_line(&args, set);
                        let folder = params["cwd"]
                            .as_str()
                            .map_or(session.launch.cwd.clone(), PathBuf::from);
                        cx.emit(DebugEvent::Terminal(
                            session.launch.name.clone(),
                            folder,
                            command,
                        ));
                        rpc.respond(id, Ok(json!({})));
                    }
                    "startDebugging" => {
                        let mut config = params["configuration"].clone();
                        config["request"] = params["request"].clone();
                        rpc.respond(id, Ok(json!({})));
                        let port = session.port;
                        if port == 0 {
                            return;
                        }
                        let opened = cx.background_spawn(async move {
                            Rpc::connect(TcpStream::connect(("127.0.0.1", port))?, None)
                        });
                        cx.spawn(async move |this, cx| {
                            let opened = opened.await;
                            this.update(cx, |this, cx| match opened {
                                Ok(wire) => this.link(wire, config, cx),
                                Err(error) => this.say(error.to_string(), Tone::Error),
                            })
                            .ok();
                        })
                        .detach();
                    }
                    _ => rpc.respond(id, Err("not supported".into())),
                }
            }
            Incoming::Notification { method, params } => self.event(ix, &method, params, cx),
        }
    }

    fn event(&mut self, ix: usize, name: &str, body: Value, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        match name {
            "initialized" => {
                if let Some(ready) = session.links[ix].ready.take() {
                    let _ = ready.send(());
                }
            }
            "process" => session.quiet = false,
            "output" => {
                let kind = body["category"].as_str().unwrap_or("console");
                let chatter = [
                    "Debugger attached.",
                    "Waiting for the debugger to disconnect...",
                ]
                .contains(&body["output"].as_str().unwrap_or_default().trim());
                if kind != "telemetry" && !session.quiet && !chatter {
                    let tone = match kind {
                        "stderr" | "important" => Tone::Error,
                        "stdout" => Tone::Plain,
                        _ => Tone::Note,
                    };
                    self.print(body["output"].as_str().unwrap_or_default(), tone);
                }
            }
            "stopped" => self.halted(ix, body, cx),
            "continued" if ix == session.active => self.moving(cx),
            "breakpoint" => {
                let result = &body["breakpoint"];
                let id = result["id"].as_u64().unwrap_or(0);
                if let Some((path, line)) = session.placed.get(&(ix, id)).cloned() {
                    self.judge(&path, line, result);
                }
            }
            "exited" => session.code = body["exitCode"].as_i64(),
            "terminated" if ix == 0 => {
                let code = session.code;
                self.say(
                    code.map_or("The program ended".into(), |code| {
                        format!("The program ended with code {code}")
                    }),
                    if code.unwrap_or(0) == 0 {
                        Tone::Note
                    } else {
                        Tone::Error
                    },
                );
                self.close(cx);
            }
            _ => {}
        }
    }

    fn moving(&mut self, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        session.phase = Phase::Running;
        session.turn += 1;
        let turn = session.turn;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            this.update(cx, |this, cx| {
                if let Some(session) = this.session.as_mut().filter(|session| session.turn == turn)
                {
                    session.frames.clear();
                    session.threads.clear();
                    this.idle_nodes();
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn halted(&mut self, ix: usize, body: Value, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        let more = body["text"].as_str().or(body["description"].as_str());
        let reason = if std::mem::take(&mut session.pausing) {
            "pause"
        } else {
            body["reason"].as_str().unwrap_or_default()
        };
        let shown = match reason {
            "breakpoint" => "Paused on a breakpoint".to_string(),
            "step" | "goto" => "Paused after a step".into(),
            "pause" => "Paused".into(),
            "entry" => "Paused at the start".into(),
            "exception" => more.map_or("Paused on an exception".into(), |more| {
                format!("Paused on an exception: {more}")
            }),
            _ => more.unwrap_or("Paused").to_string(),
        };
        let shown = one_line(&shown.into());
        session.phase = Phase::Stopped(shown.clone());
        session.active = ix;
        session.turn += 1;
        session.thread = body["threadId"].as_u64().unwrap_or(session.thread);
        let until = session.until.take();
        if reason == "exception" {
            self.say(&shown, Tone::Error);
        }
        if let Some((path, _)) = until {
            self.breaks_changed(&path, cx);
        }
        self.load_stack(cx);
    }

    fn load_stack(&mut self, cx: &mut Context<Self>) {
        let Some(session) = &self.session else { return };
        let (rpc, turn) = (session.links[session.active].rpc.clone(), session.turn);
        let mut thread = session.thread;
        cx.spawn(async move |this, cx| {
            let threads = rpc.request("threads", json!({})).await.unwrap_or_default();
            let threads: Vec<(u64, SharedString)> = threads["threads"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|one| Some((one["id"].as_u64()?, one_line(&one["name"]))))
                .collect();
            if !threads.iter().any(|(id, _)| *id == thread) {
                thread = threads.first().map_or(thread, |(id, _)| *id);
            }
            let stack = rpc
                .request(
                    "stackTrace",
                    json!({ "threadId": thread, "startFrame": 0, "levels": 100 }),
                )
                .await
                .unwrap_or_default();
            this.update(cx, |this, cx| {
                let Some(session) = this.session.as_mut().filter(|session| session.turn == turn)
                else {
                    return;
                };
                session.thread = thread;
                session.threads = threads;
                let frames = stack["stackFrames"].as_array().into_iter().flatten();
                session.frames = frames
                    .map(|one| {
                        let path = one["source"]["path"].as_str().map(PathBuf::from);
                        let path = path.filter(|path| path.is_file());
                        Frame {
                            id: one["id"].as_u64().unwrap_or(0),
                            name: one_line(&one["name"]),
                            line: one["line"].as_u64().unwrap_or(0) as usize,
                            faint: path.is_none()
                                || [&one["presentationHint"], &one["source"]["presentationHint"]]
                                    .iter()
                                    .any(|hint| **hint == "subtle" || **hint == "deemphasize"),
                            path,
                        }
                    })
                    .collect();
                let best = session.frames.iter().position(|frame| !frame.faint);
                this.select_frame(best.unwrap_or(0), cx);
            })
            .ok();
        })
        .detach();
    }

    fn select_frame(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(session) = &mut self.session else {
            return;
        };
        session.frame = ix;
        if let Some(frame) = session.frames.get(ix)
            && let Some(path) = &frame.path
        {
            cx.emit(DebugEvent::Halted(path.clone(), frame.line));
        }
        self.load_values(cx);
        cx.notify();
    }

    fn select_thread(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(session) = &mut self.session {
            session.thread = id;
            self.load_stack(cx);
        }
    }

    fn here(&self) -> Option<(Rpc, Option<u64>)> {
        let session = self.session.as_ref()?;
        let rpc = session.links.get(session.active)?.rpc.clone();
        Some((rpc, session.frames.get(session.frame).map(|frame| frame.id)))
    }

    fn load_values(&mut self, cx: &mut Context<Self>) {
        let Some((rpc, Some(frame))) = self.here() else {
            self.idle_nodes();
            return;
        };
        let turn = self
            .session
            .as_ref()
            .map(|session| (session.turn, session.frame));
        let (flipped, watches) = (Rc::new(self.flipped.clone()), self.watches.clone());
        cx.spawn(async move |this, cx| {
            let mut nodes = Vec::new();
            for (ix, text) in watches.iter().enumerate() {
                let reply = rpc
                    .request(
                        "evaluate",
                        json!({ "expression": text, "frameId": frame, "context": "watch" }),
                    )
                    .await;
                let mut node = watch_node(ix, text, "".into());
                match reply {
                    Ok(reply) => {
                        node.value = one_line(&reply["result"]);
                        node.kind = one_line(&reply["type"]);
                        node.reference = reply["variablesReference"].as_u64().unwrap_or(0);
                    }
                    Err(issue) => node.value = one_line(&issue.into()),
                }
                node.open = node.reference > 0 && flipped.contains(&node.trail);
                let inside = node.open.then(|| {
                    grow(
                        rpc.clone(),
                        node.reference,
                        1,
                        node.trail.clone(),
                        flipped.clone(),
                    )
                });
                nodes.push(node);
                if let Some(inside) = inside {
                    nodes.extend(inside.await);
                }
            }
            let scopes = rpc
                .request("scopes", json!({ "frameId": frame }))
                .await
                .unwrap_or_default();
            for scope in scopes["scopes"].as_array().into_iter().flatten() {
                let name = scope["name"].as_str().unwrap_or("Variables");
                let trail = format!("scope\u{1}{name}");
                let reference = scope["variablesReference"].as_u64().unwrap_or(0);
                let local = scope["expensive"] != true
                    && scope["presentationHint"] != "registers"
                    && !["Global", "Globals", "Static", "Registers"].contains(&name);
                let open = local != flipped.contains(&trail);
                nodes.push(Node {
                    what: What::Scope(local),
                    trail: trail.clone(),
                    depth: 0,
                    name: name.to_string().into(),
                    value: "".into(),
                    kind: "".into(),
                    reference,
                    parent: 0,
                    expression: None,
                    open,
                });
                if open {
                    nodes.extend(grow(rpc.clone(), reference, 1, trail, flipped.clone()).await);
                }
            }
            this.update(cx, |this, cx| {
                if this
                    .session
                    .as_ref()
                    .map(|session| (session.turn, session.frame))
                    == turn
                {
                    this.nodes = nodes;
                    this.selected[1] = this.selected[1].min(this.nodes.len().saturating_sub(1));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn toggle(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(node) = self.nodes.get_mut(ix).filter(|node| node.reference > 0) else {
            return;
        };
        if !self.flipped.remove(&node.trail) {
            self.flipped.insert(node.trail.clone());
        }
        node.open = !node.open;
        let depth = node.depth;
        if !node.open {
            let end = self.nodes[ix + 1..]
                .iter()
                .position(|node| node.depth <= depth)
                .map_or(self.nodes.len(), |at| ix + 1 + at);
            self.nodes.drain(ix + 1..end);
            return cx.notify();
        }
        let (trail, reference) = (node.trail.clone(), node.reference);
        let Some((rpc, _)) = self.here() else { return };
        let turn = self
            .session
            .as_ref()
            .map(|session| (session.turn, session.frame));
        let work = grow(
            rpc,
            reference,
            depth + 1,
            trail.clone(),
            Rc::new(self.flipped.clone()),
        );
        cx.spawn(async move |this, cx| {
            let inside = work.await;
            this.update(cx, |this, cx| {
                let same = this
                    .session
                    .as_ref()
                    .map(|session| (session.turn, session.frame))
                    == turn;
                let at = this
                    .nodes
                    .iter()
                    .position(|node| node.trail == trail && node.open);
                if let Some(at) = at.filter(|_| same)
                    && this
                        .nodes
                        .get(at + 1)
                        .is_none_or(|next| next.depth <= depth)
                {
                    this.nodes.splice(at + 1..at + 1, inside);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn can_set(&self, ix: usize) -> bool {
        self.is_stopped()
            && self.nodes.get(ix).is_some_and(|node| {
                node.what == What::Value && node.reference == 0 && !node.name.is_empty()
            })
            && self.session.as_ref().is_some_and(|session| {
                let can = &session.links[session.active].can;
                can["supportsSetVariable"] == true || can["supportsSetExpression"] == true
            })
    }

    fn set_value(&mut self, ix: usize, text: String, cx: &mut Context<Self>) {
        let (Some((rpc, frame)), Some(node), Some(session)) =
            (self.here(), self.nodes.get(ix), &self.session)
        else {
            return;
        };
        let reply = if session.links[session.active].can["supportsSetVariable"] == true {
            rpc.request(
                "setVariable",
                json!({ "variablesReference": node.parent, "name": node.name, "value": text }),
            )
            .left_future()
        } else {
            let expression = node.expression.clone().unwrap_or(node.name.to_string());
            rpc.request(
                "setExpression",
                json!({ "expression": expression, "value": text, "frameId": frame }),
            )
            .right_future()
        };
        cx.spawn(async move |this, cx| {
            let reply = reply.await;
            this.update(cx, |this, cx| match reply {
                Ok(_) => this.load_values(cx),
                Err(issue) => cx.emit(DebugEvent::Message(issue, true)),
            })
            .ok();
        })
        .detach();
    }

    pub fn watch(&mut self, text: String, cx: &mut Context<Self>) {
        let text = text.trim().to_string();
        if !text.is_empty() && !self.watches.contains(&text) {
            self.watches.push(text);
            self.save(cx);
            self.load_values(cx);
            cx.notify();
        }
    }

    fn unwatch(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.watches.remove(ix);
        self.save(cx);
        self.load_values(cx);
        cx.notify();
    }

    fn evaluate(&mut self, text: String, cx: &mut Context<Self>) {
        if text.is_empty() {
            return;
        }
        self.say(format!("› {text}"), Tone::Input);
        cx.notify();
        let Some((rpc, frame)) = self.here() else {
            return self.say("Nothing is being debugged", Tone::Error);
        };
        let native = self
            .session
            .as_ref()
            .is_some_and(|session| session.launch.adapter == Adapter::Native && frame.is_some());
        let context = if native { "watch" } else { "repl" };
        let mut params = json!({ "expression": text, "context": context });
        if let Some(frame) = frame {
            params["frameId"] = frame.into();
        }
        cx.spawn(async move |this, cx| {
            let mut reply = rpc.request("evaluate", params.clone()).await;
            if native && reply.is_err() {
                params["context"] = "repl".into();
                reply = rpc.request("evaluate", params).await;
            }
            this.update(cx, |this, cx| {
                match reply {
                    Ok(reply) => {
                        let text = reply["result"].as_str().unwrap_or_default();
                        if !text.is_empty() {
                            this.say(text.trim_end(), Tone::Plain);
                        }
                    }
                    Err(issue) => this.say(issue, Tone::Error),
                }
                if this.is_stopped() {
                    this.load_values(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn peek(&self, text: String) -> Option<impl Future<Output = Option<String>> + use<>> {
        let (rpc, Some(frame)) = self.here().filter(|_| self.is_stopped())? else {
            return None;
        };
        Some(async move {
            let params = json!({ "expression": text, "frameId": frame, "context": "hover" });
            let reply = rpc.request("evaluate", params).await.ok()?;
            let value = one_line(&reply["result"]);
            (!value.is_empty()).then(|| format!("```\n{text} = {value}\n```"))
        })
    }

    pub fn go(&mut self, step: &'static str, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_ref().filter(|_| self.is_stopped()) else {
            return;
        };
        let blind = session.frames.first().is_some_and(|frame| frame.line == 0);
        let step = if !blind || step == "continue" {
            step
        } else if session.frames.iter().any(|frame| frame.path.is_some()) {
            "stepOut"
        } else {
            "continue"
        };
        let rpc = session.links[session.active].rpc.clone();
        let reply = rpc.request(step, json!({ "threadId": session.thread }));
        let before = session.phase.clone();
        self.moving(cx);
        let turn = self.session.as_ref().map(|session| session.turn);
        cx.spawn(async move |this, cx| {
            if let Err(issue) = reply.await {
                this.update(cx, |this, cx| {
                    if let Some(session) =
                        this.session.as_mut().filter(|one| Some(one.turn) == turn)
                    {
                        (session.phase, session.turn) = (before, session.turn + 1);
                        this.say(issue, Tone::Error);
                        this.load_stack(cx);
                        cx.notify();
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    pub fn run_to(&mut self, path: &Path, line: usize, cx: &mut Context<Self>) {
        if !self.is_stopped() {
            return;
        }
        let Some(session) = &mut self.session else {
            return;
        };
        session.until = Some((path.to_path_buf(), line));
        let sent = self.send_breaks(
            self.session.as_ref().map_or(0, |session| session.active),
            path,
            cx,
        );
        cx.spawn(async move |this, cx| {
            sent.await;
            this.update(cx, |this, cx| this.go("continue", cx)).ok();
        })
        .detach();
    }

    pub fn pause(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self
            .session
            .as_mut()
            .filter(|session| session.phase == Phase::Running)
        else {
            return;
        };
        session.pausing = true;
        for link in &session.links {
            let rpc = link.rpc.clone();
            cx.spawn(async move |_, _| {
                let threads = rpc.request("threads", json!({})).await.unwrap_or_default();
                let id = threads["threads"][0]["id"].as_u64().unwrap_or(0);
                rpc.request("pause", json!({ "threadId": id })).await.ok();
            })
            .detach();
        }
    }
}

fn terminal_line<'a>(args: &[String], set: impl Iterator<Item = (&'a str, &'a str)>) -> String {
    let quote = crate::actions::quote;
    let line = args
        .iter()
        .map(|arg| quote(arg))
        .collect::<Vec<_>>()
        .join(" ");
    if cfg!(windows) {
        let set: String = set
            .map(|(name, value)| format!("$env:{name}={}; ", quote(value)))
            .collect();
        format!("{set}& {line}")
    } else {
        let set: String = set
            .map(|(name, value)| format!("{name}={} ", quote(value)))
            .collect();
        if set.is_empty() {
            line
        } else {
            format!("env {set}{line}")
        }
    }
}

pub fn values_beside(text: &str, locals: &[(SharedString, SharedString)]) -> Option<SharedString> {
    static WORDS: OnceLock<Regex> = OnceLock::new();
    let words = WORDS.get_or_init(|| Regex::new(r"[\p{L}_$][\w$]*").expect("valid pattern"));
    let mut seen: Vec<String> = Vec::new();
    for word in words.find_iter(text) {
        if text[..word.start()].ends_with(['.', '"', '\'']) {
            continue;
        }
        if let Some((name, value)) = locals
            .iter()
            .find(|(name, _)| name.as_ref() == word.as_str())
        {
            let mut short: String = value.chars().take(60).collect();
            if short.len() < value.len() {
                short.push('…');
            }
            let shown = format!("{name} = {short}");
            if !seen.contains(&shown) {
                seen.push(shown);
            }
        }
    }
    seen.truncate(4);
    (!seen.is_empty()).then(|| seen.join("   ").into())
}

pub fn attach(editor: &Entity<Editor>, debugger: &Entity<Debugger>, cx: &mut App) {
    editor.update(cx, |editor, cx| {
        if editor.path.as_deref().is_some_and(can_break) {
            cx.observe(debugger, |editor, debugger, cx| {
                editor.see_debugger(&debugger, cx)
            })
            .detach();
            editor.debugger = Some(debugger.clone());
            editor.see_debugger(debugger, cx);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_next_to_the_code() {
        let locals = [
            ("sum".into(), "3".into()),
            ("spot".into(), "{x = 1}".into()),
        ];
        let beside = |text: &str| values_beside(text, &locals).map(|text| text.to_string());
        assert_eq!(beside("sum = add(sum, i);").unwrap(), "sum = 3");
        assert_eq!(beside("a.sum + summary"), None);
        assert_eq!(beside("spot + sum").unwrap(), "spot = {x = 1}   sum = 3");
    }

    #[cfg(unix)]
    #[test]
    fn terminal_command() {
        let args = ["prog".to_string(), "a b".to_string()];
        assert_eq!(
            terminal_line(&args, [("X", "1")].into_iter()),
            "env X=1 prog 'a b'"
        );
        assert_eq!(terminal_line(&args, [].into_iter()), "prog 'a b'");
        assert_eq!(plain("\u{1b}[31mred\u{1b}[0m"), "red");
    }
}
