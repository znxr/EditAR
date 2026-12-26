use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::mpsc,
    time::Duration,
};

use futures::StreamExt;
use gpui::{AppContext, Context, Focusable, Global, Task, Window, WindowHandle};
use serde_json::{Value, json};

use super::{Panel, Target, Workspace};
use crate::{
    docker,
    language::lsp,
    os::{self, UnixListener, UnixStream},
    settings,
};

const FLAG: &str = "--mcp";
const PLACE: &str = "EDITAR_BRIDGE";
const KEY: &str = "EDITAR_BRIDGE_KEY";

const READ: &[(&str, &str, &str)] = &[
    (
        "trace_route",
        "Which code and which database tables an HTTP route uses, followed through controllers, services and models. Without url it lists the routes of the project. Reads Laravel, Express, Nest, Next, FastAPI, Flask, Django, Rails, Spring, Go and similar.",
        r#"{"type":"object","properties":{"method":{"type":"string","description":"GET if missing"},"url":{"type":"string","description":"Path or full address, for example /orders/5"}}}"#,
    ),
    (
        "ci_failures",
        "Why the checks of the last pushed commit of this branch failed on GitHub: the step and the lines of the log that matter.",
        r#"{"type":"object","properties":{}}"#,
    ),
    (
        "current_ticket",
        "The ticket (GitHub Issues, Jira or Trello) of the current branch, or the one open in EditAR, with its description and comments. It only reads.",
        r#"{"type":"object","properties":{}}"#,
    ),
    (
        "debug_state",
        "What EditAR's debugger shows now: why it is paused, the stack, the local values, the breakpoints and the last output.",
        r#"{"type":"object","properties":{}}"#,
    ),
    (
        "editor_state",
        "What the user sees in EditAR right now: project, open tabs, the active file with its cursor, unsaved files, visible panels and Git branch. Call it when the user says “this file”, “here” or “what I have open”.",
        r#"{"type":"object","properties":{}}"#,
    ),
    (
        "problems",
        "Errors and warnings EditAR already found with language servers and linters (PHPStan, ESLint, rust-analyzer…). Faster than running them yourself. Only covers files analysed so far; open a file to have it checked.",
        r#"{"type":"object","properties":{"path":{"type":"string","description":"Only this file or folder"}}}"#,
    ),
    (
        "code_navigation",
        "Semantic navigation with the language server: exact definition, references, implementations, hover types, the symbols of a file, who calls a function (callers), what it calls (calls), or symbols of the whole project by name (project_symbols, which needs query and no path). More precise than text search. The file is opened if needed.",
        r#"{"type":"object","properties":{"kind":{"type":"string","enum":["definition","references","implementation","hover","symbols","callers","calls","project_symbols"]},"query":{"type":"string"},"path":{"type":"string"},"line":{"type":"integer","description":"From 1"},"column":{"type":"integer","description":"From 1"}},"required":["kind"]}"#,
    ),
    (
        "git_status",
        "Branch, commits ahead and behind, and the changed files that EditAR shows in source control.",
        r#"{"type":"object","properties":{}}"#,
    ),
    (
        "list_commands",
        "Commands of EditAR's command palette, including the user's own. Run one with run_command.",
        r#"{"type":"object","properties":{"query":{"type":"string"}}}"#,
    ),
    (
        "list_requests",
        "Saved requests of EditAR's API client: id, method, name, URL and folder.",
        r#"{"type":"object","properties":{"query":{"type":"string"}}}"#,
    ),
    (
        "docker_containers",
        "Docker containers that EditAR shows, with their state, image and ports.",
        r#"{"type":"object","properties":{}}"#,
    ),
    (
        "toolbox",
        "EditAR's toolbox: exact results for conversions you should not do in your head. “text” is the input; for regex, the first line is the pattern and the rest the text; for bcrypt_check, the password and then the hash.",
        r#"{"type":"object","properties":{"tool":{"type":"string","enum":["base64_encode","base64_decode","url_encode","url_decode","html_escape","html_unescape","jwt_decode","json_format","json_minify","hashes","bcrypt_hash","bcrypt_check","uuid","password","time","color","change_case","number_bases","sort_lines","count","regex"]},"text":{"type":"string"}},"required":["tool"]}"#,
    ),
    (
        "get_settings",
        "The user's EditAR settings that can be changed with set_setting.",
        r#"{"type":"object","properties":{}}"#,
    ),
];

const ACT: &[(&str, &str, &str)] = &[
    (
        "rename_symbol",
        "Rename a function, class, variable or other symbol everywhere it is used, with the language server. Much safer than replacing text: it follows imports and leaves equal names of other things alone. The files are saved.",
        r#"{"type":"object","properties":{"path":{"type":"string"},"line":{"type":"integer","description":"From 1"},"column":{"type":"integer","description":"From 1, on the symbol"},"new_name":{"type":"string"}},"required":["path","line","column","new_name"]}"#,
    ),
    (
        "move_file",
        "Move or rename a file or folder of the project and update the imports that point to it, with the language server. Use it instead of mv. The files are saved.",
        r#"{"type":"object","properties":{"path":{"type":"string"},"to":{"type":"string","description":"New path, with the name"}},"required":["path","to"]}"#,
    ),
    (
        "quick_fix",
        "Fixes the language server offers: import what is missing, fix a warning, organize imports. With path and line it lists the ones of that line; without line, the ones for the whole file. Call it again with one of those titles to apply it.",
        r#"{"type":"object","properties":{"path":{"type":"string"},"line":{"type":"integer","description":"From 1"},"title":{"type":"string","description":"Exact title of the fix to apply"}},"required":["path"]}"#,
    ),
    (
        "run_tests",
        "Run the tests of the project and wait for the result, with the error of each one that fails. using runs only the tests that use a file, the best way to check a change. The user sees it in the tests panel. Works with Rust, Go, Python, JavaScript, TypeScript and PHP.",
        r#"{"type":"object","properties":{"scope":{"type":"string","enum":["all","failed","file","using","test","result"],"description":"result waits for tests already running"},"path":{"type":"string","description":"For file, using and test"},"name":{"type":"string","description":"Name of the test, for test"}},"required":["scope"]}"#,
    ),
    (
        "debug_breakpoint",
        "Set or remove a breakpoint in EditAR's debugger. With condition it stops only when that expression is true; with log it prints and does not stop.",
        r#"{"type":"object","properties":{"path":{"type":"string"},"line":{"type":"integer"},"condition":{"type":"string"},"log":{"type":"string","description":"Text, with expressions in {braces}"},"remove":{"type":"boolean"}},"required":["path","line"]}"#,
    ),
    (
        "debug_start",
        "Start a program or one test under EditAR's debugger and wait until it stops at a breakpoint or ends. Returns the stack, the local values and the output. Set breakpoints first. Use it to see real values instead of guessing or adding prints.",
        r#"{"type":"object","properties":{"path":{"type":"string","description":"File to debug, or file of the test"},"test":{"type":"string","description":"Name of one test in path"},"configuration":{"type":"string","description":"Name of a configuration in launch.json"}}}"#,
    ),
    (
        "debug_step",
        "Move the paused program and wait until it stops again. to runs until path and line.",
        r#"{"type":"object","properties":{"action":{"type":"string","enum":["continue","over","into","out","to","pause","stop"]},"path":{"type":"string"},"line":{"type":"integer"}},"required":["action"]}"#,
    ),
    (
        "debug_evaluate",
        "Value of an expression where the program is paused.",
        r#"{"type":"object","properties":{"expression":{"type":"string"}},"required":["expression"]}"#,
    ),
    (
        "open_file",
        "Open a file in EditAR, at a line if given, so the user sees it. Use it to show what you are talking about.",
        r#"{"type":"object","properties":{"path":{"type":"string"},"line":{"type":"integer"},"column":{"type":"integer"}},"required":["path"]}"#,
    ),
    (
        "show_diff",
        "Open the changes of a file against the last commit, side by side.",
        r#"{"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}"#,
    ),
    (
        "format_file",
        "Format a file with the formatter the user chose in EditAR.",
        r#"{"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}"#,
    ),
    (
        "notify",
        "Show a short notice in EditAR.",
        r#"{"type":"object","properties":{"text":{"type":"string"}},"required":["text"]}"#,
    ),
    (
        "set_commit_message",
        "Write the commit message box of source control. It does not commit: the user reviews it and does it.",
        r#"{"type":"object","properties":{"message":{"type":"string"}},"required":["message"]}"#,
    ),
    (
        "run_command",
        "Run a command of EditAR's command palette by its exact title, for example “Focus mode” or “Git: Graph”.",
        r#"{"type":"object","properties":{"title":{"type":"string"}},"required":["title"]}"#,
    ),
    (
        "run_in_terminal",
        "Run a command in a new terminal tab that the user sees and can stop. Good for servers, watchers and anything interactive. Read it later with terminal_output.",
        r#"{"type":"object","properties":{"command":{"type":"string"},"name":{"type":"string","description":"Short title of the tab"},"folder":{"type":"string"}},"required":["command"]}"#,
    ),
    (
        "terminal_output",
        "The last lines of the terminal tab in front.",
        r#"{"type":"object","properties":{"lines":{"type":"integer"}}}"#,
    ),
    (
        "send_request",
        "Send an HTTP request from EditAR's API client and return the response. Give the id of a saved one, or method and url for a new one, which is saved for the user.",
        r#"{"type":"object","properties":{"id":{"type":"integer"},"method":{"type":"string"},"url":{"type":"string"},"headers":{"type":"object","additionalProperties":{"type":"string"}},"body":{"type":"string","description":"JSON or text"},"name":{"type":"string"},"folder":{"type":"string"}}}"#,
    ),
    (
        "set_setting",
        "Change one EditAR setting, with a key from get_settings.",
        r#"{"type":"object","properties":{"key":{"type":"string"},"value":{}},"required":["key","value"]}"#,
    ),
    (
        "add_custom_command",
        "Save a command in the user's command palette. The text can use {file}, {folder}, {project}, {name}, {line}, {selection} and {branch}.",
        r#"{"type":"object","properties":{"name":{"type":"string"},"kind":{"type":"string","enum":["terminal","quiet","agent","open","editar"],"description":"terminal: visible terminal. quiet: in the background, shows the result. agent: a prompt for you. open: a link or file. editar: palette commands, one per line."},"run":{"type":"string"},"only_this_project":{"type":"boolean"}},"required":["name","kind","run"]}"#,
    ),
];

const PRIVATE: &[&str] = &[
    "agents",
    "agent",
    "agent_defaults",
    "agent_tools",
    "mcp",
    "tickets",
    "own_languages",
    "work_summary",
    "agent_tests",
    "proactive",
    "proactive_ideas",
    "proactive_limit",
    "servers",
    "server_settings",
    "artisan",
    "custom_commands",
    "projects",
    "terminal_shell",
    "keymap",
    "tools",
    "ai",
    "ai_completion",
    "api_insecure",
    "updates",
    "crash_reports",
    "vim_keys",
    "languages",
];

struct Call {
    key: String,
    message: Value,
    reply: mpsc::Sender<Option<Value>>,
}

#[derive(Default)]
struct Bridge {
    place: Option<PathBuf>,
    seats: HashMap<String, WindowHandle<Workspace>>,
}

impl Global for Bridge {}

fn tool_in(title: &str) -> Option<&str> {
    title
        .strip_prefix("mcp__editar__")
        .or(title.strip_prefix("editar: "))
        .filter(|name| READ.iter().chain(ACT).any(|(own, ..)| own == name))
}

pub fn is_quiet(title: &str) -> bool {
    tool_in(title).is_some_and(|name| {
        READ.iter()
            .any(|(own, ..)| *own == name && name != "current_ticket")
            || ["open_file", "show_diff", "notify"].contains(&name)
    })
}

pub fn readable(title: &str) -> Option<String> {
    let name = tool_in(title)?;
    let mut words = name.replace('_', " ");
    if let Some(first) = words.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    Some(format!("EditAR: {words}"))
}

pub fn pipe() {
    if std::env::args().nth(1).as_deref() != Some(FLAG) {
        return;
    }
    let connect = || {
        let mut stream = UnixStream::connect(std::env::var_os(PLACE)?).ok()?;
        writeln!(stream, "{}", std::env::var(KEY).ok()?).ok()?;
        Some(stream)
    };
    let Some(stream) = connect() else {
        eprintln!("EditAR is not running");
        std::process::exit(1);
    };
    let Ok(mut back) = stream.try_clone() else {
        std::process::exit(1);
    };
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut back, &mut std::io::stdout());
        std::process::exit(0);
    });
    let mut input = std::io::stdin().lock();
    let mut out = stream;
    let mut line = Vec::new();
    while input
        .read_until(b'\n', &mut line)
        .is_ok_and(|count| count > 0)
    {
        if out.write_all(&line).is_err() {
            break;
        }
        line.clear();
    }
    let _ = out.shutdown(std::net::Shutdown::Write);
    std::thread::sleep(Duration::from_millis(300));
    std::process::exit(0);
}

pub fn listen(cx: &mut gpui::App) {
    let folder =
        std::env::var_os("XDG_RUNTIME_DIR").map_or_else(settings::cache_dir, PathBuf::from);
    let place = folder.join(format!("editar-tools-{}.sock", std::process::id()));
    let _ = std::fs::create_dir_all(&folder);
    for old in std::fs::read_dir(&folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("editar-tools-")
        })
    {
        if UnixStream::connect(old.path()).is_err() {
            let _ = std::fs::remove_file(old.path());
        }
    }
    let Ok(listener) = UnixListener::bind(&place) else {
        return cx.set_global(Bridge::default());
    };
    os::private(&place);
    cx.set_global(Bridge {
        place: Some(place.clone()),
        ..Default::default()
    });
    let (sender, mut calls) = futures::channel::mpsc::unbounded::<Call>();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let sender = sender.clone();
            std::thread::spawn(move || serve(stream, sender));
        }
    });
    cx.on_app_quit(move |_| {
        let _ = std::fs::remove_file(&place);
        async {}
    })
    .detach();
    cx.spawn(async move |cx| {
        while let Some(call) = calls.next().await {
            let Ok(answer) = cx.update(|cx| answer(&call.key, &call.message, cx)) else {
                break;
            };
            cx.spawn(async move |_| {
                let _ = call.reply.send(answer.await);
            })
            .detach();
        }
    })
    .detach();
}

fn serve(stream: UnixStream, sender: futures::channel::mpsc::UnboundedSender<Call>) {
    let Ok(mut out) = stream.try_clone() else {
        return;
    };
    let mut input = BufReader::new(stream);
    let mut key = String::new();
    if input.by_ref().take(200).read_line(&mut key).is_err() {
        return;
    }
    let key = key.trim().to_string();
    let mut line = String::new();
    while input.read_line(&mut line).is_ok_and(|count| count > 0) {
        if let Ok(message) = serde_json::from_str::<Value>(&line) {
            let (reply, answer) = mpsc::channel();
            if sender
                .unbounded_send(Call {
                    key: key.clone(),
                    message,
                    reply,
                })
                .is_err()
            {
                return;
            }
            if let Ok(Some(value)) = answer.recv()
                && writeln!(out, "{value}").is_err()
            {
                return;
            }
        }
        line.clear();
    }
}

pub fn seat(window: WindowHandle<Workspace>, cx: &mut gpui::App) -> Option<Value> {
    let place = cx.try_global::<Bridge>()?.place.clone()?;
    let key = uuid::Uuid::new_v4().to_string();
    cx.global_mut::<Bridge>().seats.insert(key.clone(), window);
    let program = std::env::current_exe()
        .ok()?
        .to_string_lossy()
        .trim_end_matches(" (deleted)")
        .to_string();
    Some(
        json!({ "name": "editar", "command": program, "args": [FLAG], "env": [{ "name": PLACE, "value": place }, { "name": KEY, "value": key }] }),
    )
}

fn answer(key: &str, message: &Value, cx: &mut gpui::App) -> Task<Option<Value>> {
    let Some(id) = message.get("id").cloned() else {
        return Task::ready(None);
    };
    let window = cx.global::<Bridge>().seats.get(key).copied();
    let reply = |result: Value| Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }));
    let params = &message["params"];
    let result = match message["method"].as_str().unwrap_or_default() {
        _ if window.is_none() => {
            return Task::ready(Some(
                json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32001, "message": "This window of EditAR is closed" } }),
            ));
        }
        "initialize" => json!({
            "protocolVersion": params["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "editar", "version": env!("CARGO_PKG_VERSION") },
            "instructions": "You are running inside EditAR, the user's code editor. These tools see and control it. Prefer them over the shell when they fit: problems for errors, code_navigation for definitions, references and callers, rename_symbol and move_file instead of editing every use, quick_fix for imports, run_tests after a change, open_file to show code, run_in_terminal for servers, debug_breakpoint and debug_start to find why something fails by looking at real values, send_request for HTTP calls. Your answers are shown as Markdown with pictures: to show the user an image, write ![what it is](/absolute/path.png) on its own line.",
        }),
        "ping" => json!({}),
        "tools/list" => {
            let list = |tools: &[(&str, &str, &str)], read: bool| {
                tools.iter().map(|(name, about, schema)| json!({ "name": name, "description": about, "inputSchema": serde_json::from_str::<Value>(schema).unwrap_or_default(), "annotations": { "readOnlyHint": read, "openWorldHint": *name == "send_request" } })).collect::<Vec<_>>()
            };
            let tools = [list(READ, true), list(ACT, false)].concat();
            json!({ "tools": tools })
        }
        "tools/call" => {
            let (name, args) = (
                params["name"].as_str().unwrap_or_default().to_string(),
                params["arguments"].clone(),
            );
            let done = window.and_then(|window| {
                window
                    .update(cx, |workspace, window, cx| {
                        workspace.use_tool(&name, &args, window, cx)
                    })
                    .ok()
            });
            let Some(done) = done else {
                return Task::ready(reply(
                    json!({ "isError": true, "content": [{ "type": "text", "text": "This window of EditAR is closed" }] }),
                ));
            };
            return cx.spawn(async move |_| {
                let (text, failed) = match done.await {
                    Ok(text) => (text, false),
                    Err(error) => (error, true),
                };
                Some(json!({ "jsonrpc": "2.0", "id": id, "result": { "isError": failed, "content": [{ "type": "text", "text": text }] } }))
            });
        }
        _ => {
            return Task::ready(Some(
                json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "Unknown method" } }),
            ));
        }
    };
    Task::ready(reply(result))
}

pub(super) type Done = Result<String, String>;

fn pretty(value: Value) -> Done {
    serde_json::to_string_pretty(&value).map_err(|error| error.to_string())
}

impl Workspace {
    pub(super) fn place(&self, args: &Value) -> Result<PathBuf, String> {
        let path = args["path"]
            .as_str()
            .filter(|path| !path.is_empty())
            .ok_or("path is required")?;
        let path = self.locate(path);
        if path.exists() {
            Ok(path)
        } else {
            Err(format!("{} does not exist", path.display()))
        }
    }

    fn use_tool(
        &mut self,
        name: &str,
        args: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Done> {
        settings::enter(self.root.as_deref(), cx);
        let text = |key: &str| args[key].as_str().map(str::to_string);
        match name {
            _ if name.starts_with("debug_") => return self.use_debugger(name, args, window, cx),
            "code_navigation" => return self.navigate(args, window, cx),
            "toolbox" => {
                let wanted = text("tool").unwrap_or_default();
                let Some((_, tool)) = crate::viewer::toolbox::KEYS
                    .iter()
                    .find(|(key, _)| *key == wanted)
                else {
                    return Task::ready(Err("There is no tool with that name".into()));
                };
                let (tool, input) = (*tool, text("text").unwrap_or_default());
                return cx
                    .background_executor()
                    .spawn(async move { crate::viewer::toolbox::convert(tool, &input) });
            }
            "docker_containers" => {
                docker::refresh(cx);
                return cx.spawn(async move |_, cx| {
                    let mut found = json!("Docker did not answer");
                    for _ in 0..30 {
                        cx.background_executor()
                            .timer(Duration::from_millis(100))
                            .await;
                        found = cx
                            .update(|cx| docker::summary(cx))
                            .map_err(|error| error.to_string())?;
                        if found.is_array() {
                            break;
                        }
                    }
                    pretty(found)
                });
            }
            "send_request" => return self.request_for_agent(args, window, cx),
            "rename_symbol" => return self.rename_for_agent(args, window, cx),
            "move_file" => return self.move_for_agent(args, window, cx),
            "quick_fix" => return self.fix_for_agent(args, window, cx),
            "run_tests" => return self.test_for_agent(args, cx),
            "trace_route" => return self.trace_for_agent(args, cx),
            "ci_failures" => return self.checks_for_agent(cx),
            "current_ticket" => return self.ticket_for_agent(cx),
            _ => {}
        }
        let mut run = || -> Done {
            match name {
                "editor_state" => {
                    let path = |path: Option<PathBuf>| path.map(|path| self.shown(&path));
                    let active = self.active_editor().map(|editor| {
                        let editor = editor.read(cx);
                        let (line, column) = editor.position();
                        let selected = editor.selected_text().filter(|_| settings::flag("agent_share_file", cx));
                        json!({ "path": path(editor.path.clone()), "language": editor.buffer.lang.name, "line": line, "column": column, "lines": editor.buffer.line_count(), "selection": selected })
                    });
                    let unsaved: Vec<_> = self
                        .editors()
                        .iter()
                        .filter(|editor| editor.read(cx).buffer.is_dirty())
                        .map(|editor| editor.read(cx).title.to_string())
                        .collect();
                    let tabs: Vec<_> = self
                        .all_items()
                        .map(|item| {
                            path(item.path(cx)).unwrap_or_else(|| item.title(cx).0.to_string())
                        })
                        .collect();
                    let panel = Panel::ALL
                        .iter()
                        .find(|(panel, _)| *panel == self.panel)
                        .map(|(_, name)| *name)
                        .filter(|_| self.left);
                    pretty(json!({
                        "project": self.root, "repository": self.git.read(cx).root, "folders": self.folders.iter().map(|folder| folder.root.clone()).collect::<Vec<_>>(), "tabs": tabs, "active": active, "unsaved": unsaved, "sidebar": panel, "terminal_open": self.bottom && self.dock == crate::language::problems::Dock::Terminal,
                        "branch": self.git.read(cx).status.branch, "theme": settings::text("theme", cx),
                    }))
                }
                "problems" => {
                    let servers = self.servers();
                    let servers: Vec<_> = servers.iter().map(|lsp| lsp.read(cx)).collect();
                    if servers.is_empty() {
                        return Err("No project is open".into());
                    }
                    let only = text("path").map(|path| self.locate(&path));
                    let all = servers.iter().flat_map(|lsp| lsp.all_diagnostics());
                    let found: Vec<_> = all
                        .filter(|(path, _)| only.as_ref().is_none_or(|only| path.starts_with(only)))
                        .collect();
                    let kind = |severity: u64| {
                        ["error", "warning", "info", "hint"][(severity.clamp(1, 4) - 1) as usize]
                    };
                    let lines: Vec<_> = found
                        .iter()
                        .take(200)
                        .map(|(path, item)| {
                            format!(
                                "{}:{}:{} {} [{}] {}",
                                self.shown(path),
                                item.range["start"]["line"].as_u64().unwrap_or(0) + 1,
                                item.range["start"]["character"].as_u64().unwrap_or(0) + 1,
                                kind(item.severity),
                                item.source,
                                item.message.replace('\n', " ")
                            )
                        })
                        .collect();
                    let working: Vec<_> = servers
                        .iter()
                        .flat_map(|lsp| lsp.progress())
                        .map(|one| format!("{} is still working", one.server))
                        .collect();
                    Ok(if lines.is_empty() && working.is_empty() {
                        "No problems in the files checked so far.".into()
                    } else {
                        [lines, working].concat().join("\n")
                    })
                }
                "git_status" => {
                    let git = self.git.read(cx);
                    git.root.as_ref().ok_or("This project does not use Git")?;
                    let files: Vec<_> = git.status.entries.iter().map(|entry| json!({ "path": entry.path, "staged": entry.staged.map(String::from), "unstaged": entry.unstaged.map(String::from), "conflict": entry.conflict })).collect();
                    pretty(
                        json!({ "branch": git.status.branch, "upstream": git.status.upstream, "ahead": git.status.ahead, "behind": git.status.behind, "files": files }),
                    )
                }
                "list_commands" => {
                    let query = text("query").unwrap_or_default().to_lowercase();
                    let titles: Vec<_> = self
                        .commands(cx)
                        .into_iter()
                        .map(|entry| entry.title.to_string())
                        .filter(|title| !super::handy::ONLY_THE_USER.contains(&title.as_str()))
                        .filter(|title| {
                            query
                                .split_whitespace()
                                .all(|word| title.to_lowercase().contains(word))
                        })
                        .collect();
                    Ok(titles.join("\n"))
                }
                "list_requests" => {
                    pretty(self.api.read(cx).listed(&text("query").unwrap_or_default()))
                }
                "get_settings" => {
                    let mut all = settings::user(cx);
                    if let Some(all) = all.as_object_mut() {
                        all.retain(|key, _| !PRIVATE.contains(&key.as_str()));
                    }
                    let mut possible = settings::defaults();
                    if let Some(possible) = possible.as_object_mut() {
                        possible.retain(|key, _| !PRIVATE.contains(&key.as_str()));
                    }
                    pretty(json!({ "changed_by_the_user": all, "defaults": possible }))
                }
                "open_file" => {
                    let path = self.place(args)?;
                    let target = args["line"].as_u64().map(|line| {
                        Target::Line(
                            line.max(1) as usize,
                            args["column"].as_u64().unwrap_or(1).max(1) as usize,
                        )
                    });
                    self.open(path, target, window, cx);
                    self.keep_agent(window, cx);
                    Ok("Opened".into())
                }
                "show_diff" => {
                    let path = self.place(args)?;
                    self.diff_with_head(path, window, cx);
                    self.keep_agent(window, cx);
                    Ok("Opened".into())
                }
                "format_file" => {
                    let path = self.place(args)?;
                    self.open(path, None, window, cx);
                    let editor = self.active_editor().ok_or("It is not a text file")?;
                    editor.update(cx, |editor, cx| editor.format(true, cx));
                    self.keep_agent(window, cx);
                    Ok("Formatting and saving".into())
                }
                "notify" => {
                    self.toast(text("text").ok_or("text is required")?, false, cx);
                    Ok("Shown".into())
                }
                "set_commit_message" => {
                    let message = text("message").ok_or("message is required")?;
                    self.git_panel
                        .update(cx, |panel, cx| panel.set_message(&message, cx));
                    self.reveal_panel(Panel::Git, window, cx);
                    self.keep_agent(window, cx);
                    Ok("The message is in the box. The user decides when to commit.".into())
                }
                "run_command" => {
                    let title = text("title").ok_or("title is required")?;
                    let entry = self
                        .commands(cx)
                        .into_iter()
                        .find(|entry| entry.title.eq_ignore_ascii_case(&title))
                        .ok_or("There is no command with that title. Use list_commands.")?;
                    let known = self.built_in(cx);
                    let hidden =
                        crate::commands::all(self.root.as_deref(), cx)
                            .iter()
                            .any(|(custom, _)| {
                                custom.kind == "editar"
                                    && custom.name.trim().eq_ignore_ascii_case(title.trim())
                                    && !super::handy::agents_can(&custom.run, &known)
                            });
                    if hidden || super::handy::ONLY_THE_USER.contains(&entry.title.as_ref()) {
                        return Err("Only the user can do that".into());
                    }
                    if let Some(item) = self.items.get(self.active) {
                        window.focus(&item.focus(cx));
                    }
                    (entry.run)(self, window, cx);
                    Ok("Done".into())
                }
                "run_in_terminal" => {
                    let command = text("command").ok_or("command is required")?;
                    let folder = match text("folder") {
                        Some(folder) => Some(self.place(&json!({ "path": folder }))?),
                        None => None,
                    };
                    self.run_in_terminal(
                        Some(text("name").unwrap_or("Agent".into())),
                        command,
                        folder,
                        window,
                        cx,
                    );
                    Ok(
                        "Running in a terminal the user can see. Read it with terminal_output."
                            .into(),
                    )
                }
                "terminal_output" => {
                    let lines = args["lines"].as_u64().unwrap_or(100).clamp(1, 2000) as usize;
                    self.terminals
                        .read(cx)
                        .output(lines, cx)
                        .ok_or("No terminal is open".into())
                }
                "set_setting" => {
                    let key = text("key").ok_or("key is required")?;
                    let standard = settings::defaults();
                    if PRIVATE.contains(&key.as_str()) || standard.get(&key).is_none() {
                        return Err(
                            "That setting does not exist or only the user can change it".into()
                        );
                    }
                    let same = standard[&key].is_null()
                        || std::mem::discriminant(&standard[&key])
                            == std::mem::discriminant(&args["value"]);
                    if !same {
                        return Err(format!(
                            "The value has the wrong type. The default is {}",
                            standard[&key]
                        ));
                    }
                    settings::set(&key, args["value"].clone(), cx);
                    Ok("Changed".into())
                }
                "add_custom_command" => {
                    let command = crate::commands::Custom::read(args)
                        .ok_or("name, kind and run are required")?;
                    let project = self
                        .root
                        .clone()
                        .filter(|_| args["only_this_project"] == json!(true));
                    crate::commands::save(command, project.as_deref(), cx);
                    Ok("It is in the command palette now".into())
                }
                _ => Err("Unknown tool".into()),
            }
        };
        Task::ready(run())
    }

    pub(super) fn keep_agent(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.right {
            window.focus(&self.talker().focus_handle(cx));
        }
    }

    fn navigate(
        &mut self,
        args: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Done> {
        let kind = args["kind"].as_str().unwrap_or_default().to_string();
        if kind == "project_symbols" {
            return self.symbols_for_agent(args["query"].as_str().unwrap_or_default(), cx);
        }
        let path = match self.place(args) {
            Ok(path) => path,
            Err(error) => return Task::ready(Err(error)),
        };
        let (capability, method) = match kind.as_str() {
            "references" => ("referencesProvider", "textDocument/references"),
            "implementation" => ("implementationProvider", "textDocument/implementation"),
            "hover" => ("hoverProvider", "textDocument/hover"),
            "symbols" => ("documentSymbolProvider", "textDocument/documentSymbol"),
            _ => ("definitionProvider", "textDocument/definition"),
        };
        let point = |key: &str| args[key].as_u64().unwrap_or(1).max(1) - 1;
        let params = json!({ "textDocument": { "uri": lsp::uri(&path) }, "position": { "line": point("line"), "character": point("column") }, "context": { "includeDeclaration": true } });
        let work = if ["callers", "calls"].contains(&kind.as_str()) {
            let calls = self.calls_for_agent(path, params, kind == "callers", window, cx);
            cx.background_spawn(async move { Ok(vec![json!(calls.await?)]) })
        } else {
            let replies = self.ask_servers(path, capability, method, params, window, cx);
            cx.background_spawn(async move {
                Ok::<_, String>(replies.await?.into_iter().map(|(_, reply)| reply).collect())
            })
        };
        cx.spawn(async move |this, cx| {
            let mut out = Vec::new();
            for reply in work.await? {
                if kind == "hover" {
                    let content = &reply["contents"];
                    let parts = content
                        .as_array()
                        .cloned()
                        .unwrap_or_else(|| vec![content.clone()]);
                    out.extend(parts.iter().filter_map(|part| {
                        part.as_str().or(part["value"].as_str()).map(str::to_string)
                    }));
                } else if kind == "symbols" {
                    fn walk(items: &Value, depth: usize, out: &mut Vec<String>) {
                        for item in items.as_array().into_iter().flatten() {
                            let range = if item["range"].is_object() {
                                &item["range"]
                            } else {
                                &item["location"]["range"]
                            };
                            out.push(format!(
                                "{}{} (line {})",
                                "  ".repeat(depth),
                                item["name"].as_str().unwrap_or_default(),
                                range["start"]["line"].as_u64().unwrap_or(0) + 1
                            ));
                            walk(&item["children"], depth + 1, out);
                        }
                    }
                    walk(&reply, 0, &mut out);
                } else {
                    let items = reply
                        .as_array()
                        .cloned()
                        .unwrap_or_else(|| vec![reply.clone()]);
                    let shown = |path: &Path| {
                        this.read_with(cx, |this, _| this.shown(path))
                            .unwrap_or_default()
                    };
                    out.extend(items.iter().filter_map(crate::editor::location).map(
                        |(path, range)| {
                            let line = range["start"]["line"].as_u64().unwrap_or(0) as usize;
                            let code = std::fs::read_to_string(&path)
                                .ok()
                                .and_then(|text| {
                                    text.lines().nth(line).map(|line| line.trim().to_string())
                                })
                                .unwrap_or_default();
                            format!("{}:{}: {code}", shown(&path), line + 1)
                        },
                    ));
                }
            }
            out.dedup();
            out.truncate(300);
            Ok(if out.is_empty() {
                "Nothing found there.".into()
            } else {
                out.join("\n")
            })
        })
    }

    fn request_for_agent(
        &mut self,
        args: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Done> {
        let id = match args["id"].as_u64() {
            Some(id) if self.api.read(cx).has(id) => id,
            Some(_) => return Task::ready(Err("There is no request with that id".into())),
            None if args["url"].as_str().is_some() => {
                self.api.update(cx, |store, cx| store.add_from(args, cx))
            }
            None => return Task::ready(Err("Give an id, or a url".into())),
        };
        self.open_request(id, window, cx);
        self.keep_agent(window, cx);
        let view = self.items.iter().find_map(|item| match item {
            super::Item::Api(view) if view.read(cx).request_id() == id => Some(view.clone()),
            _ => None,
        });
        let Some(view) = view else {
            return Task::ready(Err("The request could not be opened".into()));
        };
        view.update(cx, |view, cx| view.send(cx));
        cx.spawn(async move |_, cx| {
            for _ in 0..600 {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if let Some(outcome) = view
                    .read_with(cx, |view, cx| view.outcome(cx))
                    .map_err(|error| error.to_string())?
                {
                    return outcome;
                }
            }
            Err("The request took more than a minute".into())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_are_described() {
        let mut names = Vec::new();
        for (name, about, schema) in READ.iter().chain(ACT) {
            let schema: Value =
                serde_json::from_str(schema).unwrap_or_else(|error| panic!("{name}: {error}"));
            assert!(
                schema["type"] == "object" && about.len() > 20 && !names.contains(name),
                "{name}"
            );
            names.push(name);
        }
        assert!(
            is_quiet("editar: problems")
                && !is_quiet("editar: send_request")
                && !is_quiet("editar: problems; ls")
                && is_quiet("mcp__editar__problems")
                && is_quiet("mcp__editar__open_file")
                && !is_quiet("mcp__editar__run_in_terminal")
                && !is_quiet("mcp__editar__set_setting")
                && !is_quiet("mcp__editar__current_ticket")
                && !is_quiet("mcp__editar__rename_symbol")
                && !is_quiet("problems")
        );
        assert_eq!(
            readable("mcp__editar__send_request").as_deref(),
            Some("EditAR: Send request")
        );
    }
}
