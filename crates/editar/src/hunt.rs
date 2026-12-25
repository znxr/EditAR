use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader},
    path::{Component, Path, PathBuf},
    process::{Child, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use futures::{StreamExt, channel::mpsc};
use gpui::{FocusHandle, Focusable, ScrollHandle, Subscription, Task};
use serde_json::json;
use ui::{ListItem, prelude::*};

use crate::{
    git::{self, Commit},
    guard, os, settings,
    tests::find::plain,
    workspace::act,
};

const COMMITS: usize = 20_000;
const LINES: usize = 400;
const QUIET: [&str; 2] = ["-c", "core.hooksPath=/dev/null"];
const NEEDED: [&str; 5] = ["node_modules", "vendor", ".venv", "venv", ".env"];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Verdict {
    Works,
    Fails,
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Step {
    Try(usize),
    Broke(usize, usize),
    Always,
    Works,
}

fn next(tries: &BTreeMap<usize, Verdict>, count: usize) -> Step {
    let first = |wanted: Verdict| {
        let mut known = tries.iter();
        known.find(|(_, verdict)| **verdict == wanted)
    };
    let works = first(Verdict::Works).map(|(ix, _)| *ix);
    let end = works.unwrap_or(count);
    let mut before = tries.range(..end).rev();
    let fails = before.find(|(_, verdict)| **verdict == Verdict::Fails);
    let fails = fails.map(|(ix, _)| *ix);
    let from = match (fails, works) {
        (None, Some(_)) => return Step::Works,
        (None, None) if tries.is_empty() => return Step::Try(0),
        (None, None) => return Step::Always,
        (Some(fails), _) => fails,
    };
    let aim = match works {
        Some(works) => from + (works - from) / 2,
        None => (from * 2).max(1).min(count.saturating_sub(1)),
    };
    let open = (from + 1..end).filter(|ix| !tries.contains_key(ix));
    match open.min_by_key(|ix| ix.abs_diff(aim)) {
        Some(ix) => Step::Try(ix),
        None if works.is_some() => Step::Broke(from, end),
        None => Step::Always,
    }
}

fn left(tries: &BTreeMap<usize, Verdict>, count: usize) -> Option<usize> {
    let works = tries.iter().find(|(_, one)| **one == Verdict::Works)?.0;
    let mut before = tries.range(..works).rev();
    let fails = before.find(|(_, one)| **one == Verdict::Fails)?.0;
    Some(((works.min(&count) - fails).max(1) as f32).log2().ceil() as usize)
}

fn ran_nothing(lines: &[String]) -> bool {
    let tests = |line: &&String| {
        let count = line.strip_prefix("running ")?.split(' ').next()?;
        count.parse::<usize>().ok()
    };
    let counts: Vec<_> = lines.iter().filter_map(|line| tests(&line)).collect();
    !counts.is_empty() && counts.iter().all(|count| *count == 0)
}

enum News {
    Say(String),
    Doing(String),
    Commits(Vec<Commit>),
    Trying(usize),
    Tried(usize, Verdict, Duration),
    Done(Result<Step, String>),
}

#[derive(Clone, Default)]
struct Hold {
    child: Arc<Mutex<Option<Child>>>,
    over: Arc<AtomicBool>,
}

impl Hold {
    fn stop(&self) {
        self.over.store(true, Ordering::Relaxed);
        if let Some(child) = self.child.lock().ok().and_then(|mut child| child.take()) {
            guard::stop(child);
        }
    }

    fn is_over(&self) -> bool {
        self.over.load(Ordering::Relaxed)
    }

    fn run(&self, command: &[&str], folder: &Path, say: impl Fn(String)) -> Result<i32, String> {
        let text = |error: std::io::Error| format!("{}: {error}", command[0]);
        let (reader, writer) = std::io::pipe().map_err(text)?;
        let mut start = guard::gentle(command[0]);
        start
            .args(&command[1..])
            .current_dir(folder)
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .stdout(writer.try_clone().map_err(text)?)
            .stderr(writer);
        let child = start.spawn().map_err(text)?;
        drop(start);
        if let Ok(mut held) = self.child.lock() {
            *held = Some(child);
        }
        if self.is_over() {
            self.stop();
        }
        let mut reader = BufReader::new(reader);
        let mut bytes = Vec::new();
        while reader
            .read_until(b'\n', &mut bytes)
            .is_ok_and(|count| count > 0)
        {
            say(plain(String::from_utf8_lossy(&bytes).trim_end()));
            bytes.clear();
        }
        let child = self.child.lock().ok().and_then(|mut held| held.take());
        let status = child.and_then(|mut child| child.wait().ok());
        status
            .and_then(|status| status.code())
            .ok_or_else(|| "It was stopped".into())
    }
}

struct Job {
    folder: PathBuf,
    copy: PathBuf,
    command: String,
    kept: Vec<PathBuf>,
    hold: Hold,
    news: mpsc::UnboundedSender<News>,
}

impl Job {
    fn tell(&self, news: News) {
        let _ = self.news.unbounded_send(news);
    }

    fn git(&self, root: &Path, args: &[&str]) -> Result<String, String> {
        git::run(root, &[&QUIET, args].concat())
    }

    fn work(&self) -> Result<Step, String> {
        let top = self.git(&self.folder, &["rev-parse", "--show-toplevel"])?;
        let top = PathBuf::from(top.trim_end_matches(['\r', '\n']));
        let inside = self.git(&self.folder, &["rev-parse", "--show-prefix"])?;
        let inside = inside.trim_end_matches(['\r', '\n']);
        let commits = git::log(&self.folder, COMMITS, &["--first-parent"])?;
        self.tell(News::Commits(commits.clone()));
        let (copy, head) = (
            self.copy.to_string_lossy(),
            &commits.first().ok_or("There are no commits yet")?.hash,
        );
        self.tell(News::Doing("Making a separate copy of the project…".into()));
        if !self.copy.join(".git").exists() {
            let _ = std::fs::remove_dir_all(&self.copy);
            let _ = self.git(&top, &["worktree", "prune"]);
            self.git(
                &top,
                &["worktree", "add", "-q", "--force", "--detach", &copy, head],
            )?;
        }
        let place = self.copy.join(inside);
        let mut roots = vec![(top.clone(), self.copy.clone())];
        if !inside.is_empty() {
            roots.push((self.folder.clone(), place.clone()));
        }
        for (from, to) in roots {
            for name in NEEDED {
                let (from, to) = (from.join(name), to.join(name));
                if !from.exists() || to.exists() || self.hold.is_over() {
                    continue;
                }
                self.tell(News::Doing(format!("Copying {name} so it can run…")));
                self.duplicate(&from, &to)?;
            }
        }
        let mut tries = BTreeMap::new();
        loop {
            let ix = match next(&tries, commits.len()) {
                Step::Try(ix) => ix,
                step => return Ok(step),
            };
            if self.hold.is_over() {
                return Err("Stopped".into());
            }
            self.tell(News::Trying(ix));
            let start = Instant::now();
            let verdict = self.check(&commits[ix], &place, ix == 0)?;
            if self.hold.is_over() {
                return Err("Stopped".into());
            }
            tries.insert(ix, verdict);
            self.tell(News::Tried(ix, verdict, start.elapsed()));
        }
    }

    fn duplicate(&self, from: &Path, to: &Path) -> Result<(), String> {
        if from.is_file() {
            return std::fs::copy(from, to)
                .map(drop)
                .map_err(|error| error.to_string());
        }
        let (from, to) = (from.to_string_lossy(), to.to_string_lossy());
        let command: Vec<&str> = if cfg!(windows) {
            vec![
                "robocopy", &from, &to, "/E", "/SL", "/NFL", "/NDL", "/NJH", "/NJS",
            ]
        } else if cfg!(target_os = "macos") {
            vec!["cp", "-cpR", &from, &to]
        } else {
            vec!["cp", "-a", "--reflink=auto", &from, &to]
        };
        let good = if cfg!(windows) { 7 } else { 0 };
        let say = |line| self.tell(News::Say(line));
        match self.hold.run(&command, &self.folder, say)? {
            code if code <= good => Ok(()),
            _ => Err(format!("{from} could not be copied")),
        }
    }

    fn check(&self, commit: &Commit, place: &Path, first: bool) -> Result<Verdict, String> {
        for path in &self.kept {
            let _ = std::fs::remove_file(place.join(path));
        }
        let copy = self.copy.to_string_lossy();
        if let Err(error) = self.git(
            &self.folder,
            &[
                "-C",
                &copy,
                "checkout",
                "-q",
                "--force",
                "--detach",
                &commit.hash,
            ],
        ) {
            if first {
                let _ = std::fs::remove_dir_all(&self.copy);
                return Err(error);
            }
            self.tell(News::Say(error));
            return Ok(Verdict::Unknown);
        }
        for path in &self.kept {
            let (from, to) = (self.folder.join(path), place.join(path));
            let made = to.parent().map(std::fs::create_dir_all);
            let done = made.transpose().and_then(|_| std::fs::copy(from, to));
            done.map_err(|error| format!("{}: {error}", path.display()))?;
        }
        if !place.is_dir() {
            return Ok(Verdict::Unknown);
        }
        let text = if cfg!(windows) {
            format!("{}; exit $LASTEXITCODE", self.command)
        } else {
            self.command.clone()
        };
        let heard = Mutex::new(Vec::new());
        let code = self.hold.run(&os::script(&text), place, |line| {
            if let Ok(mut heard) = heard.lock()
                && line.starts_with("running ")
            {
                heard.push(line.clone());
            }
            self.tell(News::Say(line));
        });
        let nothing = heard.into_inner().is_ok_and(|lines| ran_nothing(&lines));
        match code {
            Ok(126 | 127) if first => Err("The command does not exist".into()),
            Ok(0) if nothing && first => Err("The command ran no tests".into()),
            Ok(0) if !nothing => Ok(Verdict::Works),
            Ok(125) if first => Err("The command could not run in your last commit".into()),
            Err(error) if first => Err(error),
            Ok(0 | 125..=127) | Err(_) => Ok(Verdict::Unknown),
            Ok(_) => Ok(Verdict::Fails),
        }
    }
}

struct Attempt {
    verdict: Verdict,
    took: Duration,
    lines: Vec<SharedString>,
}

pub struct HuntView {
    pub folder: PathBuf,
    copy: PathBuf,
    command: Entity<TextInput>,
    kept: Entity<TextInput>,
    commits: Vec<Commit>,
    tries: BTreeMap<usize, Attempt>,
    trying: Option<(usize, Instant)>,
    doing: SharedString,
    lines: Vec<SharedString>,
    shown: Option<usize>,
    end: Option<Result<Step, SharedString>>,
    hold: Hold,
    task: Option<Task<()>>,
    scroll: ScrollHandle,
    focus: FocusHandle,
    _subscriptions: [Subscription; 2],
}

impl Focusable for HuntView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        if self.task.is_some() {
            return self.focus.clone();
        }
        self.command.focus_handle(cx)
    }
}

impl Drop for HuntView {
    fn drop(&mut self) {
        self.hold.stop();
        let (folder, copy) = (self.folder.clone(), self.copy.clone());
        if copy.exists() {
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(500));
                let _ = std::fs::remove_dir_all(&copy);
                let _ = git::run(&folder, &["worktree", "prune"]);
            });
        }
    }
}

fn guess(folder: &Path) -> &'static str {
    let known = [
        ("artisan", "php artisan test"),
        ("Cargo.toml", "cargo test"),
        ("go.mod", "go test ./..."),
        ("package.json", "npm test"),
        ("pyproject.toml", "python -m pytest"),
        ("composer.json", "composer test"),
    ];
    let mut found = known.iter().filter(|(file, _)| folder.join(file).exists());
    found.next().map_or("", |(_, command)| command)
}

fn place_for(folder: &Path) -> PathBuf {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    folder.hash(&mut hasher);
    let name = folder.file_name().unwrap_or_default().to_string_lossy();
    let name = format!("{name}-{:x}", hasher.finish());
    settings::cache_dir().join("hunts").join(name)
}

impl HuntView {
    pub fn new(folder: PathBuf, cx: &mut Context<Self>) -> Self {
        let last = &settings::state()["hunts"][folder.to_string_lossy().as_ref()];
        let last = last.as_str().unwrap_or_else(|| guess(&folder)).to_string();
        let command = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("A command that fails now, e.g. npm test")
                .icon(IconName::Terminal)
                .with_text(last)
        });
        let kept = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("Files to use as they are now, e.g. tests/cart.test.js")
                .icon(IconName::FileText)
        });
        let subscriptions = [&command, &kept].map(|input| {
            cx.subscribe(input, |this, _, event, cx| {
                if *event == TextInputEvent::Submitted {
                    this.start(cx)
                }
            })
        });
        Self {
            copy: place_for(&folder),
            folder,
            command,
            kept,
            commits: Vec::new(),
            tries: BTreeMap::new(),
            trying: None,
            doing: "".into(),
            lines: Vec::new(),
            shown: None,
            end: None,
            hold: Hold::default(),
            task: None,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle().tab_stop(true),
            _subscriptions: subscriptions,
        }
    }

    pub fn prepare(&mut self, command: String, kept: Option<&Path>, cx: &mut Context<Self>) {
        if self.task.is_some() {
            return;
        }
        let kept = kept.and_then(|path| path.strip_prefix(&self.folder).ok());
        let kept = kept.map(os::slashed).unwrap_or_default();
        self.command
            .update(cx, |input, cx| input.set_text(command, cx));
        self.kept.update(cx, |input, cx| input.set_text(kept, cx));
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        self.hold.stop();
        cx.notify();
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let command = self.command.read(cx).text().trim().to_string();
        if command.is_empty() || self.task.is_some() {
            return;
        }
        (self.tries, self.commits) = Default::default();
        (self.shown, self.end) = (None, None);
        self.lines.clear();
        if !crate::trust::allows(&self.folder) {
            self.end = Some(Err(crate::trust::BLOCKED.into()));
            return cx.notify();
        }
        let kept = self.kept.read(cx).text().to_string();
        let kept: Vec<PathBuf> = kept
            .split(',')
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
            .collect();
        let inside = |path: &PathBuf| {
            path.components()
                .all(|part| matches!(part, Component::Normal(_)))
                && self.folder.join(path).is_file()
        };
        if let Some(path) = kept.iter().find(|path| !inside(path)) {
            let text = format!("{} is not a file of this project", path.display());
            self.end = Some(Err(text.into()));
            return cx.notify();
        }
        if crate::remote::Place::of(&self.folder).is_some() {
            self.end = Some(Err("This works only with projects on this computer".into()));
            return cx.notify();
        }
        let folder = self.folder.to_string_lossy().into_owned();
        settings::update_state(|state| state["hunts"][folder] = json!(command));
        self.hold = Hold::default();
        let (sender, mut news) = mpsc::unbounded();
        let job = Job {
            folder: self.folder.clone(),
            copy: self.copy.clone(),
            command,
            kept,
            hold: self.hold.clone(),
            news: sender,
        };
        cx.background_spawn(async move {
            let end = job.work();
            job.tell(News::Done(end));
        })
        .detach();
        self.task = Some(cx.spawn(async move |this, cx| {
            while let Some(first) = news.next().await {
                let mut batch = vec![first];
                while let Ok(next) = news.try_recv() {
                    batch.push(next);
                }
                let kept = this.update(cx, |this, cx| {
                    batch.into_iter().for_each(|news| this.hear(news));
                    cx.notify();
                });
                if kept.is_err() {
                    return;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
            }
        }));
        cx.notify();
    }

    fn hear(&mut self, news: News) {
        match news {
            News::Say(line) => {
                self.lines.push(line.into());
                if self.lines.len() > LINES * 2 {
                    self.lines.drain(..LINES);
                }
            }
            News::Doing(text) => self.doing = text.into(),
            News::Commits(commits) => self.commits = commits,
            News::Trying(ix) => {
                self.trying = Some((ix, Instant::now()));
                self.lines.clear();
            }
            News::Tried(ix, verdict, took) => {
                let attempt = Attempt {
                    verdict,
                    took,
                    lines: std::mem::take(&mut self.lines),
                };
                self.tries.insert(ix, attempt);
                self.trying = None;
            }
            News::Done(end) => {
                if let Ok(Step::Broke(ix, _)) = end {
                    self.shown = Some(ix);
                }
                self.end = Some(end.map_err(Into::into));
                (self.task, self.trying) = (None, None);
            }
        }
    }

    fn verdicts(&self) -> BTreeMap<usize, Verdict> {
        let tries = self.tries.iter();
        tries.map(|(ix, one)| (*ix, one.verdict)).collect()
    }

    fn about(&self) -> (SharedString, Color) {
        match &self.end {
            Some(Err(_)) if self.hold.is_over() => ("Stopped".into(), Color::Muted),
            Some(Err(text)) => (text.clone(), Color::Danger),
            Some(Ok(Step::Works)) => (
                "It works in your last commit. What breaks it is in your changes without a commit."
                    .into(),
                Color::Success,
            ),
            Some(Ok(Step::Always)) => (
                "It fails in every commit where it could run. Maybe it needs something from outside the project, or a file as it is now."
                    .into(),
                Color::Warning,
            ),
            Some(Ok(Step::Broke(from, to))) if to - from > 1 => (
                format!(
                    "It broke in one of these {} commits. The others could not run.",
                    to - from
                )
                .into(),
                Color::Warning,
            ),
            Some(Ok(_)) => ("This is the commit that broke it".into(), Color::Success),
            None if self.trying.is_some() => {
                let text = match left(&self.verdicts(), self.commits.len()) {
                    Some(left) => format!("Trying commits, about {left} more"),
                    None => "Looking for a commit where it worked".into(),
                };
                (text.into(), Color::Muted)
            }
            None if self.task.is_some() => (self.doing.clone(), Color::Muted),
            None => (
                "Write a command that fails now. EditAR runs it on older commits, in a separate copy, until it finds the one that broke it. Your files are not touched."
                    .into(),
                Color::Muted,
            ),
        }
    }

    fn blame(&self, ix: usize) -> String {
        let commit = &self.commits[ix];
        let lines = self.tries.get(&ix).map(|one| one.lines.as_slice());
        let lines = lines.unwrap_or_default();
        let lines = &lines[lines.len().saturating_sub(60)..];
        format!(
            "The commit {} (“{}”) broke this. Look at its changes with git show, explain why it fails and propose the smallest fix.\n\n```\n{}\n```",
            commit.short(),
            commit.subject,
            lines.join("\n")
        )
    }

    fn render_commit(&self, ix: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let commit = &self.commits[ix];
        let attempt = self.tries.get(&ix);
        let (icon, color, state) = match attempt.map(|one| one.verdict) {
            Some(Verdict::Works) => (IconName::Check, Color::Success, "works"),
            Some(Verdict::Fails) => (IconName::Close, Color::Danger, "fails"),
            Some(Verdict::Unknown) => (IconName::Minus, Color::Muted, "could not run"),
            None => (IconName::Minus, Color::Accent, "running"),
        };
        let took = attempt.map_or(String::new(), |one| {
            format!(" · {:.1}s", one.took.as_secs_f32())
        });
        let start = match attempt {
            Some(_) => Icon::new(icon)
                .size(IconSize::Small)
                .color(color)
                .into_any_element(),
            None => Spinner::new()
                .id("hunt-running")
                .size(IconSize::Small)
                .into_any_element(),
        };
        let shown = self.shown == Some(ix);
        ListItem::new(("hunt-commit", ix))
            .selected(shown)
            .start_slot(start)
            .child(
                Label::new(commit.short())
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            )
            .child(Label::new(commit.subject.clone()).truncate())
            .end_slot(
                Label::new(format!("{state}{took} · {}", git::ago(commit.time)))
                    .size(LabelSize::XSmall)
                    .color(Color::Placeholder),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.shown = (this.shown != Some(ix)).then_some(ix);
                cx.notify();
            }))
    }

    fn render_found(&self, ix: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme().colors;
        let commit = &self.commits[ix];
        let (hash, ask) = (commit.hash.clone(), self.blame(ix));
        v_flex()
            .w_full()
            .p_4()
            .gap_2()
            .rounded_lg()
            .border_1()
            .border_color(colors.accent)
            .bg(colors.surface)
            .child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(commit.subject.clone()),
            )
            .child(
                Label::new(format!(
                    "{} · {} · {}",
                    commit.short(),
                    commit.author,
                    git::ago(commit.time)
                ))
                .size(LabelSize::Small)
                .color(Color::Muted),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("hunt-see", "See its changes")
                            .style(ButtonStyle::Filled)
                            .icon(IconName::GitBranch)
                            .size(ButtonSize::Compact)
                            .on_click(move |_, window, cx| {
                                let hash = hash.clone();
                                act(window, cx, move |workspace, window, cx| {
                                    workspace.reveal_commit(hash, window, cx)
                                })
                            }),
                    )
                    .when(settings::flag("ai", cx), |this| {
                        this.child(
                            Button::new("hunt-ask", "Ask the agent why")
                                .icon(IconName::Sparkles)
                                .size(ButtonSize::Compact)
                                .on_click(move |_, window, cx| {
                                    let ask = ask.clone();
                                    act(window, cx, move |workspace, window, cx| {
                                        workspace.ask_agent(ask, window, cx)
                                    })
                                }),
                        )
                    }),
            )
    }
}

impl Render for HuntView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let running = self.task.is_some();
        let (about, color) = self.about();
        let mut rows: Vec<usize> = self.tries.keys().copied().collect();
        rows.extend(self.trying.map(|(ix, _)| ix));
        rows.sort_unstable();
        let lines = match self.shown.and_then(|ix| self.tries.get(&ix)) {
            Some(attempt) => &attempt.lines,
            None => &self.lines,
        };
        let lines = &lines[lines.len().saturating_sub(LINES)..];
        let output = (!lines.is_empty()).then(|| SharedString::from(lines.join("\n")));
        let found = match self.end {
            Some(Ok(Step::Broke(from, to))) if to - from == 1 => Some(from),
            _ => None,
        };
        let page = v_flex()
            .flex_none()
            .w_full()
            .max_w(rems_from_px(920.))
            .p_6()
            .gap_4()
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_size(rems_from_px(22.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("When did it break?"),
                    )
                    .child(
                        div()
                            .text_size(LabelSize::Small.px())
                            .text_color(color.hsla(cx))
                            .child(about),
                    ),
            )
            .child(div().flex_none().child(self.command.clone()))
            .child(div().flex_none().child(self.kept.clone()))
            .child(h_flex().child(if running {
                Button::new("hunt-stop", "Stop")
                    .icon(IconName::Close)
                    .size(ButtonSize::Compact)
                    .on_click(cx.listener(|this, _, _, cx| this.stop(cx)))
            } else {
                Button::new("hunt-start", "Find the commit")
                    .style(ButtonStyle::Filled)
                    .icon(IconName::Search)
                    .size(ButtonSize::Compact)
                    .on_click(cx.listener(|this, _, _, cx| this.start(cx)))
            }))
            .children(found.map(|ix| self.render_found(ix, cx)))
            .child(v_flex().children(rows.into_iter().map(|ix| self.render_commit(ix, cx))))
            .children(output.map(|text| {
                div()
                    .p_3()
                    .rounded_md()
                    .bg(colors.surface)
                    .font_mono(cx)
                    .text_size(LabelSize::Small.px())
                    .text_color(colors.text_muted)
                    .child(text)
            }));
        v_flex()
            .size_full()
            .relative()
            .key_context("Hunt")
            .track_focus(&self.focus)
            .bg(colors.editor)
            .child(
                div()
                    .id("hunt-page")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(h_flex().w_full().items_start().justify_center().child(page)),
            )
            .child(Scrollbar::new("hunt-scroll", self.scroll.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seek(count: usize, broke: usize, unknown: &[usize]) -> (Step, usize) {
        let mut tries = BTreeMap::new();
        loop {
            let Step::Try(ix) = next(&tries, count) else {
                return (next(&tries, count), tries.len());
            };
            let verdict = match ix {
                ix if unknown.contains(&ix) => Verdict::Unknown,
                ix if ix <= broke => Verdict::Fails,
                _ => Verdict::Works,
            };
            assert!(tries.insert(ix, verdict).is_none());
        }
    }

    #[test]
    fn finds_every_commit() {
        for count in 1..40 {
            for broke in 0..count - 1 {
                assert_eq!(seek(count, broke, &[]).0, Step::Broke(broke, broke + 1));
            }
            assert_eq!(seek(count, count, &[]).0, Step::Always);
        }
        let (step, tries) = seek(20_000, 700, &[]);
        assert!(step == Step::Broke(700, 701) && tries <= 21, "{tries}");
        assert_eq!(seek(30, 7, &[8, 9]).0, Step::Broke(7, 10));
        assert_eq!(seek(30, 7, &[4, 16]).0, Step::Broke(7, 8));
        assert_eq!(seek(5, 9, &[0]).0, Step::Always);
        assert_eq!(next(&BTreeMap::from([(0, Verdict::Works)]), 9), Step::Works);
    }

    #[test]
    fn notices_when_no_test_ran() {
        let lines = |all: &[&str]| all.iter().map(|line| line.to_string()).collect::<Vec<_>>();
        assert!(ran_nothing(&lines(&["running 0 tests", "running 0 tests"])));
        assert!(!ran_nothing(&lines(&["running 0 tests", "running 1 test"])));
        assert!(!ran_nothing(&lines(&["ok"])));
    }
}
