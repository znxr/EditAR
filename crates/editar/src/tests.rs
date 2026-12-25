pub mod find;
pub mod view;

use std::{
    collections::{HashMap, HashSet, VecDeque},
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Stdio},
    rc::Rc,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use futures::{StreamExt, channel::mpsc};
use gpui::{EventEmitter, FocusHandle, Subscription, Task, UniformListScrollHandle};
use ui::prelude::*;

use crate::{debug::Launch, editor::Editor, git, guard, search, settings};
use find::{Found, Lines, Listener, Outcome, Pick, State, Unit};

const MAX_LOG: usize = 20_000;
const MAX_FILE: u64 = 2_000_000;
const SLICE: Duration = Duration::from_millis(3);
const OUTSIDE: [&str; 5] = ["node_modules", "vendor", "target", "venv", ".git"];

#[derive(Clone, Default)]
pub struct Test {
    found: Found,
    inner: bool,
    state: State,
    seconds: Option<f64>,
    message: SharedString,
    detail: String,
    fault: Option<usize>,
}

struct File {
    path: PathBuf,
    shown: SharedString,
    unit: Unit,
    tests: Vec<Test>,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Scope {
    All,
    Failed,
    File(PathBuf),
    Files(Vec<PathBuf>),
    Test(PathBuf, String, String),
}

pub enum TestEvent {
    Started,
    Message(String, bool),
    Debug(Launch),
    Hunt(PathBuf, String, Option<PathBuf>),
}

struct Run {
    child: Arc<Mutex<Option<Child>>>,
    started: Instant,
    _task: Task<()>,
}

#[derive(Clone, Copy, PartialEq)]
enum Side {
    Result,
    Output,
    Coverage,
}

pub struct Tests {
    roots: Vec<(String, Arc<Path>)>,
    files: Vec<File>,
    rows: Rc<Vec<(usize, Option<usize>)>>,
    closed: HashSet<PathBuf>,
    only: Option<State>,
    selected: usize,
    scanned: bool,
    scan: Option<Task<()>>,
    wanted: Option<(Scope, bool)>,
    run: Option<Run>,
    last: Option<(Scope, bool)>,
    took: Option<Duration>,
    broken: bool,
    proving: Option<Task<()>>,
    lines: Rc<Vec<SharedString>>,
    side: Side,
    covered: Vec<(PathBuf, SharedString, Lines)>,
    search: Entity<TextInput>,
    scrolls: [UniformListScrollHandle; 2],
    focus: FocusHandle,
    _search: Subscription,
}

impl EventEmitter<TestEvent> for Tests {}

pub enum Verdict {
    Running,
    None,
    Broken,
    Stopped,
    Done(usize, usize),
}

#[derive(Default, PartialEq)]
pub struct Proof {
    pub tests: Vec<(usize, State)>,
    pub faults: Vec<(usize, SharedString)>,
    pub cover: Lines,
}

fn scan(label: &str, root: &Path) -> Vec<File> {
    let found = Mutex::new(Vec::new());
    search::walker(root, ignore::gitignore::Gitignore::empty())
        .filter_entry(|entry| !OUTSIDE.iter().any(|name| entry.file_name() == *name))
        .build_parallel()
        .run(|| {
            Box::new(|entry| {
                if let Ok(entry) = entry
                    && entry.file_type().is_some_and(|kind| kind.is_file())
                    && let Some(file) = load(label, root, entry.path())
                    && let Ok(mut found) = found.lock()
                {
                    found.push(file);
                }
                ignore::WalkState::Continue
            })
        });
    found.into_inner().unwrap_or_default()
}

fn load(label: &str, root: &Path, path: &Path) -> Option<File> {
    if !find::may_hold_tests(path)
        || std::fs::metadata(path).is_ok_and(|meta| meta.len() > MAX_FILE)
    {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    let tests: Vec<_> = find::read(path, &text)
        .into_iter()
        .map(|found| Test {
            found,
            ..Test::default()
        })
        .collect();
    if tests.is_empty() {
        return None;
    }
    let inside = path.strip_prefix(root).unwrap_or(path);
    Some(File {
        path: path.into(),
        shown: crate::os::slashed(&Path::new(label).join(inside)).into(),
        unit: find::unit_of(path, root, &text)?,
        tests,
    })
}

impl Tests {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("Filter by test or file")
                .icon(IconName::Filter)
                .compact()
        });
        let subscription = cx.subscribe(&search, |this, _, _, cx| this.lay_out(cx));
        Self {
            roots: Vec::new(),
            files: Vec::new(),
            rows: Rc::default(),
            closed: HashSet::new(),
            only: None,
            selected: 0,
            scanned: false,
            scan: None,
            wanted: None,
            run: None,
            last: None,
            took: None,
            broken: false,
            proving: None,
            lines: Rc::default(),
            side: Side::Result,
            covered: Vec::new(),
            search,
            scrolls: std::array::from_fn(|_| UniformListScrollHandle::new()),
            focus: cx.focus_handle().tab_stop(true),
            _search: subscription,
        }
    }

    pub fn set_folders(&mut self, roots: Vec<(String, Arc<Path>)>, cx: &mut Context<Self>) {
        if self.roots == roots {
            return;
        }
        self.stop(cx);
        self.roots = roots;
        self.files.clear();
        self.covered.clear();
        self.lines = Rc::default();
        (self.scanned, self.last, self.took) = (false, None, None);
        self.lay_out(cx);
    }

    pub fn is_running(&self) -> bool {
        self.run.is_some()
    }

    pub fn look(&mut self, cx: &mut Context<Self>) {
        if self.scan.is_some() || self.run.is_some() {
            return;
        }
        let roots = self.roots.clone();
        let work = git::query(cx, move || {
            roots
                .iter()
                .flat_map(|(label, root)| scan(label, root))
                .collect::<Vec<_>>()
        });
        self.scan = Some(cx.spawn(async move |this, cx| {
            let files = work.await;
            this.update(cx, |this, cx| {
                let picked = this.scope_of(this.selected);
                let old = std::mem::take(&mut this.files);
                this.files = files;
                for file in old {
                    this.keep(file);
                }
                this.files.sort_by(|a, b| a.shown.cmp(&b.shown));
                (this.scan, this.scanned) = (None, true);
                this.lay_out(cx);
                let mut rows = 0..this.rows.len();
                if let Some(at) = rows.find(|ix| this.scope_of(*ix) == picked) {
                    this.pick(at, cx);
                }
                if let Some((scope, cover)) = this.wanted.take() {
                    this.start(scope, cover, cx);
                }
            })
            .ok();
        }));
        cx.notify();
    }

    fn keep(&mut self, old: File) {
        let Some(file) = self.files.iter_mut().find(|file| file.path == old.path) else {
            return;
        };
        let mut place = 0;
        for test in old.tests {
            let same = file.tests.iter().position(|one| {
                (&one.found.group, &one.found.name) == (&test.found.group, &test.found.name)
            });
            match same {
                Some(at) => {
                    file.tests[at] = Test {
                        found: file.tests[at].found.clone(),
                        ..test
                    };
                    place = at + 1;
                }
                None if test.inner => {
                    file.tests.insert(place, test);
                    place += 1;
                }
                None => {}
            }
        }
    }

    fn reread(&mut self, path: &Path) {
        let Some((label, root)) = self
            .roots
            .iter()
            .filter(|(_, root)| path.starts_with(root))
            .max_by_key(|(_, root)| root.as_os_str().len())
        else {
            return;
        };
        let at = self.files.iter().position(|file| file.path == path);
        let old = at.map(|at| self.files.remove(at));
        if let Some(file) = load(label, root, path) {
            let at = self.files.partition_point(|one| one.shown < file.shown);
            self.files.insert(at, file);
            if let Some(old) = old {
                self.keep(old);
            }
        }
    }

    pub fn saved(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.covered.retain(|(one, ..)| one != path);
        if find::may_hold_tests(path) && self.run.is_none() {
            self.reread(path);
            if let Some(file) = self.files.iter_mut().find(|file| file.path == path) {
                file.tests.iter_mut().for_each(|test| test.fault = None);
            }
        }
        self.lay_out(cx);
    }

    fn counts(&self, wanted: impl Fn(&File, &Test) -> bool) -> [usize; 5] {
        let mut out = [0; 5];
        for file in &self.files {
            for (ix, test) in file.tests.iter().enumerate() {
                let whole = !test.inner && file.tests.get(ix + 1).is_some_and(|next| next.inner);
                out[test.state as usize] += (!whole && wanted(file, test)) as usize;
            }
        }
        out
    }

    fn lay_out(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).text().trim().to_lowercase();
        let mut rows = Vec::new();
        for (ix, file) in self.files.iter().enumerate() {
            let name = file.shown.to_lowercase();
            let shown: Vec<_> = (0..file.tests.len())
                .filter(|at| {
                    let test = &file.tests[*at];
                    self.only.is_none_or(|only| only == test.state)
                        && (query.is_empty() || {
                            let title = format!("{name} {} {}", test.found.group, test.found.name)
                                .to_lowercase();
                            query.split_whitespace().all(|word| title.contains(word))
                        })
                })
                .collect();
            if shown.is_empty() {
                continue;
            }
            rows.push((ix, None));
            if !self.closed.contains(&file.path) || !query.is_empty() || self.only.is_some() {
                rows.extend(shown.into_iter().map(|at| (ix, Some(at))));
            }
        }
        self.rows = Rc::new(rows);
        self.selected = self.selected.min(self.rows.len().saturating_sub(1));
        cx.notify();
    }

    pub fn nearest(&self, path: &Path, text: &str, line: usize) -> Option<Scope> {
        let found = find::read(path, text)
            .into_iter()
            .rfind(|test| test.line <= line)?;
        Some(Scope::Test(path.into(), found.group, found.name))
    }

    pub fn prove(&mut self, changed: Vec<PathBuf>, cx: &mut Context<Self>) {
        let allowed = self
            .roots
            .iter()
            .all(|(_, root)| crate::trust::allows(root));
        let own = matches!(self.last, Some((Scope::Files(_), _)));
        if !allowed || self.run.is_some() && !own {
            return;
        }
        self.stop(cx);
        let roots = self.roots.clone();
        let work = git::query(cx, move || {
            let files = roots.iter().flat_map(|(label, root)| scan(label, root));
            files
                .filter(|file| {
                    let text = std::fs::read_to_string(&file.path).unwrap_or_default();
                    changed.iter().any(|one| find::uses(&file.path, &text, one))
                })
                .map(|file| file.path)
                .collect::<Vec<_>>()
        });
        self.proving = Some(cx.spawn(async move |this, cx| {
            let files = work.await;
            this.update(cx, |this, cx| {
                this.proving = None;
                let scope = Scope::Files(files.clone());
                if files.is_empty() {
                    this.last = Some((scope, false));
                } else {
                    this.start(scope, false, cx);
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    pub fn verdict(&self) -> Option<Verdict> {
        if self.proving.is_some() {
            return Some(Verdict::Running);
        }
        let wanted = self.wanted.as_ref().or(self.last.as_ref());
        let Some((Scope::Files(files), _)) = wanted else {
            return None;
        };
        if files.is_empty() {
            return Some(Verdict::None);
        }
        if self.run.is_some() || self.wanted.is_some() {
            return Some(Verdict::Running);
        }
        let [_, _, passed, _, failed] = self.counts(|file, _| files.contains(&file.path));
        Some(match self.took {
            None => Verdict::Stopped,
            Some(_) if self.broken && failed == 0 || passed + failed == 0 => Verdict::Broken,
            Some(_) => Verdict::Done(passed, failed),
        })
    }

    pub fn run_for_agent(
        &mut self,
        scope: &str,
        path: PathBuf,
        text: &str,
        name: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self
            .roots
            .iter()
            .any(|(_, root)| !crate::trust::allows(root))
        {
            return Err(crate::trust::BLOCKED.into());
        }
        if self.is_working() {
            return Err("Other tests are running. Use scope “result” to wait for them.".into());
        }
        let scope = match scope {
            "using" => {
                self.prove(vec![path], cx);
                return Ok(());
            }
            "failed" => Scope::Failed,
            "file" => Scope::File(path),
            "test" => find::read(&path, text)
                .into_iter()
                .find(|test| test.name == name)
                .map(|test| Scope::Test(path, test.group, test.name))
                .ok_or("There is no test with that name in the file")?,
            _ => Scope::All,
        };
        (self.last, self.took) = (None, None);
        self.start(scope, false, cx);
        Ok(())
    }

    fn is_working(&self) -> bool {
        self.proving.is_some() || self.wanted.is_some() || self.run.is_some()
    }

    pub fn report(&self) -> Option<Result<String, String>> {
        if self.is_working() {
            return None;
        }
        let Some((scope, _)) = &self.last else {
            return Some(Err("There were no tests to run.".into()));
        };
        let wanted = |file: &File, test: &Test| match scope {
            Scope::Files(files) => files.contains(&file.path),
            Scope::File(path) => *path == file.path,
            Scope::Test(path, group, name) => {
                *path == file.path && *group == test.found.group && *name == test.found.name
            }
            _ => true,
        };
        let counts = self.counts(wanted);
        let (passed, failed) = (
            counts[State::Passed as usize],
            counts[State::Failed as usize],
        );
        if matches!(scope, Scope::Files(files) if files.is_empty()) {
            return Some(Ok("No test uses that file.".into()));
        }
        if failed == 0 && (self.broken || passed == 0) {
            let from = self.lines.len().saturating_sub(60);
            return Some(Err(format!(
                "The tests could not run:\n{}",
                self.lines[from..].join("\n")
            )));
        }
        Some(Ok(format!(
            "{passed} passed, {failed} failed.\n\n{}",
            self.failures(wanted)
        )))
    }

    pub fn all_failures(&self) -> String {
        self.failures(|_, _| true)
    }

    fn failures(&self, wanted: impl Fn(&File, &Test) -> bool) -> String {
        let all = self
            .files
            .iter()
            .flat_map(|file| file.tests.iter().map(move |test| (file, test)));
        let failed = all
            .filter(|(file, test)| test.state == State::Failed && wanted(file, test))
            .take(10);
        failed
            .map(|(file, test)| {
                let detail: String = test.detail.chars().take(1500).collect();
                format!("{} in {}\n{detail}\n\n", test.found.name, file.shown)
            })
            .collect()
    }

    pub fn repeat(&mut self, cx: &mut Context<Self>) {
        match self.last.clone() {
            Some((scope, cover)) => self.start(scope, cover, cx),
            None => self.start(Scope::All, false, cx),
        }
    }

    pub fn start(&mut self, scope: Scope, cover: bool, cx: &mut Context<Self>) {
        if self
            .roots
            .iter()
            .any(|(_, root)| !crate::trust::allows(root))
        {
            return cx.emit(TestEvent::Message(crate::trust::BLOCKED.into(), true));
        }
        self.stop(cx);
        if let Scope::File(path) | Scope::Test(path, ..) = &scope {
            self.reread(path);
        } else if !self.scanned {
            self.look(cx);
            self.wanted = Some((scope, cover));
            return;
        }
        let mut units: Vec<(Unit, Vec<(PathBuf, Vec<Found>)>)> = Vec::new();
        for file in &mut self.files {
            let picked = |test: &Test| match &scope {
                Scope::All => true,
                Scope::Failed => test.state == State::Failed,
                Scope::File(path) => *path == file.path,
                Scope::Files(paths) => paths.contains(&file.path),
                Scope::Test(path, group, name) => {
                    *path == file.path && (&test.found.group, &test.found.name) == (group, name)
                }
            };
            let (mut some, mut any) = (Vec::new(), false);
            for test in &mut file.tests {
                if picked(test) {
                    any = true;
                    test.state = State::Waiting;
                    test.message = SharedString::default();
                    test.detail.clear();
                    (test.fault, test.seconds) = (None, None);
                    if !test.inner {
                        some.push(test.found.clone());
                    }
                }
            }
            file.tests
                .retain(|test| !test.inner || test.state != State::Waiting);
            if !any {
                continue;
            }
            let ix = units
                .iter()
                .position(|(unit, _)| *unit == file.unit)
                .unwrap_or_else(|| {
                    units.push((file.unit.clone(), Vec::new()));
                    units.len() - 1
                });
            match &scope {
                Scope::All => {}
                Scope::File(_) | Scope::Files(_)
                    if file.unit.runner != find::Runner::Cargo
                        && file.unit.runner != find::Runner::Go =>
                {
                    units[ix].1.push((file.path.clone(), Vec::new()))
                }
                _ => units[ix].1.push((file.path.clone(), some)),
            }
        }
        if units.is_empty() {
            let text = match scope {
                Scope::Failed => "No test has failed",
                _ => "EditAR found no tests here",
            };
            return cx.emit(TestEvent::Message(text.into(), scope != Scope::Failed));
        }
        self.lines = Rc::default();
        if cover {
            self.covered.clear();
        }
        self.closed
            .retain(|path| !matches!(&scope, Scope::Test(one, ..) if one == path));
        self.side = if cover { Side::Coverage } else { Side::Result };
        self.took = None;
        let child: Arc<Mutex<Option<Child>>> = Arc::default();
        let held = child.clone();
        let task = cx.spawn(async move |this, cx| {
            let mut broken = false;
            for (unit, picks) in units {
                let (sender, mut lines) = mpsc::unbounded();
                let (held, own) = (held.clone(), unit.clone());
                let work =
                    cx.background_spawn(
                        async move { carry_out(&own, &picks, cover, &held, &sender) },
                    );
                let mut listener = Listener::default();
                while let Some(first) = lines.next().await {
                    let mut batch = VecDeque::from([first]);
                    while let Ok(next) = lines.try_recv() {
                        batch.push_back(next);
                    }
                    while !batch.is_empty() {
                        let kept = this.update(cx, |this, cx| {
                            let start = Instant::now();
                            while start.elapsed() < SLICE
                                && let Some(line) = batch.pop_front()
                            {
                                let (outcome, said) = listener.hear(&unit, &line);
                                if let Some(outcome) = outcome {
                                    note(&mut this.files, &unit, outcome);
                                }
                                this.say(said.as_deref());
                            }
                            if batch.is_empty() {
                                this.lay_out(cx);
                            }
                        });
                        if kept.is_err() {
                            return;
                        }
                        let rest = if batch.is_empty() { SLICE * 10 } else { SLICE };
                        cx.background_executor().timer(rest).await;
                    }
                }
                let ended = work.await.map(|(outcomes, covered, well)| {
                    broken |= !well;
                    (VecDeque::from(outcomes), covered)
                });
                let (mut outcomes, covered) = match ended {
                    Ok(ended) => ended,
                    Err(issue) => {
                        broken = true;
                        let told = this.update(cx, |this, cx| {
                            this.say(Some(&issue));
                            cx.emit(TestEvent::Message(issue, true));
                        });
                        if told.is_err() {
                            return;
                        }
                        continue;
                    }
                };
                while !outcomes.is_empty() {
                    let kept = this.update(cx, |this, _| {
                        let start = Instant::now();
                        while start.elapsed() < SLICE
                            && let Some(outcome) = outcomes.pop_front()
                        {
                            note(&mut this.files, &unit, outcome);
                        }
                    });
                    if kept.is_err() {
                        return;
                    }
                    cx.background_executor().timer(SLICE).await;
                }
                let kept = this.update(cx, |this, cx| {
                    this.cover(covered);
                    this.lay_out(cx);
                });
                if kept.is_err() {
                    return;
                }
            }
            this.update(cx, |this, cx| this.end(broken, cx)).ok();
        });
        self.run = Some(Run {
            child,
            started: Instant::now(),
            _task: task,
        });
        if !matches!(scope, Scope::Files(_)) {
            cx.emit(TestEvent::Started);
        }
        self.lay_out(cx);
        let at = (0..self.rows.len()).find(|ix| self.scope_of(*ix).as_ref() == Some(&scope));
        self.last = Some((scope, cover));
        if let Some(at) = at {
            self.pick(at, cx);
        }
    }

    fn say(&mut self, text: Option<&str>) {
        for line in text.into_iter().flat_map(str::lines) {
            Rc::make_mut(&mut self.lines).push(find::plain(line).into());
        }
        if self.lines.len() > MAX_LOG {
            Rc::make_mut(&mut self.lines).drain(..MAX_LOG / 4);
        }
    }

    fn end(&mut self, broken: bool, cx: &mut Context<Self>) {
        self.broken = broken;
        self.took = self.run.take().map(|run| run.started.elapsed());
        self.settle();
        if !self.scanned {
            self.look(cx);
        }
        let counts = self.counts(|_, _| true);
        let failed = counts[State::Failed as usize];
        if failed > 0 {
            if self.side == Side::Result {
                let failed = |ix: &usize| {
                    let (file, test) = self.rows[*ix];
                    test.is_some_and(|at| self.files[file].tests[at].state == State::Failed)
                };
                let next = (self.selected..self.rows.len())
                    .find(failed)
                    .or_else(|| (0..self.selected.min(self.rows.len())).find(failed));
                self.pick(next.unwrap_or(self.selected), cx);
            }
        } else if broken {
            self.side = Side::Output;
            let text = "The tests could not run. The output says why.";
            cx.emit(TestEvent::Message(text.into(), true));
        }
        self.lay_out(cx);
    }

    fn settle(&mut self) {
        for test in self.files.iter_mut().flat_map(|file| &mut file.tests) {
            if test.state == State::Waiting {
                test.state = State::Idle;
            }
        }
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        (self.scan, self.wanted, self.proving) = (None, None, None);
        if let Some(run) = self.run.take() {
            if let Some(child) = run.child.lock().ok().and_then(|mut child| child.take()) {
                guard::stop(child);
            }
            self.settle();
            self.lay_out(cx);
        }
    }

    fn cover(&mut self, found: HashMap<PathBuf, Lines>) {
        self.covered.retain(|(path, ..)| !found.contains_key(path));
        for (path, lines) in found {
            let owner = self.roots.iter().find(|(_, root)| path.starts_with(root));
            let Some((label, root)) = owner.filter(|_| path.is_file()) else {
                continue;
            };
            let inside = path.strip_prefix(root).unwrap_or(&path);
            let shown = crate::os::slashed(&Path::new(label).join(inside)).into();
            self.covered.push((path, shown, lines));
        }
        self.covered.sort_by(|a, b| a.1.cmp(&b.1));
    }

    pub fn proof(&self, path: &Path, text: impl FnOnce() -> String, clean: bool) -> Proof {
        let mut out = Proof::default();
        if clean {
            let lines = self.covered.iter().find(|(one, ..)| one == path);
            out.cover = lines.map(|(.., lines)| lines.clone()).unwrap_or_default();
        }
        if !find::may_hold_tests(path) {
            return out;
        }
        let known = self.files.iter().find(|file| file.path == path);
        let known = known.map(|file| file.tests.as_slice()).unwrap_or_default();
        for found in find::read(path, &text()) {
            let state = known
                .iter()
                .find(|test| (&test.found.group, &test.found.name) == (&found.group, &found.name))
                .map_or(State::Idle, |test| test.state);
            out.tests.push((found.line, state));
        }
        if clean {
            let faults = known
                .iter()
                .filter(|test| test.state == State::Failed && !test.message.is_empty())
                .filter_map(|test| Some((test.fault?, test.message.clone())));
            out.faults = faults.collect();
            out.faults.dedup_by_key(|(line, _)| *line);
        }
        out
    }

    pub fn hunt(&mut self, path: &Path, group: &str, name: &str, cx: &mut Context<Self>) {
        self.reread(path);
        let file = self.files.iter().find(|file| file.path == path);
        let found = file.and_then(|file| {
            let mut all = file.tests.iter();
            let test = all.find(|test| test.found.group == group && test.found.name == name)?;
            let command = find::plainly(&file.unit, path, &test.found);
            let apart = file.unit.runner != find::Runner::Cargo
                || path.starts_with(file.unit.dir.join("tests"));
            let kept = apart.then(|| path.to_path_buf());
            Some(TestEvent::Hunt(file.unit.dir.clone(), command, kept))
        });
        if let Some(found) = found {
            cx.emit(found);
        }
    }

    pub fn launch(&mut self, path: &Path, group: &str, name: &str, cx: &mut Context<Self>) {
        self.reread(path);
        let file = self.files.iter().find(|file| file.path == path);
        let test = file.and_then(|file| {
            let mut all = file.tests.iter();
            let test = all.find(|test| test.found.group == group && test.found.name == name)?;
            find::launch(&file.unit, path, &test.found)
        });
        cx.emit(match test {
            Some(launch) => TestEvent::Debug(launch),
            None => TestEvent::Message("EditAR cannot debug this test yet".into(), true),
        });
    }
}

fn note(files: &mut [File], unit: &Unit, outcome: Outcome) {
    let name = outcome.name.clone();
    let last = name.rsplit("::").next().unwrap_or(&name).to_string();
    let base = match unit.runner {
        find::Runner::Cargo => last.clone(),
        find::Runner::Go => name.split('/').next().unwrap_or(&name).into(),
        find::Runner::Pytest => name.split('[').next().unwrap_or(&name).into(),
        _ => name.split(" with data set").next().unwrap_or(&name).into(),
    };
    let same = |known: &str| {
        known == base
            || known.contains(['%', '$'])
                && regex::Regex::new(&format!("^{}$", find::wide(known)))
                    .is_ok_and(|pattern| pattern.is_match(&base))
    };
    let holds = |file: &File| match &outcome.file {
        Some(path) => *path == file.path,
        None => (file.tests.iter()).any(|test| !test.inner && same(&test.found.name)),
    };
    let best = files
        .iter()
        .enumerate()
        .filter(|(_, file)| file.unit.dir == unit.dir && holds(file))
        .map(|(ix, file)| (find::fits(unit, &file.path, &outcome), ix))
        .filter(|(fit, _)| *fit > 0)
        .max_by_key(|(fit, ix)| {
            let mut tests = files[*ix].tests.iter();
            let waits = tests.any(|test| test.state == State::Waiting && same(&test.found.name));
            (*fit, waits, usize::MAX - ix)
        });
    let Some((_, ix)) = best else { return };
    let file = &mut files[ix];
    if name.is_empty() {
        for test in &mut file.tests {
            test.state = outcome.state;
            test.message = outcome.message.clone().into();
            test.detail = outcome.detail.clone();
        }
        return;
    }
    let fits = |test: &Test| {
        !test.inner
            && same(&test.found.name)
            && (outcome.group.is_empty()
                || outcome.group == test.found.group
                || matches!(unit.runner, find::Runner::Cargo | find::Runner::Go))
    };
    let owner = file
        .tests
        .iter()
        .position(|test| fits(test) && Some(test.found.line) == outcome.line)
        .or_else(|| file.tests.iter().position(fits))
        .or_else(|| {
            let near = |test: &Test| !test.inner && Some(test.found.line) == outcome.line;
            file.tests.iter().position(near)
        });
    let inner = match owner {
        Some(at) => file.tests[at].found.name != base || base != name && last != base,
        None => true,
    };
    if outcome.state == State::Skipped
        && !inner
        && owner.is_some_and(|at| file.tests[at].state != State::Waiting)
    {
        return;
    }
    let line = owner.map(|at| file.tests[at].found.line);
    let fault = find::fault(&outcome.detail, &file.path, &unit.dir);
    let test = Test {
        found: Found {
            group: owner.map_or(String::new(), |at| file.tests[at].found.group.clone()),
            name: if inner { name.clone() } else { base },
            line: line.or(outcome.line).or(fault).unwrap_or(0),
        },
        inner,
        state: outcome.state,
        seconds: outcome.seconds,
        message: outcome.message.into(),
        fault,
        detail: outcome.detail,
    };
    match (owner, inner) {
        (Some(at), false) => {
            if test.detail.is_empty() && test.state == file.tests[at].state {
                file.tests[at].seconds = test.seconds.or(file.tests[at].seconds);
            } else {
                file.tests[at] = test;
            }
        }
        (owner, _) => {
            if let Some(at) = owner {
                let above = &mut file.tests[at];
                above.state = above.state.max(test.state);
                if above.state == State::Waiting {
                    above.state = test.state;
                }
            }
            let same = file
                .tests
                .iter()
                .position(|one| one.inner && one.found.name == test.found.name);
            match same {
                Some(at) => file.tests[at] = test,
                None => {
                    let mut at = owner.map_or(file.tests.len(), |at| at + 1);
                    while file.tests.get(at).is_some_and(|test| test.inner) {
                        at += 1;
                    }
                    file.tests.insert(at, test);
                }
            }
        }
    }
}

type Ended = (Vec<Outcome>, HashMap<PathBuf, Lines>, bool);

fn carry_out(
    unit: &Unit,
    picks: &[(PathBuf, Vec<Found>)],
    cover: bool,
    held: &Mutex<Option<Child>>,
    lines: &mpsc::UnboundedSender<String>,
) -> Result<Ended, String> {
    if cover && let Some(fix) = find::missing_coverage(unit) {
        return Err(format!("Coverage needs one more tool here. Run: {fix}"));
    }
    let folder = settings::cache_dir()
        .join("tests")
        .join(std::process::id().to_string());
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    let (report, covered) = (folder.join("report"), folder.join("lcov.info"));
    let picks: Vec<_> = picks
        .iter()
        .map(|(path, tests)| Pick {
            path,
            tests: tests.iter().collect(),
        })
        .collect();
    let order = find::order(unit, &picks, &report, cover.then_some(covered.as_path()));
    let _ = lines.unbounded_send(format!("$ {}", order.command.join(" ")));
    let (reader, writer) = std::io::pipe().map_err(|error| error.to_string())?;
    let mut command = guard::command(&order.command[0]);
    command
        .args(&order.command[1..])
        .envs(order.env)
        .current_dir(&unit.dir)
        .stdin(Stdio::null())
        .stdout(writer.try_clone().map_err(|error| error.to_string())?)
        .stderr(writer);
    let child = command
        .spawn()
        .map_err(|error| format!("{}: {error}", order.command[0]))?;
    drop(command);
    if let Ok(mut held) = held.lock() {
        *held = Some(child);
    }
    let mut reader = BufReader::new(reader);
    let mut bytes = Vec::new();
    while reader
        .read_until(b'\n', &mut bytes)
        .is_ok_and(|count| count > 0)
    {
        let line = String::from_utf8_lossy(&bytes).trim_end().to_string();
        let _ = lines.unbounded_send(line);
        bytes.clear();
    }
    let child = held.lock().ok().and_then(|mut held| held.take());
    let well = child
        .and_then(|mut child| child.wait().ok())
        .is_some_and(|status| status.success());
    let outcomes = find::from_report(unit, &report);
    let covered = if cover {
        find::coverage(unit, &covered)
    } else {
        HashMap::new()
    };
    let _ = std::fs::remove_dir_all(&folder);
    Ok((outcomes, covered, well))
}

pub fn attach(editor: &Entity<Editor>, tests: &Entity<Tests>, cx: &mut App) {
    editor.update(cx, |editor, cx| {
        if editor.path.is_some() {
            cx.observe(tests, |editor, _, cx| editor.see_tests(cx))
                .detach();
            editor.tests = Some(tests.clone());
            editor.see_tests(cx);
        }
    });
}
