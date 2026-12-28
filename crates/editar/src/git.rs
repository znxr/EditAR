pub mod commit_card;
pub mod compare;
pub mod config;
pub mod conflicts;
pub mod diff;
pub mod film;
pub mod graph;
pub mod panel;
pub mod pulls;
pub mod writer;

use std::{
    collections::HashMap,
    ops::Range,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use gpui::{App, AppContext, AsyncApp, Context, EventEmitter, SharedString, Task};

use crate::settings;

const FIELD: char = '\x1f';

pub fn run(root: &Path, args: &[&str]) -> Result<String, String> {
    run_with(root, args, None).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

pub fn run_with(root: &Path, args: &[&str], stdin: Option<String>) -> Result<Vec<u8>, String> {
    launch(root, args, stdin, &[])
}

fn launch(
    root: &Path,
    args: &[&str],
    stdin: Option<String>,
    env: &[(&str, &str)],
) -> Result<Vec<u8>, String> {
    if !crate::trust::allows_git(root) {
        return Err(crate::trust::BLOCKED.into());
    }
    let there = crate::remote::Place::of(root).is_some();
    let mut start = if there {
        crate::guard::command("git")
    } else {
        crate::os::command("git")
    };
    if there {
        start.current_dir(root);
    }
    let mut child = start
        .arg("-C")
        .arg(root)
        .args([
            "--no-pager",
            "--literal-pathspecs",
            "-c",
            "core.quotepath=off",
            "-c",
            "color.ui=false",
            "-c",
            "core.fsmonitor=false",
        ])
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", "true")
        .envs(env.iter().copied())
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("git: {error}"))?;
    if let Some((text, mut pipe)) = stdin.zip(child.stdin.take()) {
        std::thread::spawn(move || std::io::Write::write_all(&mut pipe, text.as_bytes()));
    }
    let output = child
        .wait_with_output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        return Ok(output.stdout);
    }
    let errors = String::from_utf8_lossy(&output.stderr);
    let text = if errors.trim().is_empty() {
        String::from_utf8_lossy(&output.stdout)
    } else {
        errors
    };
    Err(text.trim().to_string())
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub path: String,
    pub original: Option<String>,
    pub staged: Option<char>,
    pub unstaged: Option<char>,
    pub conflict: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub branch: String,
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub entries: Vec<Entry>,
}

pub fn parse_status(text: &str) -> Status {
    let mut status = Status::default();
    let mut records = text.split('\0');
    while let Some(record) = records.next() {
        let (kind, rest) = record.split_at(record.len().min(2));
        let code = |ix: usize| rest.chars().nth(ix).filter(|c| *c != '.');
        let path = |fields: usize| {
            rest.splitn(fields, ' ')
                .last()
                .unwrap_or_default()
                .to_string()
        };
        match kind {
            "# " => {
                if let Some(name) = rest.strip_prefix("branch.head ") {
                    status.branch = name.into();
                } else if let Some(name) = rest.strip_prefix("branch.upstream ") {
                    status.upstream = Some(name.into());
                } else if let Some(counts) = rest.strip_prefix("branch.ab ") {
                    let mut counts = counts.split(' ').map(|n| n[1..].parse().unwrap_or(0));
                    status.ahead = counts.next().unwrap_or(0);
                    status.behind = counts.next().unwrap_or(0);
                }
            }
            "1 " | "2 " => status.entries.push(Entry {
                path: path(if kind == "1 " { 8 } else { 9 }),
                original: (kind == "2 ").then(|| records.next().unwrap_or_default().into()),
                staged: code(0),
                unstaged: code(1),
                conflict: false,
            }),
            "u " => status.entries.push(Entry {
                path: path(10),
                original: None,
                staged: None,
                unstaged: Some('!'),
                conflict: true,
            }),
            "? " => status.entries.push(Entry {
                path: rest.into(),
                original: None,
                staged: None,
                unstaged: Some('U'),
                conflict: false,
            }),
            _ => {}
        }
    }
    status
}

#[derive(Clone, Debug)]
pub struct Commit {
    pub hash: SharedString,
    pub parents: Vec<SharedString>,
    pub author: SharedString,
    pub email: SharedString,
    pub time: i64,
    pub date: SharedString,
    pub refs: Vec<SharedString>,
    pub subject: SharedString,
}

impl Commit {
    pub fn short(&self) -> SharedString {
        self.hash.chars().take(8).collect::<String>().into()
    }
}

pub fn log(root: &Path, limit: usize, extra: &[&str]) -> Result<Vec<Commit>, String> {
    let limit = format!("-n{limit}");
    let mut args = vec![
        "log",
        "-z",
        "--date-order",
        "--decorate=full",
        "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%ad%x1f%D%x1f%s",
        "--date=format-local:%d %b %Y, %H:%M",
        &limit,
    ];
    args.extend(extra);
    let text = run(root, &args)?;
    Ok(text.split('\0').filter_map(parse_commit).collect())
}

fn parse_commit(record: &str) -> Option<Commit> {
    let mut fields = record.trim_start_matches('\n').splitn(8, FIELD);
    let mut next = || {
        fields
            .next()
            .map(|field| SharedString::from(field.to_string()))
    };
    Some(Commit {
        hash: next().filter(|hash| !hash.is_empty())?,
        parents: next()?
            .split_whitespace()
            .map(|hash| hash.to_string().into())
            .collect(),
        author: next()?,
        email: next()?,
        time: next()?.parse().ok()?,
        date: next()?,
        refs: next()?
            .split(", ")
            .filter(|name| !name.is_empty())
            .map(|name| name.to_string().into())
            .collect(),
        subject: next()?,
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct Blame {
    pub hash: SharedString,
    pub author: SharedString,
    pub time: i64,
    pub summary: SharedString,
}

impl Blame {
    pub fn is_uncommitted(&self) -> bool {
        self.hash.bytes().all(|byte| byte == b'0')
    }
}

pub fn blame(root: &Path, path: &str, text: String) -> Result<Vec<Arc<Blame>>, String> {
    let output = run_with(
        root,
        &["blame", "--porcelain", "--contents", "-", "--", path],
        Some(text),
    )?;
    Ok(parse_blame(&String::from_utf8_lossy(&output)))
}

fn parse_blame(text: &str) -> Vec<Arc<Blame>> {
    let mut commits: HashMap<String, Arc<Blame>> = HashMap::new();
    let mut lines = Vec::new();
    let mut current = None::<Blame>;
    for line in text.lines() {
        if line.starts_with('\t') {
            if let Some(blame) = current.take() {
                let known = commits
                    .entry(blame.hash.to_string())
                    .or_insert_with(|| Arc::new(blame));
                lines.push(known.clone());
            }
            continue;
        }
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        match (&mut current, key) {
            (None, hash) => {
                current = Some(Blame {
                    hash: hash.to_string().into(),
                    author: Default::default(),
                    time: 0,
                    summary: Default::default(),
                })
            }
            (Some(blame), "author") => blame.author = value.to_string().into(),
            (Some(blame), "author-time") => blame.time = value.parse().unwrap_or(0),
            (Some(blame), "summary") => blame.summary = value.to_string().into(),
            _ => {}
        }
    }
    lines
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum HunkKind {
    Added,
    Modified,
    Deleted,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hunk {
    pub lines: Range<usize>,
    pub base: Range<usize>,
    pub kind: HunkKind,
}

pub fn hunks(base: &str, text: &str) -> Vec<Hunk> {
    similar::TextDiff::configure()
        .timeout(Duration::from_millis(500))
        .diff_lines(base, text)
        .ops()
        .iter()
        .filter_map(|op| {
            let kind = match op.tag() {
                similar::DiffTag::Equal => return None,
                similar::DiffTag::Insert => HunkKind::Added,
                similar::DiffTag::Delete => HunkKind::Deleted,
                similar::DiffTag::Replace => HunkKind::Modified,
            };
            Some(Hunk {
                lines: op.new_range(),
                base: op.old_range(),
                kind,
            })
        })
        .collect()
}

pub fn ago(time: i64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |now| now.as_secs() as i64);
    let seconds = (now - time).max(0);
    let (count, unit) = match seconds {
        0..60 => return "just now".into(),
        60..3_600 => (seconds / 60, "minute"),
        3_600..86_400 => (seconds / 3_600, "hour"),
        86_400..604_800 => (seconds / 86_400, "day"),
        604_800..2_629_800 => (seconds / 604_800, "week"),
        2_629_800..31_557_600 => (seconds / 2_629_800, "month"),
        _ => (seconds / 31_557_600, "year"),
    };
    format!("{count} {unit}{} ago", if count == 1 { "" } else { "s" })
}

#[derive(Clone, Debug)]
pub enum GitEvent {
    Changed,
    Failed(String),
    Done(String),
}

pub struct Git {
    pub root: Option<Arc<Path>>,
    pub web: Option<String>,
    pub status: Status,
    pub stats: HashMap<(bool, String), (usize, usize)>,
    pub stashes: Vec<(String, String)>,
    pub recent: Vec<Commit>,
    fetched: Instant,
    auto_fetch: Option<Task<()>>,
    pub resting: bool,
    pub busy: Option<SharedString>,
    pub doing: Option<&'static str>,
    generation: usize,
    stale: bool,
    refresh: Option<Task<()>>,
}

impl EventEmitter<GitEvent> for Git {}

impl Git {
    pub fn new(folder: Option<&Path>, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            root: None,
            web: None,
            status: Status::default(),
            stats: HashMap::new(),
            stashes: Vec::new(),
            recent: Vec::new(),
            fetched: Instant::now(),
            auto_fetch: None,
            resting: false,
            busy: None,
            doing: None,
            generation: 0,
            stale: false,
            refresh: None,
        };
        if let Some(folder) = folder {
            this.discover(folder.to_path_buf(), cx);
        }
        this
    }

    pub fn discover(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        let found = cx.background_spawn(async move {
            let path = run(&folder, &["rev-parse", "--show-toplevel"]).ok()?;
            let root = Arc::<Path>::from(Path::new(path.trim_end_matches('\n')));
            let web = run(&root, &["remote", "get-url", "origin"])
                .ok()
                .and_then(|url| web_address(url.trim()));
            Some((root, web))
        });
        cx.spawn(async move |this, cx| {
            let found = found.await;
            this.update(cx, |this, cx| {
                let (root, web) = found.unzip();
                if this.root.is_some() && this.root != root {
                    this.status = Default::default();
                }
                this.root = root;
                this.web = web.flatten();
                this.generation += 1;
                this.refresh = None;
                cx.emit(GitEvent::Changed);
                cx.notify();
                this.refresh(cx);
            })
            .ok();
        })
        .detach();
        self.auto_fetch = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(20))
                    .await;
                if this.update(cx, |this, cx| this.fetch_if_due(cx)).is_err() {
                    break;
                }
            }
        }));
    }

    fn fetch_if_due(&mut self, cx: &mut Context<Self>) {
        let minutes = settings::get("git_auto_fetch", cx).as_u64().unwrap_or(0);
        let due = minutes > 0 && self.fetched.elapsed() >= Duration::from_secs(minutes * 60);
        let Some(root) = self
            .root
            .clone()
            .filter(|_| due && !self.resting && self.web.is_some() && self.busy.is_none())
        else {
            return;
        };
        self.fetched = Instant::now();
        let command = fetch_command(cx);
        let silent = [
            ("SSH_ASKPASS_REQUIRE", "never"),
            ("GIT_ASKPASS", "true"),
            ("GCM_INTERACTIVE", "never"),
        ];
        let work = cx.background_spawn(async move {
            launch(
                &root,
                &command.iter().map(String::as_str).collect::<Vec<_>>(),
                None,
                &silent,
            )
        });
        cx.spawn(async move |this, cx| {
            if work.await.is_ok() {
                this.update(cx, |this, cx| this.refresh(cx)).ok();
            }
        })
        .detach();
    }

    pub fn fetch(&mut self, cx: &mut Context<Self>) {
        self.fetched = Instant::now();
        self.act("Fetched", vec![fetch_command(cx)], cx);
    }

    pub fn on_github(&self) -> bool {
        self.web
            .as_ref()
            .is_some_and(|web| web.starts_with("https://github.com/"))
    }

    pub fn relative(&self, path: &Path) -> Option<String> {
        let root = self.root.as_ref()?;
        Some(crate::os::slashed(path.strip_prefix(root).ok()?))
    }

    pub fn in_conflict(&self, path: &str) -> bool {
        let mut entries = self.status.entries.iter();
        entries.any(|entry| entry.conflict && entry.path == path)
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        if self.refresh.is_some() {
            self.stale = true;
            return;
        }
        let generation = self.generation;
        self.refresh = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;
            this.update(cx, |this, _| this.stale = false).ok();
            let loaded = cx
                .background_spawn(async move {
                    let status = run(
                        &root,
                        &[
                            "status",
                            "--porcelain=v2",
                            "--branch",
                            "-z",
                            "--untracked-files=all",
                        ],
                    )?;
                    let mut stats = HashMap::new();
                    for (staged, args) in [
                        (true, &["diff", "--cached", "--numstat", "-z"][..]),
                        (false, &["diff", "--numstat", "-z"]),
                    ] {
                        let counts = parse_numstat(&run(&root, args).unwrap_or_default());
                        stats.extend(
                            counts
                                .into_iter()
                                .map(|(path, count)| ((staged, path), count)),
                        );
                    }
                    let stashes =
                        run(&root, &["stash", "list", "--format=%gd%x1f%gs"]).unwrap_or_default();
                    let stashes = stashes
                        .lines()
                        .filter_map(|line| {
                            line.split_once(FIELD)
                                .map(|(name, text)| (name.into(), text.into()))
                        })
                        .collect();
                    let recent = log(&root, 12, &[]).unwrap_or_default();
                    Ok::<_, String>((parse_status(&status), stats, stashes, recent, doing(&root)))
                })
                .await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.refresh = None;
                if std::mem::take(&mut this.stale) {
                    this.refresh(cx);
                }
                if let Ok((status, stats, stashes, recent, doing)) = loaded {
                    this.status = status;
                    this.stats = stats;
                    this.stashes = stashes;
                    this.recent = recent;
                    this.doing = doing;
                    cx.emit(GitEvent::Changed);
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    pub fn act(&mut self, label: &str, commands: Vec<Vec<String>>, cx: &mut Context<Self>) {
        self.act_with(label, commands, None, cx);
    }

    pub fn act_with(
        &mut self,
        label: &str,
        commands: Vec<Vec<String>>,
        then: Option<Box<dyn FnOnce(&mut AsyncApp)>>,
        cx: &mut Context<Self>,
    ) {
        let work = move |root: &Path| {
            commands.iter().try_for_each(|command| {
                run(
                    root,
                    &command.iter().map(String::as_str).collect::<Vec<_>>(),
                )
                .map(drop)
            })
        };
        self.job(label, work, then, cx);
    }

    pub fn job(
        &mut self,
        label: &str,
        work: impl FnOnce(&Path) -> Result<(), String> + Send + 'static,
        then: Option<Box<dyn FnOnce(&mut AsyncApp)>>,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.root.clone() else {
            return;
        };
        if self.busy.is_some() {
            cx.emit(GitEvent::Failed(
                "Git is still busy with the previous operation".into(),
            ));
            return;
        }
        let label = SharedString::from(label.to_string());
        self.busy = Some(label.clone());
        cx.notify();
        let work = cx.background_spawn(async move { work(&root) });
        cx.spawn(async move |this, cx| {
            let outcome = work.await;
            let succeeded = outcome.is_ok();
            this.update(cx, |this, cx| {
                this.busy = None;
                this.refresh(cx);
                cx.notify();
                cx.emit(match outcome {
                    Ok(()) => GitEvent::Done(label.to_string()),
                    Err(error) => GitEvent::Failed(error),
                });
            })
            .ok();
            if succeeded && let Some(then) = then {
                then(cx);
            }
        })
        .detach();
    }
}

pub fn doing(root: &Path) -> Option<&'static str> {
    let mut folder = root.join(".git");
    if let Ok(text) = std::fs::read_to_string(&folder) {
        folder = root.join(text.strip_prefix("gitdir:")?.trim());
    }
    [
        ("rebase-merge", "rebase"),
        ("rebase-apply/rebasing", "rebase"),
        ("MERGE_HEAD", "merge"),
        ("CHERRY_PICK_HEAD", "cherry-pick"),
        ("REVERT_HEAD", "revert"),
    ]
    .into_iter()
    .find(|(name, _)| folder.join(name).exists())
    .map(|(_, doing)| doing)
}

pub fn only_lines(hunk: &Hunk, wanted: &Range<usize>) -> Hunk {
    let (from, to) = (
        hunk.lines.start.max(wanted.start),
        hunk.lines.end.min(wanted.end),
    );
    if from >= to {
        return hunk.clone();
    }
    let place = |line: usize| (hunk.base.start + line - hunk.lines.start).min(hunk.base.end);
    Hunk {
        lines: from..to,
        base: place(from)..if to == hunk.lines.end {
            hunk.base.end
        } else {
            place(to)
        },
        kind: hunk.kind,
    }
}

fn with_changes(base: &str, now: &str, chosen: &[Hunk]) -> String {
    let (old, new): (Vec<_>, Vec<_>) = (
        base.split_inclusive('\n').collect(),
        now.split_inclusive('\n').collect(),
    );
    let mut out = String::new();
    let mut at = 0;
    for hunk in chosen {
        out.extend(old[at..hunk.base.start].iter().copied());
        out.extend(
            new[hunk.lines.start.min(new.len())..hunk.lines.end.min(new.len())]
                .iter()
                .copied(),
        );
        at = hunk.base.end;
    }
    out.extend(old[at..].iter().copied());
    out
}

pub fn stage_changes(
    root: &Path,
    path: &str,
    base: &str,
    now: &str,
    chosen: &[Hunk],
) -> Result<(), String> {
    let kept = run(root, &["show", &format!(":{path}")])?;
    if kept.replace("\r\n", "\n") != base {
        return Err("The staged file changed meanwhile. Try again".into());
    }
    let text = with_changes(base, now, chosen);
    let text = if kept.contains("\r\n") {
        text.replace('\n', "\r\n")
    } else {
        text
    };
    let entry = run(root, &["ls-files", "--stage", "--", path])?;
    let mode = entry.split(' ').next().unwrap_or("100644");
    let hash = String::from_utf8_lossy(&run_with(
        root,
        &["hash-object", "-w", "--stdin"],
        Some(text),
    )?)
    .trim()
    .to_string();
    run(root, &["update-index", "--cacheinfo", mode, &hash, path]).map(|_| ())
}

pub fn commit_files(
    root: &Path,
    message: &str,
    files: &[String],
    staged: bool,
) -> Result<(), String> {
    let with = |start: &[&str]| {
        run(
            root,
            &start
                .iter()
                .copied()
                .chain(files.iter().map(String::as_str))
                .collect::<Vec<_>>(),
        )
    };
    if !staged {
        with(&["add", "-A", "--"])?;
    }
    let tree = run(root, &["write-tree"])?;
    let tree = tree.trim();
    let born = run(root, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_ok();
    let outcome = run(root, &["read-tree", if born { "HEAD" } else { "--empty" }])
        .and_then(|_| with(&["restore", &format!("--source={tree}"), "--staged", "--"]))
        .and_then(|_| {
            run(
                root,
                &["commit", "--quiet", &format!("--message={message}")],
            )
        });
    let back = run(root, &["read-tree", tree]);
    outcome?;
    back?;
    let _ = with(&["reset", "--quiet", "--"]);
    Ok(())
}

pub fn snapshot(root: &Path) -> Result<String, String> {
    static TURN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let turn = TURN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let index = root.join(run(root, &["rev-parse", "--git-path", "index"])?.trim_end());
    let copy = std::env::temp_dir().join(format!("editar-index-{}-{turn}", std::process::id()));
    if index.exists() {
        std::fs::copy(&index, &copy).map_err(|error| error.to_string())?;
    }
    let place = copy.to_string_lossy().into_owned();
    let env = [("GIT_INDEX_FILE", place.as_str())];
    let tree = (|| {
        launch(root, &["add", "-u", "."], None, &env)?;
        let new = launch(
            root,
            &["ls-files", "-o", "--exclude-standard", "-z"],
            None,
            &env,
        )?;
        let new = String::from_utf8_lossy(&new);
        let light = |name: &&str| {
            std::fs::symlink_metadata(root.join(name))
                .is_ok_and(|meta| !meta.is_dir() && meta.len() < 5_000_000)
        };
        let new: Vec<_> = new.split_terminator('\0').filter(light).collect();
        if !new.is_empty() {
            let from = ["add", "--pathspec-from-file=-", "--pathspec-file-nul"];
            launch(root, &from, Some(new.join("\0")), &env)?;
        }
        launch(root, &["write-tree"], None, &env)
    })();
    std::fs::remove_file(&copy).ok();
    tree.map(|tree| String::from_utf8_lossy(&tree).trim().to_string())
}

pub fn between(root: &Path, from: &str, to: &str) -> Result<Vec<(char, String)>, String> {
    let text = run(
        root,
        &[
            "diff-tree",
            "-r",
            "--no-renames",
            "--relative",
            "--name-status",
            "-z",
            from,
            to,
        ],
    )?;
    let mut parts = text.split_terminator('\0');
    let mut out = Vec::new();
    while let (Some(kind), Some(name)) = (parts.next(), parts.next()) {
        out.push((kind.chars().next().unwrap_or('M'), name.to_string()));
    }
    Ok(out)
}

pub fn put_back(root: &Path, now: &str, then: &str) -> Result<(), String> {
    let (new, old): (Vec<_>, Vec<_>) = between(root, then, now)?
        .into_iter()
        .partition(|(kind, _)| *kind == 'A');
    if !old.is_empty() {
        let names: Vec<_> = old.iter().map(|(_, name)| name.as_str()).collect();
        let source = format!("--source={then}");
        run_with(
            root,
            &[
                "restore",
                &source,
                "--worktree",
                "--pathspec-from-file=-",
                "--pathspec-file-nul",
            ],
            Some(names.join("\0")),
        )?;
    }
    for (_, name) in new {
        std::fs::remove_file(root.join(&name)).map_err(|error| format!("{name}: {error}"))?;
    }
    Ok(())
}

fn fetch_command(cx: &App) -> Vec<String> {
    let mut command = args(&["fetch", "--quiet"]);
    command.push(
        if settings::flag("git_fetch_all", cx) {
            "--all"
        } else {
            "origin"
        }
        .into(),
    );
    if settings::flag("git_fetch_prune", cx) {
        command.insert(1, "--prune".into());
    }
    command
}

pub fn web_address(url: &str) -> Option<String> {
    let (host, path) = match url.split_once("://") {
        Some((_, rest)) => rest.split_once('/')?,
        None => url.split_once(':')?,
    };
    let host = host.rsplit('@').next()?.split(':').next()?;
    let path = path.trim_matches('/').trim_end_matches(".git");
    (host.contains('.') && path.contains('/')).then(|| format!("https://{host}/{path}"))
}

pub fn parse_numstat(text: &str) -> HashMap<String, (usize, usize)> {
    let mut records = text.split('\0');
    let mut out = HashMap::new();
    while let Some(record) = records.next() {
        let mut fields = record.trim_start_matches('\n').splitn(3, '\t');
        let (Some(added), Some(removed), Some(path)) =
            (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let path = if path.is_empty() {
            records.nth(1).unwrap_or_default()
        } else {
            path
        };
        out.insert(
            path.to_string(),
            (added.parse().unwrap_or(0), removed.parse().unwrap_or(0)),
        );
    }
    out
}

pub fn args(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| arg.to_string()).collect()
}

pub fn query<T: Send + 'static>(cx: &App, work: impl FnOnce() -> T + Send + 'static) -> Task<T> {
    cx.background_spawn(async move { work() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stages_only_the_chosen_change() {
        let root = std::env::temp_dir().join(format!("editar-stage-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let (base, now) = ("a\nb\nc\nd\n", "A\nb\nnew\nc\n");
        std::fs::write(root.join("f"), base).unwrap();
        run(&root, &["init"]).unwrap();
        run(&root, &["add", "f"]).unwrap();
        let all = hunks(base, now);
        stage_changes(&root, "f", base, now, &all[1..2]).unwrap();
        let staged = run(&root, &["show", ":f"]).unwrap();
        assert_eq!(staged, "a\nb\nnew\nc\nd\n");
        assert!(stage_changes(&root, "f", base, now, &all).is_err());
        stage_changes(&root, "f", &staged, now, &hunks(&staged, now)).unwrap();
        assert_eq!(run(&root, &["show", ":f"]).unwrap(), now);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn files_return_to_a_snapshot_without_touching_the_index() {
        let root = std::env::temp_dir().join(format!("editar-back-{}", std::process::id()));
        std::fs::create_dir_all(root.join("sub")).unwrap();
        let write = |name: &str, text: &str| std::fs::write(root.join(name), text).unwrap();
        let read = |name: &str| std::fs::read_to_string(root.join(name)).ok();
        run(&root, &["init"]).unwrap();
        run(&root, &["config", "core.autocrlf", "false"]).unwrap();
        write(".gitignore", "secret\n");
        write("a", "one\n");
        write("gone", "here\n");
        run(&root, &["add", "-A"]).unwrap();
        write("a", "mine\n");
        write("sub/loose", "loose\n");
        write("secret", "1");
        let before = run(&root, &["status", "--porcelain"]).unwrap();
        let then = snapshot(&root).unwrap();
        write("a", "agent\n");
        write("sub/loose", "agent\n");
        write("new", "agent\n");
        write("secret", "2");
        std::fs::remove_file(root.join("gone")).unwrap();
        let now = snapshot(&root).unwrap();
        assert_eq!(between(&root, &then, &now).unwrap().len(), 4);
        put_back(&root, &now, &then).unwrap();
        assert_eq!(read("a").unwrap(), "mine\n");
        assert_eq!(read("sub/loose").unwrap(), "loose\n");
        assert_eq!(read("gone").unwrap(), "here\n");
        assert_eq!((read("new"), read("secret").unwrap()), (None, "2".into()));
        assert_eq!(run(&root, &["status", "--porcelain"]).unwrap(), before);
        put_back(&root, &then, &now).unwrap();
        assert_eq!(
            (read("new").unwrap(), read("gone")),
            ("agent\n".into(), None)
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn stages_single_lines() {
        let (base, now) = ("a\nb\nc\n", "a\nB\nC\nnew\n");
        let hunk = &hunks(base, now)[0];
        let staged = |wanted| with_changes(base, now, &[only_lines(hunk, &wanted)]);
        assert_eq!(staged(1..2), "a\nB\nc\n");
        assert_eq!(staged(2..3), "a\nb\nC\n");
        assert_eq!(staged(3..4), "a\nb\nc\nnew\n");
        assert_eq!(staged(0..9), now);
    }

    #[test]
    fn status_records() {
        let text = "# branch.head main\0# branch.upstream origin/main\0# branch.ab +2 -1\0\
            1 .M N... 100644 100644 100644 aa bb src/a b.rs\0\
            2 R. N... 100644 100644 100644 aa bb R100 new.rs\0old.rs\0\
            u UU N... 1 2 3 4 a b c both.rs\0? new file.txt\0";
        let status = parse_status(text);
        assert_eq!(
            (status.branch.as_str(), status.ahead, status.behind),
            ("main", 2, 1)
        );
        assert_eq!(status.entries[0].path, "src/a b.rs");
        assert_eq!(
            (status.entries[0].staged, status.entries[0].unstaged),
            (None, Some('M'))
        );
        assert_eq!(status.entries[1].original.as_deref(), Some("old.rs"));
        assert_eq!(status.entries[1].path, "new.rs");
        assert!(status.entries[2].conflict);
        assert_eq!(status.entries[2].path, "both.rs");
        assert_eq!(status.entries[3].path, "new file.txt");
    }

    #[test]
    fn blame_repeats_known_commits() {
        let text = "abc 1 1 2\nauthor Ana\nauthor-time 5\nsummary First\nfilename a\n\tone\nabc 2 2\n\ttwo\n000 3 3 1\nauthor Not Committed Yet\n\tthree\n";
        let lines = parse_blame(text);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[1].author, "Ana");
        assert!(lines[2].is_uncommitted());
    }

    #[test]
    fn remotes_and_counts() {
        let web = Some("https://github.com/ana/app".to_string());
        assert_eq!(web_address("git@github.com:ana/app.git"), web);
        assert_eq!(web_address("https://token@github.com/ana/app.git"), web);
        assert_eq!(web_address("ssh://git@github.com:22/ana/app"), web);
        assert_eq!(web_address("/srv/app.git"), None);
        let counts = parse_numstat("3\t1\ta b.rs\x001\t0\t\0old.rs\0new.rs\0-\t-\tx.png\0");
        assert_eq!(counts["a b.rs"], (3, 1));
        assert_eq!(counts["new.rs"], (1, 0));
        assert_eq!(counts["x.png"], (0, 0));
    }

    #[test]
    fn line_hunks() {
        let hunks = hunks("a\nb\nc\n", "a\nB\nc\nd\n");
        assert_eq!(
            hunks[0],
            Hunk {
                lines: 1..2,
                base: 1..2,
                kind: HunkKind::Modified
            }
        );
        assert_eq!(hunks[1].kind, HunkKind::Added);
        assert_eq!(hunks[1].lines, 3..4);
    }
}
