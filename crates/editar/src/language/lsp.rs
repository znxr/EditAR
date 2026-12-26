use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use futures::StreamExt;
use gpui::{App, AppContext, Context, EventEmitter, SharedString};
use ropey::Rope;
use serde_json::{Value, json};

use crate::{
    editor::syntax::{Kind, Lang},
    language::extras::{TOKEN_TYPES, kind_of},
    language::rpc::{Framing, Incoming, Rpc},
    language::tools,
    settings,
};

pub type Provider = (SharedString, Rpc);

pub struct ServerDef {
    pub name: &'static str,
    pub registry: &'static str,
    pub packages: &'static [&'static str],
    pub command: &'static [&'static str],
    pub languages: &'static [&'static str],
}

const WEB: [&str; 8] = [
    "html",
    "vue",
    "svelte",
    "blade",
    "css",
    "scss",
    "javascriptreact",
    "typescriptreact",
];
const QUIET: &str = "It closed by itself. It may have nothing to do in this project.";
const EXTRACTED: [&str; 1] = ["vscode-langservers-extracted"];

const fn native(
    name: &'static str,
    command: &'static [&'static str],
    languages: &'static [&'static str],
) -> ServerDef {
    ServerDef {
        name,
        registry: name,
        packages: &[],
        command,
        languages,
    }
}

pub const SERVERS: [ServerDef; 28] = [
    ServerDef {
        name: "TypeScript",
        registry: "typescript-language-server",
        packages: &["typescript-language-server", "typescript@5"],
        command: &["typescript-language-server", "--stdio"],
        languages: &[
            "javascript",
            "javascriptreact",
            "typescript",
            "typescriptreact",
        ],
    },
    ServerDef {
        name: "Intelephense",
        registry: "intelephense",
        packages: &["intelephense"],
        command: &["intelephense", "--stdio"],
        languages: &["php"],
    },
    ServerDef {
        name: "HTML",
        registry: "html-lsp",
        packages: &EXTRACTED,
        command: &["vscode-html-language-server", "--stdio"],
        languages: &["html", "blade"],
    },
    ServerDef {
        name: "CSS",
        registry: "css-lsp",
        packages: &EXTRACTED,
        command: &["vscode-css-language-server", "--stdio"],
        languages: &["css", "scss", "less"],
    },
    ServerDef {
        name: "JSON",
        registry: "json-lsp",
        packages: &EXTRACTED,
        command: &["vscode-json-language-server", "--stdio"],
        languages: &["json"],
    },
    ServerDef {
        name: "Tailwind CSS",
        registry: "tailwindcss-language-server",
        packages: &["@tailwindcss/language-server"],
        command: &["tailwindcss-language-server", "--stdio"],
        languages: &WEB,
    },
    ServerDef {
        name: "Emmet",
        registry: "emmet-language-server",
        packages: &["@olrtg/emmet-language-server"],
        command: &["emmet-language-server", "--stdio"],
        languages: &WEB,
    },
    ServerDef {
        name: "Bash",
        registry: "bash-language-server",
        packages: &["bash-language-server"],
        command: &["bash-language-server", "start"],
        languages: &["shellscript"],
    },
    ServerDef {
        name: "YAML",
        registry: "yaml-language-server",
        packages: &["yaml-language-server"],
        command: &["yaml-language-server", "--stdio"],
        languages: &["yaml"],
    },
    ServerDef {
        name: "Pyright",
        registry: "pyright",
        packages: &["pyright"],
        command: &["pyright-langserver", "--stdio"],
        languages: &["python"],
    },
    ServerDef {
        name: "Docker",
        registry: "dockerfile-language-server",
        packages: &["dockerfile-language-server-nodejs"],
        command: &["docker-langserver", "--stdio"],
        languages: &["dockerfile"],
    },
    ServerDef {
        name: "rust-analyzer",
        registry: "rust-analyzer",
        packages: &[],
        command: &["rust-analyzer"],
        languages: &["rust"],
    },
    ServerDef {
        name: "gopls",
        registry: "gopls",
        packages: &[],
        command: &["gopls"],
        languages: &["go"],
    },
    ServerDef {
        name: "clangd",
        registry: "clangd",
        packages: &[],
        command: &["clangd"],
        languages: &["c", "cpp"],
    },
    native("ols", &["ols"], &["odin"]),
    native("zls", &["zls"], &["zig"]),
    native("lua-language-server", &["lua-language-server"], &["lua"]),
    native("clojure-lsp", &["clojure-lsp"], &["clojure"]),
    native("elixir-ls", &["elixir-ls"], &["elixir"]),
    native(
        "haskell-language-server",
        &["haskell-language-server-wrapper", "--lsp"],
        &["haskell"],
    ),
    native("nil", &["nil"], &["nix"]),
    native("texlab", &["texlab"], &["latex"]),
    native("terraform-ls", &["terraform-ls", "serve"], &["terraform"]),
    native("nimlangserver", &["nimlangserver"], &["nim"]),
    native("crystalline", &["crystalline"], &["crystal"]),
    native("serve-d", &["serve-d"], &["d"]),
    native("v-analyzer", &["v-analyzer"], &["v"]),
    native(
        "kotlin-language-server",
        &["kotlin-language-server"],
        &["kotlin"],
    ),
];

fn servers_dir() -> PathBuf {
    settings::data_dir().join("servers")
}

pub use crate::os::on_path;

pub fn locate(program: &str) -> Option<PathBuf> {
    let managed = servers_dir().join("node_modules/.bin").join(program);
    std::iter::once(managed)
        .chain(std::env::split_paths(&std::env::var_os("PATH")?).map(|folder| folder.join(program)))
        .filter_map(crate::os::runnable)
        .find_map(|path| {
            let proxy = std::fs::read_link(&path)
                .is_ok_and(|target| target.file_stem().is_some_and(|name| name == "rustup"));
            if proxy {
                in_toolchain(program)
            } else {
                Some(path)
            }
        })
        .or_else(|| crate::remote::has(program).then(|| program.into()))
}

fn in_toolchain(program: &str) -> Option<PathBuf> {
    let home = std::env::var_os("RUSTUP_HOME")
        .map_or_else(|| crate::os::home().join(".rustup"), PathBuf::from);
    let mut found: Vec<_> = std::fs::read_dir(home.join("toolchains"))
        .ok()?
        .flatten()
        .map(|entry| entry.path().join("bin").join(program))
        .filter_map(crate::os::runnable)
        .collect();
    found.sort_by_key(|path| !path.to_string_lossy().contains("stable-"));
    found.into_iter().next()
}

impl ServerDef {
    pub fn is_installed(&self) -> bool {
        self.command().is_some()
    }

    fn command(&self) -> Option<Vec<String>> {
        let program = crate::language::store::command_of(self.registry)
            .and_then(|command| command.into_iter().next())
            .or_else(|| Some(locate(self.command[0])?.to_string_lossy().into_owned()))?;
        Some(
            std::iter::once(program)
                .chain(self.command[1..].iter().map(|arg| arg.to_string()))
                .collect(),
        )
    }
}

#[derive(Clone, Debug)]
pub struct Diagnostic {
    pub range: Value,
    pub severity: u64,
    pub message: SharedString,
    pub source: SharedString,
    pub raw: Value,
}

#[derive(Clone)]
struct Document {
    lang: &'static Lang,
    version: usize,
    rope: Rope,
}

#[derive(Clone)]
pub struct Progress {
    pub server: SharedString,
    token: String,
    pub title: String,
    pub message: String,
    pub percent: Option<u64>,
}

struct Server {
    rpc: Rpc,
    languages: Vec<String>,
    capabilities: Option<Value>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.rpc.stop();
    }
}

pub enum LspEvent {
    ApplyEdit(Value),
    Diagnostics,
    Refresh,
    Message(String),
}

fn memory(pid: u32) -> Option<u64> {
    if cfg!(target_os = "macos") {
        let all = crate::guard::family(pid)
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let output = crate::os::command("ps")
            .args(["-o", "rss=", "-p", &all])
            .output()
            .ok()?;
        return Some(
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .filter_map(|line| line.trim().parse::<u64>().ok())
                .sum::<u64>()
                / 1024,
        );
    }
    let pages = |pid: u32| {
        std::fs::read_to_string(format!("/proc/{pid}/statm"))
            .ok()?
            .split(' ')
            .nth(1)?
            .parse::<u64>()
            .ok()
    };
    Some(
        crate::guard::family(pid)
            .into_iter()
            .filter_map(pages)
            .sum::<u64>()
            * 4
            / 1024,
    )
    .filter(|size| *size > 0)
}

pub struct Service {
    pub name: SharedString,
    pub detail: String,
    pub here: bool,
    pub busy: bool,
}

pub struct Lsp {
    pub root: Arc<Path>,
    servers: HashMap<SharedString, Server>,
    failed: HashMap<SharedString, String>,
    declined: HashSet<SharedString>,
    watching: HashSet<SharedString>,
    documents: HashMap<PathBuf, Document>,
    diagnostics: HashMap<PathBuf, HashMap<SharedString, Vec<Diagnostic>>>,
    pub installing: Option<SharedString>,
    working: Vec<Progress>,
    unused: HashMap<SharedString, Instant>,
    away: Option<Instant>,
    paused: bool,
    asleep: bool,
    _rest: Option<gpui::Task<()>>,
    reported: Instant,
    linting: HashMap<&'static str, Option<PathBuf>>,
    complained: HashSet<String>,
    pulls: HashMap<PathBuf, gpui::Task<()>>,
}

impl EventEmitter<LspEvent> for Lsp {}

pub fn uri(path: &Path) -> String {
    let path = crate::os::slashed(path);
    let mut out = String::from(if path.starts_with('/') {
        "file://"
    } else {
        "file:///"
    });
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"/-_.~".contains(&byte) || cfg!(windows) && byte == b':'
        {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

pub fn from_uri(uri: &str) -> Option<PathBuf> {
    let mut bytes = uri.strip_prefix("file://")?.bytes();
    let mut out = Vec::new();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let pair = [bytes.next()?, bytes.next()?];
            out.push(u8::from_str_radix(std::str::from_utf8(&pair).ok()?, 16).ok()?);
        } else {
            out.push(byte);
        }
    }
    let path = String::from_utf8(out).ok()?;
    #[cfg(windows)]
    let path = match path.strip_prefix('/').and_then(|rest| rest.split_once(':')) {
        Some((drive, rest)) if drive.len() == 1 => {
            format!("{}:{}", drive.to_uppercase(), rest.replace('/', "\\"))
        }
        _ => path.replace('/', "\\"),
    };
    Some(path.into())
}

pub fn registry_name(server: &str) -> &str {
    SERVERS
        .iter()
        .find(|def| def.name == server)
        .map_or(server, |def| def.registry)
}

fn language_id(server: &str, lang: &Lang) -> &'static str {
    if lang.id == "blade" && server != "Tailwind CSS" {
        "html"
    } else {
        lang.id
    }
}

impl Lsp {
    pub fn new(root: Arc<Path>) -> Self {
        Self {
            root,
            servers: HashMap::new(),
            failed: HashMap::new(),
            declined: HashSet::new(),
            watching: HashSet::new(),
            documents: HashMap::new(),
            diagnostics: HashMap::new(),
            installing: None,
            working: Vec::new(),
            unused: HashMap::new(),
            away: None,
            paused: false,
            asleep: false,
            _rest: None,
            reported: Instant::now(),
            linting: HashMap::new(),
            complained: HashSet::new(),
            pulls: HashMap::new(),
        }
    }

    pub fn watch_idle(&mut self, cx: &mut Context<Self>) {
        self._rest = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(20))
                    .await;
                if this.update(cx, |this, cx| this.rest(cx)).is_err() {
                    break;
                }
            }
        }));
    }

    fn rest(&mut self, cx: &mut Context<Self>) {
        let minutes = settings::of(&self.root, "idle_servers", cx)
            .as_f64()
            .unwrap_or(10.);
        if minutes <= 0. {
            return;
        }
        let limit = Duration::from_secs_f64(minutes * 60.);
        let away = settings::of(&self.root, "idle_background", cx) == json!(true)
            && self.away.is_some_and(|since| since.elapsed() > limit * 3);
        let names: Vec<_> = self.servers.keys().cloned().collect();
        for name in names {
            let used = !away
                && self.documents.values().any(|document| {
                    self.servers[&name]
                        .languages
                        .iter()
                        .any(|id| id == document.lang.id)
                });
            if used {
                self.unused.remove(&name);
            } else if away
                || self
                    .unused
                    .entry(name.clone())
                    .or_insert_with(Instant::now)
                    .elapsed()
                    > limit
            {
                self.servers.remove(&name);
                self.unused.remove(&name);
                self.working.retain(|one| one.server != name);
                cx.notify();
            }
        }
    }

    pub fn is_asleep(&self) -> bool {
        self.asleep
    }

    pub fn sleep(&mut self, asleep: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.asleep, asleep) == asleep {
            return;
        }
        if asleep {
            self.servers.clear();
            self.unused.clear();
            self.pulls.clear();
            self.working
                .retain(|one| tools::TOOLS.iter().any(|tool| one.server == tool.title));
        } else {
            self.start_all(cx);
            for path in self.documents.keys().cloned().collect::<Vec<_>>() {
                self.lint(&path, cx);
            }
        }
        cx.notify();
    }

    fn start_all(&mut self, cx: &mut Context<Self>) {
        let languages: Vec<_> = self
            .documents
            .values()
            .map(|document| document.lang)
            .collect();
        for lang in languages {
            self.start(lang, cx);
        }
    }

    pub fn focused(&mut self, on: bool, cx: &mut Context<Self>) {
        self.away = if on {
            None
        } else {
            self.away.or_else(|| Some(Instant::now()))
        };
        if on {
            self.start_all(cx);
        }
    }

    pub fn services(&self, lang: Option<&'static Lang>, cx: &App) -> Vec<Service> {
        let mut out: Vec<Service> = Vec::new();
        for (name, server) in &self.servers {
            let progress = self.working.iter().find(|one| one.server == *name);
            let state = match progress {
                _ if server.capabilities.is_none() => "Starting…".to_string(),
                Some(one) => one.percent.map_or(format!("{}…", one.title), |percent| {
                    format!("{} {percent}%", one.title)
                }),
                None => "Running".into(),
            };
            let size = server
                .rpc
                .pid()
                .and_then(memory)
                .map(|size| {
                    if size >= 1024 {
                        format!(" · {:.1} GB", size as f64 / 1024.)
                    } else {
                        format!(" · {size} MB")
                    }
                })
                .unwrap_or_default();
            let here = lang.is_some_and(|lang| server.languages.iter().any(|id| id == lang.id));
            out.push(Service {
                name: name.clone(),
                detail: state + &size,
                here,
                busy: progress.is_some() || server.capabilities.is_none(),
            });
        }
        out.extend(
            lang.into_iter()
                .flat_map(|lang| self.failures(lang.id))
                .map(|name| Service {
                    name,
                    detail: "Stopped".into(),
                    here: true,
                    busy: false,
                }),
        );
        out.sort_by_key(|one| (!one.here, one.name.clone()));
        let chosen = lang
            .map(|lang| tools::chosen(Some(&self.root), lang.id, cx))
            .unwrap_or_default();
        for tool in chosen.iter().filter_map(|name| tools::named(name)) {
            let count = self
                .diagnostics
                .values()
                .filter_map(|all| all.get(tool.title))
                .map(Vec::len)
                .sum::<usize>();
            let detail = match (tool.lint, self.linting.contains_key(tool.name)) {
                _ if !tool.is_ready(Some(&self.root)) => "Not installed".into(),
                (true, true) => "Checking…".to_string(),
                (true, _) if count == 1 => "Checks on save · 1 problem".into(),
                (true, _) => format!("Checks on save · {count} problems"),
                _ => "Formats this file".into(),
            };
            let detail = tool
                .config(&self.root)
                .map_or(detail.clone(), |file| format!("{detail} · {file}"));
            out.push(Service {
                name: tool.title.into(),
                detail,
                here: true,
                busy: self.linting.contains_key(tool.name),
            });
        }
        out
    }

    pub fn progress(&self) -> Vec<Progress> {
        let starting = self
            .servers
            .iter()
            .filter(|(_, server)| server.capabilities.is_none());
        let starting = starting.map(|(name, _)| Progress {
            server: name.clone(),
            token: String::new(),
            title: "Starting".into(),
            message: String::new(),
            percent: None,
        });
        self.working.iter().cloned().chain(starting).collect()
    }

    pub fn failures(&self, language: &str) -> Vec<SharedString> {
        let mut out: Vec<_> = self
            .failed
            .keys()
            .filter(|name| !self.declined.contains(*name))
            .filter(|name| {
                SERVERS
                    .iter()
                    .find(|def| def.name == name.as_ref())
                    .is_none_or(|def| def.languages.contains(&language))
            })
            .cloned()
            .collect();
        out.sort();
        out
    }

    fn report(&mut self, name: &SharedString, params: &Value, cx: &mut Context<Self>) {
        let (token, value) = (params["token"].to_string(), &params["value"]);
        let text = |key: &str| value[key].as_str().map(|text| text.trim().to_string());
        let percent = value["percentage"]
            .as_f64()
            .map(|percent| percent.clamp(0., 100.) as u64);
        let known = self
            .working
            .iter()
            .position(|one| one.server == *name && one.token == token);
        match (value["kind"].as_str(), known) {
            (Some("begin"), _) => {
                let next = Progress {
                    server: name.clone(),
                    token,
                    title: text("title").unwrap_or_default(),
                    message: text("message").unwrap_or_default(),
                    percent,
                };
                match known {
                    Some(ix) => self.working[ix] = next,
                    None => self.working.push(next),
                }
            }
            (Some("report"), Some(ix)) => {
                let one = &mut self.working[ix];
                one.message = text("message").unwrap_or(std::mem::take(&mut one.message));
                one.percent = percent.or(one.percent);
                if self.reported.elapsed() < Duration::from_millis(80) {
                    return;
                }
            }
            (Some("end"), Some(ix)) => drop(self.working.remove(ix)),
            _ => return,
        }
        self.reported = Instant::now();
        cx.notify();
    }

    fn lint(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(lang) = self
            .documents
            .get(path)
            .map(|document| document.lang)
            .filter(|_| {
                !self.asleep && path.starts_with(&self.root) && crate::trust::allows(&self.root)
            })
        else {
            return;
        };
        let chosen = tools::chosen(Some(&self.root), lang.id, cx);
        for tool in chosen
            .iter()
            .filter_map(|name| tools::named(name))
            .filter(|tool| tool.lint)
        {
            self.run_lint(tool, path.into(), cx);
        }
    }

    fn run_lint(&mut self, tool: &'static tools::Tool, path: PathBuf, cx: &mut Context<Self>) {
        if let Some(waiting) = self.linting.get_mut(tool.name) {
            *waiting = Some(path);
            return;
        }
        let Some(rope) = self
            .documents
            .get(&path)
            .map(|document| document.rope.clone())
        else {
            return;
        };
        self.linting.insert(tool.name, None);
        let name = SharedString::from(tool.title);
        let shown = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        self.working.push(Progress {
            server: name.clone(),
            token: String::new(),
            title: "Analysing".into(),
            message: shown,
            percent: None,
        });
        cx.notify();
        let job = tools::Job::new(tool, &self.root, &path, String::new(), "", cx);
        let work = cx.background_spawn(async move { job.lint() });
        cx.spawn(async move |this, cx| {
            let outcome = work.await;
            this.update(cx, |this, cx| {
                this.working.retain(|one| one.server != name);
                let found = match outcome {
                    Ok(found) => found,
                    Err(error) => {
                        if this.complained.insert(error.clone()) {
                            cx.emit(LspEvent::Message(format!("{error} (could not analyse)")));
                        }
                        Vec::new()
                    }
                };
                let items = found.into_iter().map(|problem| {
                    let line = (problem.line as usize - 1).min(rope.len_lines().saturating_sub(1));
                    let text = rope.line(line).to_string();
                    let start = problem.column.map_or(text.len() - text.trim_start().len(), |column| column.saturating_sub(1) as usize);
                    let range = json!({ "start": { "line": line, "character": start }, "end": { "line": line, "character": text.trim_end().encode_utf16().count().max(start) } });
                    let raw = json!({ "range": range, "severity": problem.severity, "message": problem.message, "source": tool.title });
                    Diagnostic { range, severity: problem.severity, message: problem.message.into(), source: name.clone(), raw }
                });
                if this.documents.contains_key(&path) {
                    let items = items.collect();
                    this.diagnostics.entry(path).or_default().insert(name, items);
                }
                cx.emit(LspEvent::Diagnostics);
                cx.notify();
                if let Some(Some(next)) = this.linting.remove(tool.name) {
                    this.run_lint(tool, next, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn running(&self) -> Vec<(SharedString, bool)> {
        let mut out: Vec<_> = self
            .servers
            .iter()
            .map(|(name, server)| (name.clone(), server.capabilities.is_some()))
            .collect();
        out.sort();
        out
    }

    pub fn failure(&self, name: &str) -> Option<&String> {
        self.failed.get(name)
    }

    pub fn diagnostics(&self, path: &Path) -> Vec<Diagnostic> {
        self.diagnostics
            .get(path)
            .map(|servers| servers.values().flatten().cloned().collect())
            .unwrap_or_default()
    }

    pub fn all_diagnostics(&self) -> Vec<(&PathBuf, &Diagnostic)> {
        let mut all: Vec<_> = self
            .diagnostics
            .iter()
            .flat_map(|(path, servers)| servers.values().flatten().map(move |item| (path, item)))
            .collect();
        all.sort_by_key(|(path, item)| {
            (item.severity, *path, item.range["start"]["line"].as_u64())
        });
        all
    }

    pub fn count(&self, severity: u64) -> usize {
        self.diagnostics
            .values()
            .flat_map(|servers| servers.values().flatten())
            .filter(|item| item.severity == severity)
            .count()
    }

    pub fn missing(&self, lang: &Lang) -> Option<&'static ServerDef> {
        let covered = || {
            self.ready(lang.id).any(|(_, server)| {
                server
                    .capabilities
                    .as_ref()
                    .is_some_and(|all| !all["definitionProvider"].is_null())
            })
        };
        SERVERS.iter().find(|def| {
            def.languages.contains(&lang.id)
                && self.wants(def)
                && !def.is_installed()
                && !(def.packages.is_empty() && covered())
        })
    }

    pub fn install(&mut self, def: &'static ServerDef, cx: &mut Context<Self>) {
        if self.installing.is_some() {
            return;
        }
        self.installing = Some(def.name.into());
        cx.notify();
        let install = cx.background_spawn(async move {
            if def.packages.is_empty() {
                return crate::language::store::install_named(def.registry);
            }
            let folder = servers_dir();
            std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
            crate::language::packages::add(
                &folder,
                &def.packages
                    .iter()
                    .map(|name| name.to_string())
                    .collect::<Vec<_>>(),
                false,
            )
        });
        cx.spawn(async move |this, cx| {
            let outcome = install.await;
            this.update(cx, |this, cx| {
                this.installing = None;
                cx.emit(LspEvent::Message(match outcome {
                    Ok(()) => format!("{} language server installed", def.name),
                    Err(error) => format!("{} could not be installed: {error}", def.name),
                }));
                this.restart(cx);
            })
            .ok();
        })
        .detach();
    }

    pub fn pause(&mut self, cx: &mut Context<Self>) {
        self.restart(cx);
        self.paused = true;
        self.servers.clear();
        self.working.clear();
        cx.notify();
    }

    pub fn rpc(&self, name: &str) -> Option<Rpc> {
        self.servers
            .get(name)
            .filter(|server| server.capabilities.is_some())
            .map(|server| server.rpc.clone())
    }

    pub fn source_kinds(&self, path: &Path) -> Vec<(SharedString, String)> {
        let Some(document) = self.documents.get(path) else {
            return Vec::new();
        };
        let mut out: Vec<_> = self
            .ready(document.lang.id)
            .flat_map(|(name, server)| {
                let kinds = server
                    .capabilities
                    .as_ref()
                    .and_then(|all| strings(&all["codeActionProvider"]["codeActionKinds"]))
                    .unwrap_or_default();
                kinds
                    .into_iter()
                    .filter(|kind| kind.starts_with("source."))
                    .map(|kind| (name.clone(), kind))
            })
            .collect();
        out.sort();
        out
    }

    pub fn restart_one(&mut self, name: &SharedString, cx: &mut Context<Self>) {
        self.servers.remove(name);
        self.failed.remove(name);
        self.declined.remove(name);
        self.working.retain(|one| one.server != *name);
        self.diagnostics
            .values_mut()
            .for_each(|servers| forget(servers, name));
        self.paused = false;
        self.start_all(cx);
        cx.emit(LspEvent::Diagnostics);
        cx.notify();
    }

    pub fn check_with(&mut self, tool: &'static tools::Tool, path: &Path, cx: &mut Context<Self>) {
        self.run_lint(tool, path.into(), cx);
    }

    pub fn teach_settings(&self, cx: &App) {
        if let Some(server) = self
            .servers
            .get("JSON")
            .filter(|server| server.capabilities.is_some())
        {
            server.rpc.notify(
                "workspace/didChangeConfiguration",
                json!({ "settings": with_schema("JSON", configuration(&self.root, cx)) }),
            );
        }
    }

    pub fn restart(&mut self, cx: &mut Context<Self>) {
        self.paused = false;
        self.servers.clear();
        self.failed.clear();
        self.declined.clear();
        self.diagnostics.clear();
        self.complained.clear();
        self.working
            .retain(|one| tools::TOOLS.iter().any(|tool| one.server == tool.title));
        self.start_all(cx);
        for path in self.documents.keys().cloned().collect::<Vec<_>>() {
            self.lint(&path, cx);
        }
        cx.emit(LspEvent::Diagnostics);
        cx.notify();
    }

    pub fn open(&mut self, path: PathBuf, lang: &'static Lang, rope: Rope, cx: &mut Context<Self>) {
        if self
            .documents
            .get(&path)
            .is_some_and(|known| known.lang.id == lang.id)
        {
            return;
        }
        let document = Document {
            lang,
            version: 0,
            rope,
        };
        self.start(lang, cx);
        for (name, server) in self.ready(lang.id) {
            server
                .rpc
                .notify("textDocument/didOpen", open_params(name, &path, &document));
        }
        self.documents.insert(path.clone(), document);
        self.pull(&path, cx);
        self.lint(&path, cx);
    }

    fn pull(&mut self, path: &Path, cx: &mut Context<Self>) {
        let sources = self.providers(path, "diagnosticProvider");
        if sources.is_empty() {
            return;
        }
        let own = path.to_path_buf();
        let task = cx.spawn(async move |this, cx| {
            let timer = cx.background_executor().clone();
            timer.timer(Duration::from_millis(300)).await;
            for (name, rpc) in sources {
                for wait in [1, 3, 0] {
                    let params = json!({ "textDocument": { "uri": uri(&own) } });
                    let reply = rpc.request("textDocument/diagnostic", params).await;
                    let done = this.update(cx, |this, cx| {
                        let Ok(reply) = &reply else {
                            return false;
                        };
                        if reply["items"].is_array() {
                            let found = found(&name, &own, &reply["items"]);
                            let all = this.diagnostics.entry(own.clone()).or_default();
                            all.insert(pulled(&name), found);
                            cx.emit(LspEvent::Diagnostics);
                            cx.notify();
                        }
                        true
                    });
                    if done.unwrap_or(true) || wait == 0 {
                        break;
                    }
                    timer.timer(Duration::from_secs(wait)).await;
                }
            }
        });
        self.pulls.insert(path.into(), task);
    }

    fn pull_all(&mut self, cx: &mut Context<Self>) {
        for path in self.documents.keys().cloned().collect::<Vec<_>>() {
            self.pull(&path, cx);
        }
    }

    pub fn is_starting(&self, language: &str) -> bool {
        self.servers.values().any(|server| {
            server.capabilities.is_none() && server.languages.iter().any(|id| id == language)
        })
    }

    pub fn wake(
        &mut self,
        path: &Path,
        lang: &'static Lang,
        text: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        self.sleep(false, cx);
        let fresh = !self.documents.contains_key(path);
        if fresh {
            self.open(path.into(), lang, Rope::from_str(text), cx);
        }
        fresh
    }

    pub fn movers(&self, kind: &str, path: &Path) -> Vec<Rpc> {
        let folder = path.is_dir();
        let fits = |server: &Server| {
            let all = server.capabilities.as_ref()?;
            let filters = all["workspace"]["fileOperations"][kind]["filters"].as_array()?;
            Some(filters.iter().any(|filter| {
                let pattern = &filter["pattern"];
                let kind = pattern["matches"].as_str();
                let mut globs = ignore::gitignore::GitignoreBuilder::new(&self.root);
                let _ = globs.add_line(None, pattern["glob"].as_str().unwrap_or("**"));
                kind.is_none_or(|kind| (kind == "folder") == folder)
                    && globs
                        .build()
                        .is_ok_and(|globs| globs.matched(path, folder).is_ignore())
            }))
        };
        self.servers
            .values()
            .filter(|server| fits(server) == Some(true))
            .map(|server| server.rpc.clone())
            .collect()
    }

    pub fn runs(&self, name: &SharedString, command: &str) -> bool {
        let all = self
            .servers
            .get(name)
            .and_then(|one| one.capabilities.as_ref());
        all.and_then(|all| all["executeCommandProvider"]["commands"].as_array())
            .is_some_and(|all| all.iter().any(|one| one == command))
    }

    pub fn change(
        &mut self,
        path: &Path,
        version: usize,
        rope: Rope,
        changes: Vec<Value>,
        cx: &mut Context<Self>,
    ) {
        let Some(document) = self.documents.get_mut(path) else {
            return;
        };
        document.version = version;
        document.rope = rope;
        let document = document.clone();
        for (_, server) in self.ready(document.lang.id) {
            let sync = server
                .capabilities
                .as_ref()
                .map(|all| &all["textDocumentSync"]);
            let kind = sync.and_then(|sync| sync.as_u64().or(sync["change"].as_u64()));
            let changes = match kind {
                Some(2) => json!(changes),
                Some(1) => json!([{ "text": document.rope.to_string() }]),
                _ => continue,
            };
            server.rpc.notify(
                "textDocument/didChange",
                json!({
                    "textDocument": { "uri": uri(path), "version": version },
                    "contentChanges": changes,
                }),
            );
        }
        self.pull(path, cx);
    }

    pub fn saved(&mut self, path: &Path, cx: &mut Context<Self>) {
        if let Some(document) = self.documents.get(path) {
            for (_, server) in self.ready(document.lang.id) {
                server.rpc.notify(
                    "textDocument/didSave",
                    json!({ "textDocument": { "uri": uri(path) }, "text": document.rope.to_string() }),
                );
            }
        }
        self.pull_all(cx);
        self.lint(path, cx);
    }

    pub fn close(&mut self, path: &Path) {
        self.pulls.remove(path);
        if let Some(document) = self.documents.remove(path) {
            for (_, server) in self.ready(document.lang.id) {
                server.rpc.notify(
                    "textDocument/didClose",
                    json!({ "textDocument": { "uri": uri(path) } }),
                );
            }
        }
    }

    pub fn files_changed(&self, events: &[notify::Event]) {
        if !self.servers.keys().any(|name| self.watching.contains(name)) {
            return;
        }
        let mut changes: BTreeMap<&Path, u8> = BTreeMap::new();
        for event in events {
            for path in event.paths.iter().filter(|path| {
                path.starts_with(&self.root)
                    && !path.components().any(|part| part.as_os_str() == ".git")
            }) {
                let kind = if !path.exists() {
                    3
                } else if event.kind.is_create() {
                    1
                } else {
                    2
                };
                changes
                    .entry(path)
                    .and_modify(|was| *was = if *was == 1 && kind == 2 { 1 } else { kind })
                    .or_insert(kind);
            }
        }
        let changes: Vec<_> = changes
            .iter()
            .map(|(path, kind)| json!({ "uri": uri(path), "type": kind }))
            .collect();
        for (_, server) in self
            .servers
            .iter()
            .filter(|(name, _)| !changes.is_empty() && self.watching.contains(*name))
        {
            server.rpc.notify(
                "workspace/didChangeWatchedFiles",
                json!({ "changes": changes }),
            );
        }
    }

    fn ready(&self, language: &str) -> impl Iterator<Item = (&SharedString, &Server)> {
        self.servers.iter().filter(move |(_, server)| {
            server.capabilities.is_some() && server.languages.iter().any(|id| id == language)
        })
    }

    pub fn providers(&self, path: &Path, capability: &str) -> Vec<Provider> {
        let Some(document) = self.documents.get(path) else {
            return Vec::new();
        };
        let mut out: Vec<_> = self
            .ready(document.lang.id)
            .filter(|(_, server)| {
                server.capabilities.as_ref().is_some_and(|all| {
                    !all[capability].is_null() && all[capability] != json!(false)
                })
            })
            .map(|(name, server)| (name.clone(), server.rpc.clone()))
            .collect();
        out.sort_by_key(|(name, _)| SERVERS.iter().position(|def| def.name == name.as_ref()));
        out
    }

    pub fn triggers(&self, path: &Path, capability: &str) -> Vec<String> {
        let Some(document) = self.documents.get(path) else {
            return Vec::new();
        };
        self.ready(document.lang.id)
            .filter_map(|(_, server)| {
                server.capabilities.as_ref()?[capability]["triggerCharacters"].as_array()
            })
            .flatten()
            .filter_map(|value| value.as_str().map(str::to_string))
            .collect()
    }

    fn start(&mut self, lang: &'static Lang, cx: &mut Context<Self>) {
        if self.paused || self.asleep || !crate::trust::allows(&self.root) {
            return;
        }
        let overrides = settings::of(&self.root, "servers", cx);
        for def in SERVERS
            .iter()
            .filter(|def| def.languages.contains(&lang.id))
        {
            let own = overrides
                .as_object()
                .into_iter()
                .flatten()
                .any(|(name, entry)| {
                    name != def.name
                        && strings(&entry["languages"])
                            .is_some_and(|all| all.iter().any(|id| id == lang.id))
                        && strings(&entry["command"]).is_some_and(|all| {
                            Path::new(&all[0]).file_stem() == Some(def.command[0].as_ref())
                        })
                });
            if own || overrides[def.name] == json!(false) || !self.wants(def) {
                continue;
            }
            let custom = strings(&overrides[def.name]["command"]);
            if let Some(command) = custom.or_else(|| def.command()) {
                let languages = def.languages.iter().map(|id| id.to_string()).collect();
                self.launch(def.name.into(), command, languages, cx);
            }
        }
        for (name, command, languages) in crate::language::store::servers_for(lang.id) {
            if overrides[&name] != json!(false) && SERVERS.iter().all(|def| def.registry != name) {
                self.launch(name.into(), command, languages, cx);
            }
        }
        for (name, entry) in overrides.as_object().into_iter().flatten() {
            let Some(languages) = strings(&entry["languages"]) else {
                continue;
            };
            if SERVERS.iter().all(|def| def.name != name)
                && languages.iter().any(|id| id == lang.id)
                && let Some(command) = strings(&entry["command"])
            {
                self.launch(name.clone().into(), command, languages, cx);
            }
        }
        let own = settings::get("own_languages", cx);
        let server = own[lang.name]["server"].as_str().unwrap_or_default();
        let command: Vec<_> = server.split_whitespace().map(str::to_string).collect();
        if !command.is_empty() && overrides[lang.name] != json!(false) {
            self.launch(lang.name.into(), command, vec![lang.id.into()], cx);
        }
    }

    fn wants(&self, def: &ServerDef) -> bool {
        def.name != "Tailwind CSS"
            || std::fs::read_to_string(self.root.join("package.json"))
                .is_ok_and(|text| text.contains("tailwindcss"))
    }

    fn launch(
        &mut self,
        name: SharedString,
        command: Vec<String>,
        languages: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        if self.servers.contains_key(&name) || self.failed.contains_key(&name) {
            return;
        }
        let (rpc, mut events) = match Rpc::spawn(&command, &self.root, Framing::Header) {
            Ok(started) => started,
            Err(error) => {
                self.failed.insert(name, error.to_string());
                cx.notify();
                return;
            }
        };
        self.servers.insert(
            name.clone(),
            Server {
                rpc: rpc.clone(),
                languages,
                capabilities: None,
            },
        );
        let start = rpc.request("initialize", initialize_params(&name, &self.root, cx));
        let starting = name.clone();
        let (own, source) = (rpc.downgrade(), rpc.downgrade());
        cx.spawn(async move |this, cx| {
            let outcome = start.await;
            this.update(cx, |this, cx| {
                if !this
                    .servers
                    .get(&starting)
                    .is_some_and(|server| server.rpc.is(&own))
                {
                    return;
                }
                match outcome {
                    Ok(result) => this.initialized(&starting, result["capabilities"].clone(), cx),
                    Err(error) => {
                        this.servers.remove(&starting);
                        this.working.retain(|one| one.server != starting);
                        if error != crate::language::rpc::STOPPED {
                            this.declined.insert(starting.clone());
                        }
                        this.failed.entry(starting).or_insert(error);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.spawn(async move |this, cx| {
            while let Some(event) = events.next().await {
                let alive = this.update(cx, |this, cx| {
                    let current = this
                        .servers
                        .get(&name)
                        .is_some_and(|server| server.rpc.is(&source));
                    if current {
                        this.receive(&name, event, cx);
                    }
                    current
                });
                if !alive.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn legend(&self, name: &SharedString) -> Vec<Option<Kind>> {
        let all = self
            .servers
            .get(name)
            .and_then(|server| server.capabilities.as_ref());
        let names =
            all.and_then(|all| all["semanticTokensProvider"]["legend"]["tokenTypes"].as_array());
        names
            .into_iter()
            .flatten()
            .map(|name| kind_of(name.as_str()?))
            .collect()
    }

    pub fn symbol_sources(&self) -> Vec<Rpc> {
        let mut servers: Vec<_> = self.servers.iter().collect();
        servers.sort_by_key(|(name, _)| *name);
        servers
            .into_iter()
            .filter(|(_, server)| {
                server.capabilities.as_ref().is_some_and(|all| {
                    let offered = &all["workspaceSymbolProvider"];
                    !offered.is_null() && *offered != json!(false)
                })
            })
            .map(|(_, server)| server.rpc.clone())
            .collect()
    }

    fn initialized(&mut self, name: &SharedString, capabilities: Value, cx: &mut Context<Self>) {
        cx.emit(LspEvent::Refresh);
        let Some(server) = self.servers.get_mut(name) else {
            return;
        };
        server.capabilities = Some(capabilities);
        server.rpc.notify("initialized", json!({}));
        server.rpc.notify(
            "workspace/didChangeConfiguration",
            json!({ "settings": with_schema(name, configuration(&self.root, cx)) }),
        );
        for (path, document) in &self.documents {
            if server.languages.iter().any(|id| id == document.lang.id) {
                server
                    .rpc
                    .notify("textDocument/didOpen", open_params(name, path, document));
            }
        }
        self.pull_all(cx);
    }

    fn receive(&mut self, name: &SharedString, event: Incoming, cx: &mut Context<Self>) {
        match event {
            Incoming::Notification { method, params } => match method.as_str() {
                "textDocument/publishDiagnostics" => {
                    let Some(path) = params["uri"].as_str().and_then(from_uri) else {
                        return;
                    };
                    let items = found(name, &path, &params["diagnostics"]);
                    self.diagnostics.entry(path).or_default().insert(name.clone(), items);
                    cx.emit(LspEvent::Diagnostics);
                    cx.notify();
                }
                "$/progress" => self.report(name, &params, cx),
                "indexingStarted" => self.report(name, &json!({ "token": "indexing", "value": { "kind": "begin", "title": "Indexing" } }), cx),
                "indexingEnded" => self.report(name, &json!({ "token": "indexing", "value": { "kind": "end" } }), cx),
                "window/showMessage" if params["type"].as_u64() == Some(1) => {
                    let message = params["message"].as_str().unwrap_or_default();
                    cx.emit(LspEvent::Message(format!("{name}: {message}")));
                }
                _ => {}
            },
            Incoming::Request { id, method, params } => {
                let Some(server) = self.servers.get(name) else {
                    return;
                };
                let reply = match method.as_str() {
                    "workspace/configuration" => {
                        let all = with_schema(name, configuration(&self.root, cx));
                        let whole = match name.as_ref() {
                            "eslint-lsp" => &all["eslint"],
                            "stylelint-lsp" | "stylelint-language-server" => &all["stylelint"],
                            _ => &all,
                        };
                        let items = params["items"].as_array().into_iter().flatten();
                        json!(items.map(|item| {
                            let section = item["section"].as_str().unwrap_or_default();
                            let found = section.split('.').filter(|part| !part.is_empty()).try_fold(if section.is_empty() { whole } else { &all }, |value, key| value.get(key));
                            found.cloned().unwrap_or_else(|| json!({}))
                        }).collect::<Vec<_>>())
                    }
                    "workspace/applyEdit" => {
                        cx.emit(LspEvent::ApplyEdit(params["edit"].clone()));
                        json!({ "applied": true })
                    }
                    "workspace/diagnostic/refresh" => {
                        let this = cx.weak_entity();
                        cx.defer(move |cx| {
                            this.update(cx, |this, cx| this.pull_all(cx)).ok();
                        });
                        Value::Null
                    }
                    "workspace/inlayHint/refresh" | "workspace/semanticTokens/refresh" | "workspace/codeLens/refresh" => {
                        cx.emit(LspEvent::Refresh);
                        Value::Null
                    }
                    "workspace/workspaceFolders" => folders(&self.root),
                    "client/registerCapability" => {
                        if params["registrations"].as_array().into_iter().flatten().any(|one| one["method"] == "workspace/didChangeWatchedFiles") {
                            self.watching.insert(name.clone());
                        }
                        Value::Null
                    }
                    _ => Value::Null,
                };
                server.rpc.respond(id, Ok(reply));
            }
            Incoming::Closed(errors) => {
                self.working.retain(|one| one.server != *name);
                if self.servers.remove(name).is_some() {
                    let last = errors.trim().lines().last().unwrap_or(QUIET).to_string();
                    if last == QUIET {
                        self.declined.insert(name.clone());
                    } else {
                        cx.emit(LspEvent::Message(format!("{name} stopped: {last}")));
                    }
                    self.failed.insert(name.clone(), last);
                }
                for servers in self.diagnostics.values_mut() {
                    forget(servers, name);
                }
                cx.notify();
            }
        }
    }
}

fn pulled(name: &str) -> SharedString {
    format!("{name} (asked)").into()
}

fn forget(servers: &mut HashMap<SharedString, Vec<Diagnostic>>, name: &str) {
    servers.remove(name);
    servers.remove(&pulled(name));
}

fn found(server: &str, path: &Path, items: &Value) -> Vec<Diagnostic> {
    let items = items.as_array().into_iter().flatten();
    let loose = server == "JSON" && takes_comments(path);
    items
        .filter(|item| !loose || item["code"] != 519)
        .map(|item| Diagnostic {
            range: item["range"].clone(),
            severity: item["severity"].as_u64().unwrap_or(1),
            message: item["message"]
                .as_str()
                .unwrap_or_default()
                .to_string()
                .into(),
            source: item["source"].as_str().unwrap_or(server).to_string().into(),
            raw: item.clone(),
        })
        .collect()
}

pub fn strings(value: &Value) -> Option<Vec<String>> {
    let items: Vec<_> = value
        .as_array()?
        .iter()
        .filter_map(|item| item.as_str().map(str::to_string))
        .collect();
    (!items.is_empty()).then_some(items)
}

pub fn request(
    path: &Path,
    lsp: &gpui::Entity<Lsp>,
    capability: &str,
    method: &str,
    params: Value,
    cx: &App,
) -> Vec<(
    Provider,
    impl Future<Output = Result<Value, String>> + use<>,
)> {
    lsp.read(cx)
        .providers(path, capability)
        .into_iter()
        .map(|(name, rpc)| {
            let reply = rpc.request(method, params.clone());
            ((name, rpc), reply)
        })
        .collect()
}

fn takes_comments(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let folder = path.parent().and_then(Path::file_name).unwrap_or_default();
    name.ends_with(".jsonc")
        || name.starts_with(".eslintrc")
        || (name.ends_with(".json")
            && (name.starts_with("tsconfig") || name.starts_with("jsconfig")))
        || name == "devcontainer.json"
        || folder == ".vscode"
        || folder == ".zed"
        || path == settings::settings_path()
}

fn open_params(server: &str, path: &Path, document: &Document) -> Value {
    json!({ "textDocument": {
        "uri": uri(path),
        "languageId": if document.lang.id == "json" && takes_comments(path) { "jsonc" } else { language_id(server, document.lang) },
        "version": document.version,
        "text": document.rope.to_string(),
    }})
}

fn folders(root: &Path) -> Value {
    json!([{ "uri": uri(root), "name": root.file_name().unwrap_or_default().to_string_lossy() }])
}

fn lenses() -> Value {
    let on = json!({ "enable": true });
    json!({ "enable": true, "run": on, "debug": { "enable": false }, "implementations": on, "references": { "adt": on, "enumVariant": { "enable": false }, "method": on, "trait": on } })
}

fn configuration(root: &Path, cx: &App) -> Value {
    let script = json!({
        "includeInlayParameterNameHints": "literals",
        "includeInlayFunctionParameterTypeHints": true,
        "includeInlayEnumMemberValueHints": true,
    });
    let counted = json!({ "enabled": true, "showOnAllFunctions": true });
    let schema = |file: &str, url: &str| json!({ "fileMatch": [file], "url": url });
    let mut all = json!({
        "css": { "validate": true, "lint": { "unknownAtRules": "ignore" } },
        "scss": { "validate": true, "lint": { "unknownAtRules": "ignore" } },
        "less": { "validate": true, "lint": { "unknownAtRules": "ignore" } },
        "html": { "format": { "enable": true }, "validate": { "scripts": false, "styles": false } },
        "json": { "validate": { "enable": true }, "format": { "enable": true }, "schemas": [
            schema("package.json", "https://json.schemastore.org/package.json"),
            schema("composer.json", "https://getcomposer.org/schema.json"),
            schema("tsconfig*.json", "https://json.schemastore.org/tsconfig.json"),
        ]},
        "intelephense": { "telemetry": { "enabled": false }, "files": { "maxSize": 5_000_000 } },
        "tailwindCSS": { "includeLanguages": { "blade": "html" }, "validate": true },
        "editor": { "tabSize": 4 },
        "eslint": {
            "validate": "on", "run": "onType", "quiet": false, "format": false, "nodePath": null, "useESLintClass": false, "onIgnoredFiles": "off",
            "options": {}, "rulesCustomizations": [], "problems": { "shortenToSingleLine": false }, "experimental": {},
            "workingDirectory": { "mode": "location" },
            "codeAction": { "disableRuleComment": { "enable": true, "location": "separateLine" }, "showDocumentation": { "enable": true } },
            "codeActionOnSave": { "enable": false, "mode": "all" },
        },
        "typescript": { "inlayHints": script, "referencesCodeLens": counted, "implementationsCodeLens": counted },
        "javascript": { "inlayHints": script, "referencesCodeLens": counted },
        "rust-analyzer": { "lens": lenses() },
        "gopls": { "semanticTokens": true, "hints": { "parameterNames": true, "constantValues": true, "rangeVariableTypes": true } },
        "stylelint": { "validate": ["css", "scss", "less", "postcss"] },
    });
    settings::merge(&mut all, &settings::of(root, "server_settings", cx));
    if all["eslint"]["format"].is_object() {
        all["eslint"]["format"] = all["eslint"]["format"]["enable"].clone();
    }
    all["eslint"]["workspaceFolder"] =
        json!({ "uri": uri(root), "name": root.file_name().unwrap_or_default().to_string_lossy() });
    all
}

fn with_schema(server: &str, mut all: Value) -> Value {
    if let (true, Some(schema), Some(list)) = (
        server == "JSON",
        crate::settings::schema::current(),
        all["json"]["schemas"].as_array_mut(),
    ) {
        list.push(json!({ "fileMatch": [settings::settings_path()], "url": "editar://schemas/settings.json", "schema": *schema }));
    }
    all
}

fn initialize_params(server: &str, root: &Path, cx: &App) -> Value {
    let mut params = json!({
        "processId": std::process::id(),
        "clientInfo": { "name": "EditAR", "version": env!("CARGO_PKG_VERSION") },
        "rootUri": uri(root),
        "rootPath": root,
        "workspaceFolders": folders(root),
        "initializationOptions": {
            "provideFormatter": true,
            "lens": lenses(),
            "handledSchemaProtocols": ["file", "http", "https"],
            "embeddedLanguages": { "css": true, "javascript": true },
            "storagePath": settings::data_dir().join("intelephense"),
            "workspace": { "symbol": { "search": { "kind": "all_symbols" } } },
        },
        "capabilities": {
            "workspace": {
                "applyEdit": true,
                "configuration": true,
                "workspaceFolders": true,
                "workspaceEdit": { "documentChanges": true },
                "didChangeConfiguration": {},
                "symbol": {},
                "inlayHint": { "refreshSupport": true },
                "semanticTokens": { "refreshSupport": true },
                "codeLens": { "refreshSupport": true },
                "diagnostics": { "refreshSupport": true },
                "fileOperations": { "willRename": true, "didRename": true },
                "didChangeWatchedFiles": { "dynamicRegistration": true },
            },
            "window": { "workDoneProgress": true },
            "textDocument": {
                "synchronization": { "didSave": true },
                "publishDiagnostics": { "relatedInformation": false },
                "completion": {
                    "completionItem": {
                        "snippetSupport": true,
                        "insertReplaceSupport": false,
                        "labelDetailsSupport": true,
                        "documentationFormat": ["plaintext", "markdown"],
                        "resolveSupport": { "properties": ["documentation", "detail", "additionalTextEdits"] },
                    },
                    "contextSupport": true,
                },
                "hover": { "contentFormat": ["markdown", "plaintext"] },
                "signatureHelp": { "signatureInformation": { "documentationFormat": ["plaintext"] } },
                "definition": { "linkSupport": true },
                "references": {},
                "implementation": { "linkSupport": true },
                "typeDefinition": { "linkSupport": true },
                "documentSymbol": { "hierarchicalDocumentSymbolSupport": true },
                "inlayHint": {},
                "callHierarchy": {},
                "semanticTokens": {
                    "requests": { "full": true },
                    "tokenTypes": TOKEN_TYPES,
                    "tokenModifiers": [],
                    "formats": ["relative"],
                    "augmentsSyntaxTokens": true,
                },
                "formatting": {},
                "rangeFormatting": {},
                "codeLens": {},
                "diagnostic": { "relatedDocumentSupport": false },
                "rename": {},
                "codeAction": {
                    "codeActionLiteralSupport": { "codeActionKind": { "valueSet": ["quickfix", "refactor", "source"] } },
                    "resolveSupport": { "properties": ["edit"] },
                    "dataSupport": true,
                },
            },
            "experimental": { "commands": { "commands": ["rust-analyzer.showReferences", "rust-analyzer.runSingle"] } },
        },
    });
    let zed = std::fs::read_to_string(root.join(".zed/settings.json"))
        .ok()
        .and_then(|text| settings::parse(&text).ok())
        .map(|all| all["lsp"][registry_name(server)]["initialization_options"].clone())
        .filter(Value::is_object);
    if let Some(zed) = zed {
        settings::merge(&mut params["initializationOptions"], &zed);
    }
    let own = &settings::of(root, "server_settings", cx)[registry_name(server)];
    if !own.is_null() {
        settings::merge(&mut params["initializationOptions"], own);
    }
    params
}

pub fn snippet(source: &str) -> (String, Option<std::ops::Range<usize>>) {
    let mut out = String::new();
    let mut stops: Vec<(u32, std::ops::Range<usize>)> = Vec::new();
    let mut open: Vec<(u32, usize)> = Vec::new();
    let mut chars = source.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.extend(chars.next()),
            '$' => {
                let braced = chars.next_if_eq(&'{').is_some();
                let mut name = String::new();
                while let Some(next) = chars.next_if(|c| c.is_ascii_alphanumeric() || *c == '_') {
                    name.push(next);
                }
                let number = name
                    .parse()
                    .ok()
                    .map(|stop: u32| if stop == 0 { u32::MAX } else { stop });
                if name.is_empty() {
                    out.push_str(if braced { "${" } else { "$" });
                    continue;
                }
                if !braced {
                    stops.extend(number.map(|stop| (stop, out.len()..out.len())));
                    continue;
                }
                match chars.next() {
                    Some(':') => open.push((number.unwrap_or(u32::MAX - 1), out.len())),
                    Some('|') => {
                        let start = out.len();
                        let mut first = true;
                        for next in chars.by_ref().take_while(|c| *c != '}') {
                            first &= next != ',' && next != '|';
                            if first {
                                out.push(next);
                            }
                        }
                        stops.extend(number.map(|stop| (stop, start..out.len())));
                    }
                    _ => stops.extend(number.map(|stop| (stop, out.len()..out.len()))),
                }
            }
            '}' if !open.is_empty() => {
                if let Some((stop, start)) = open.pop() {
                    stops.push((stop, start..out.len()));
                }
            }
            c => out.push(c),
        }
    }
    let first = stops
        .into_iter()
        .min_by_key(|(stop, range)| (*stop, range.start));
    (out, first.map(|(_, range)| range))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn servers_speak_known_languages() {
        for def in &SERVERS {
            for id in def.languages {
                assert!(Lang::all().any(|lang| lang.id == *id), "{} {id}", def.name);
            }
        }
    }

    #[test]
    fn uris_round_trip() {
        let path = Path::new("/tmp/a b/ñ#.php");
        assert_eq!(uri(path), "file:///tmp/a%20b/%C3%B1%23.php");
        assert_eq!(from_uri(&uri(path)).unwrap(), path);
    }

    #[test]
    fn snippets() {
        assert_eq!(snippet("a($1)$0"), ("a()".into(), Some(2..2)));
        assert_eq!(
            snippet("<div class=\"${1:name}\">$0</div>"),
            ("<div class=\"name\"></div>".into(), Some(12..16))
        );
        assert_eq!(snippet("${1|a,b|} \\$x"), ("a $x".into(), Some(0..1)));
        assert_eq!(snippet("plain"), ("plain".into(), None));
    }
}
