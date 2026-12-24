use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use gpui::{AppContext, Context, Task, Window};
use serde_json::{Value, json};

use super::{Item, Workspace, bridge::Done, history};
use crate::{
    editor::{buffer::Buffer, location, syntax::Lang},
    git::{self, pulls::checks},
    language::{
        extras,
        lsp::{self, Lsp, from_uri},
        rpc::Rpc,
    },
    search, settings,
    tickets::Account,
    trace::{Code, What},
};

const LARGE: usize = 1_000_000;
const BUSY: &str = "The language server is still reading the project, so the result could be incomplete. Try again in a moment.";
const NO_SERVER: &str = "No language server for this file offers that.";

pub(super) type Replies = Vec<(lsp::Provider, Value)>;

pub(super) fn files_of(edit: &Value) -> Vec<(PathBuf, Vec<Value>)> {
    let mut files: Vec<(PathBuf, Vec<Value>)> = Vec::new();
    for (uri, edits) in edit["changes"].as_object().into_iter().flatten() {
        files.extend(from_uri(uri).zip(edits.as_array().cloned()));
    }
    for change in edit["documentChanges"].as_array().into_iter().flatten() {
        let path = change["textDocument"]["uri"].as_str().and_then(from_uri);
        files.extend(path.zip(change["edits"].as_array().cloned()));
    }
    files.retain(|(_, edits)| !edits.is_empty());
    for (path, _) in &mut files {
        *path = crate::os::real(path).unwrap_or(std::mem::take(path));
    }
    files
}

fn patched(text: &str, path: &Path, edits: &[Value]) -> String {
    let mut buffer = Buffer::new(text, Lang::for_path(path));
    let edits = edits.iter().filter_map(|edit| {
        Some((
            buffer.lsp_range(&edit["range"]),
            edit["newText"].as_str()?.replace("\r\n", "\n"),
        ))
    });
    let edits = edits.collect();
    buffer.edit(edits, None, false);
    buffer.disk_text()
}

fn lost(error: impl ToString) -> String {
    error.to_string()
}

fn is_busy(lsp: &Lsp) -> bool {
    !lsp.progress().is_empty()
}

impl Workspace {
    fn servers_of(&self, path: &Path) -> Result<gpui::Entity<Lsp>, String> {
        self.owner_of(path)
            .map(|folder| folder.lsp.clone())
            .or(self.lsp.clone())
            .ok_or("No project is open".into())
    }

    pub(super) fn ask_servers(
        &mut self,
        path: PathBuf,
        capability: &'static str,
        method: &'static str,
        params: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Result<Replies, String>> {
        if self.editor_for(&path, cx).is_none() {
            self.open(path.clone(), None, window, cx);
            self.keep_agent(window, cx);
        }
        let lsp = match self.servers_of(&path) {
            Ok(lsp) => lsp,
            Err(error) => return Task::ready(Err(error)),
        };
        cx.spawn(async move |_, cx| {
            let pause = cx.background_executor().clone();
            let mut again = true;
            loop {
                let mut tries = 0;
                let requests = loop {
                    let requests = cx
                        .update(|cx| {
                            lsp::request(&path, &lsp, capability, method, params.clone(), cx)
                        })
                        .map_err(lost)?;
                    if !requests.is_empty() || tries >= 40 {
                        break requests;
                    }
                    tries += 1;
                    pause.timer(Duration::from_millis(250)).await;
                };
                let (mut out, mut issue) = (Vec::new(), NO_SERVER.to_string());
                for (provider, reply) in requests {
                    match reply.await {
                        Ok(reply) => out.push((provider, reply)),
                        Err(error) => issue = error,
                    }
                }
                let busy = |cx: &mut gpui::AsyncApp| lsp.read_with(cx, |lsp, _| is_busy(lsp));
                if !again || out.is_empty() || tries == 0 && !busy(cx).map_err(lost)? {
                    return if out.is_empty() { Err(issue) } else { Ok(out) };
                }
                again = false;
                pause.timer(Duration::from_millis(750)).await;
                for _ in 0..80 {
                    if !busy(cx).map_err(lost)? {
                        break;
                    }
                    pause.timer(Duration::from_millis(250)).await;
                }
            }
        })
    }

    pub(super) fn apply_saved(&mut self, edit: &Value, cx: &mut Context<Self>) -> Done {
        let files = files_of(edit);
        if files.is_empty() {
            return Err("There is nothing to change there.".into());
        }
        if let Some((path, _)) = files.iter().find(|(path, _)| self.owner_of(path).is_none()) {
            return Err(format!(
                "Nothing was changed: it would edit {}, outside the project.",
                path.display()
            ));
        }
        let mut out = Vec::new();
        for (path, edits) in files {
            let shown = self.shown(&path);
            let note = match self.editor_for(&path, cx) {
                Some(editor) => editor.update(cx, |editor, cx| {
                    let dirty = editor.buffer.is_dirty();
                    editor.apply_edits(&edits, cx);
                    if !dirty {
                        editor.write(cx);
                    }
                    if editor.buffer.is_dirty() {
                        " (NOT saved: the user had unsaved changes there, the file on disk is still the old one)"
                    } else {
                        ""
                    }
                }),
                None => match std::fs::read_to_string(&path) {
                    Ok(old) => {
                        let new = patched(&old, &path, &edits);
                        match std::fs::write(&path, &new) {
                            Ok(()) => {
                                history::keep(&path, Some(old), new, cx);
                                ""
                            }
                            Err(_) => " (could NOT be written)",
                        }
                    }
                    Err(_) => " (could NOT be read)",
                },
            };
            out.push(format!("{shown}: {} edits{note}", edits.len()));
        }
        self.refresh_files(cx);
        Ok(out.join("\n"))
    }

    pub(super) fn rename_for_agent(
        &mut self,
        args: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Done> {
        let path = match self.place(args) {
            Ok(path) => path,
            Err(error) => return Task::ready(Err(error)),
        };
        let Some(name) = args["new_name"].as_str().filter(|name| !name.is_empty()) else {
            return Task::ready(Err("new_name is required".into()));
        };
        let point = |key: &str| args[key].as_u64().unwrap_or(1).max(1) - 1;
        let params = json!({ "textDocument": { "uri": lsp::uri(&path) }, "position": { "line": point("line"), "character": point("column") }, "newName": name });
        let lsp = self.servers_of(&path);
        let work = self.ask_servers(
            path,
            "renameProvider",
            "textDocument/rename",
            params,
            window,
            cx,
        );
        cx.spawn(async move |this, cx| {
            let replies = work.await?;
            this.update(cx, |this, cx| {
                if is_busy(lsp?.read(cx)) {
                    return Err(BUSY.into());
                }
                let edit = replies
                    .into_iter()
                    .map(|(_, edit)| edit)
                    .find(|edit| !files_of(edit).is_empty())
                    .ok_or("There is no symbol to rename at that line and column.")?;
                this.apply_saved(&edit, cx)
            })
            .map_err(|error| error.to_string())?
        })
    }

    pub(super) fn fix_for_agent(
        &mut self,
        args: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Done> {
        let path = match self.place(args) {
            Ok(path) => path,
            Err(error) => return Task::ready(Err(error)),
        };
        let lsp = match self.servers_of(&path) {
            Ok(lsp) => lsp,
            Err(error) => return Task::ready(Err(error)),
        };
        let line = args["line"].as_u64().map(|line| line.max(1) - 1);
        let text = self
            .text_of(&path, cx)
            .or_else(|| std::fs::read_to_string(&path).ok())
            .unwrap_or_default();
        let last = text.split('\n').count() as u64 - 1;
        let width = |line: u64| {
            let line = text.split('\n').nth(line as usize).unwrap_or_default();
            line.trim_end_matches('\r').encode_utf16().count()
        };
        let (from, to) = line.map_or((0, last), |line| (line.min(last), line.min(last)));
        let problems: Vec<_> = lsp
            .read(cx)
            .diagnostics(&path)
            .into_iter()
            .filter(|item| {
                item.range["start"]["line"].as_u64().unwrap_or(0) <= to
                    && item.range["end"]["line"].as_u64().unwrap_or(0) >= from
            })
            .map(|item| item.raw)
            .collect();
        let mut params = json!({
            "textDocument": { "uri": lsp::uri(&path) },
            "range": { "start": { "line": from, "character": 0 }, "end": { "line": to, "character": width(to) } },
            "context": { "diagnostics": problems, "triggerKind": 1 },
        });
        if line.is_none() {
            params["context"]["only"] = json!(["source"]);
        }
        let wanted = args["title"].as_str().map(str::to_string);
        let work = self.ask_servers(
            path,
            "codeActionProvider",
            "textDocument/codeAction",
            params,
            window,
            cx,
        );
        cx.spawn(async move |this, cx| {
            let mut found = work.await?.into_iter().flat_map(|((_, rpc), reply)| {
                let items = reply.as_array().cloned().unwrap_or_default();
                items.into_iter().map(move |item| (item, rpc.clone()))
            });
            let title = |item: &Value| item["title"].as_str().unwrap_or_default().to_string();
            let Some(wanted) = wanted else {
                let titles: Vec<_> = found
                    .filter(|(item, _)| item["disabled"].is_null())
                    .map(|(item, _)| title(&item))
                    .collect();
                return Ok(if titles.is_empty() {
                    "There are no fixes there.".into()
                } else {
                    titles.join("\n")
                });
            };
            let (action, rpc) = found
                .find(|(item, _)| title(item) == wanted)
                .ok_or("There is no fix with that title. Call it without title to see them.")?;
            Self::act_for_agent(action, rpc, this, cx).await
        })
    }

    async fn act_for_agent(
        action: Value,
        rpc: Rpc,
        this: gpui::WeakEntity<Self>,
        cx: &mut gpui::AsyncApp,
    ) -> Done {
        let action = if action["edit"].is_null() && action["command"].is_null() {
            rpc.request("codeAction/resolve", action.clone())
                .await
                .unwrap_or(action)
        } else {
            action
        };
        let mut out = Vec::new();
        if action["edit"].is_object() {
            let done = this.update(cx, |this, cx| this.apply_saved(&action["edit"], cx));
            out.push(done.map_err(|error| error.to_string())??);
        }
        let command = if action["command"].is_string() {
            &action
        } else {
            &action["command"]
        };
        if command["command"].is_string() {
            this.update(cx, |this, _| this.helped = Some(Vec::new()))
                .map_err(|error| error.to_string())?;
            let params =
                json!({ "command": command["command"], "arguments": command["arguments"] });
            let reply = rpc.request("workspace/executeCommand", params).await;
            cx.background_executor()
                .timer(Duration::from_millis(400))
                .await;
            let helped = this.update(cx, |this, _| this.helped.take());
            reply?;
            out.extend(helped.ok().flatten().unwrap_or_default());
        }
        Ok(if out.is_empty() {
            "Done, no file was changed.".into()
        } else {
            out.join("\n")
        })
    }

    pub(super) fn calls_for_agent(
        &mut self,
        path: PathBuf,
        params: Value,
        incoming: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Result<Vec<Value>, String>> {
        let work = self.ask_servers(
            path,
            "callHierarchyProvider",
            "textDocument/prepareCallHierarchy",
            params,
            window,
            cx,
        );
        cx.background_spawn(async move {
            let mut out = Vec::new();
            for ((_, rpc), items) in work.await? {
                for item in items.as_array().into_iter().flatten() {
                    let method = if incoming {
                        "callHierarchy/incomingCalls"
                    } else {
                        "callHierarchy/outgoingCalls"
                    };
                    let calls = rpc.request(method, json!({ "item": item })).await?;
                    out.extend(extras::places(&calls, incoming));
                }
            }
            Ok(out)
        })
    }

    pub(super) fn symbols_for_agent(&self, query: &str, cx: &mut Context<Self>) -> Task<Done> {
        let asked: Vec<_> = self
            .folders
            .iter()
            .flat_map(|folder| folder.lsp.read(cx).symbol_sources())
            .map(|rpc| rpc.request("workspace/symbol", json!({ "query": query })))
            .collect();
        if asked.is_empty() {
            return Task::ready(Err(
                "No language server is running yet. Open a file of that language first.".into(),
            ));
        }
        cx.spawn(async move |this, cx| {
            let mut out = Vec::new();
            for reply in asked {
                for item in reply.await?.as_array().into_iter().flatten() {
                    let Some((path, range)) = location(&item["location"]) else {
                        continue;
                    };
                    let shown = this
                        .read_with(cx, |this, _| this.shown(&path))
                        .map_err(|error| error.to_string())?;
                    out.push(format!(
                        "{shown}:{}: {} {}",
                        range["start"]["line"].as_u64().unwrap_or(0) + 1,
                        item["name"].as_str().unwrap_or_default(),
                        item["containerName"].as_str().unwrap_or_default()
                    ));
                }
            }
            out.truncate(200);
            Ok(if out.is_empty() {
                "No symbol with that name.".into()
            } else {
                out.join("\n")
            })
        })
    }

    pub(super) fn test_for_agent(&mut self, args: &Value, cx: &mut Context<Self>) -> Task<Done> {
        let scope = args["scope"].as_str().unwrap_or("all").to_string();
        let path = if ["file", "using", "test"].contains(&scope.as_str()) {
            match self.place(args) {
                Ok(path) => path,
                Err(error) => return Task::ready(Err(error)),
            }
        } else {
            PathBuf::new()
        };
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let name = args["name"].as_str().unwrap_or_default().to_string();
        let tests = self.tests.clone();
        if scope != "result" {
            let begun = tests.update(cx, |tests, cx| {
                tests.run_for_agent(&scope, path, &text, &name, cx)
            });
            if let Err(error) = begun {
                return Task::ready(Err(error));
            }
        }
        cx.spawn(async move |_, cx| {
            for _ in 0..360 {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let report = tests
                    .read_with(cx, |tests, _| tests.report())
                    .map_err(|error| error.to_string())?;
                if let Some(report) = report {
                    return report;
                }
            }
            Ok(
                "The tests are still running. Call run_tests with scope “result” to wait for them."
                    .into(),
            )
        })
    }

    pub(super) fn trace_for_agent(&self, args: &Value, cx: &mut Context<Self>) -> Task<Done> {
        let Some(root) = self.root.clone() else {
            return Task::ready(Err("No project is open".into()));
        };
        let hidden = search::excluded(&root, &settings::of(&root, "exclude", cx));
        let wanted = |key: &str| args[key].as_str().map(str::to_string);
        let (method, url) = (wanted("method").unwrap_or("GET".into()), wanted("url"));
        git::query(cx, move || {
            let code = Arc::new(Code::read(&root, hidden));
            let shown = |path: &Path| {
                crate::os::slashed(path.strip_prefix(&root).unwrap_or(path)).to_string()
            };
            let Some(url) = url else {
                let routes = code.routes.iter().map(|route| {
                    let (path, line) = code.place(route);
                    format!("{} {} ({}:{line})", route.method, route.path, shown(&path))
                });
                let routes: Vec<_> = routes.take(500).collect();
                return if routes.is_empty() {
                    Err("No routes found in this project.".into())
                } else {
                    Ok(routes.join("\n"))
                };
            };
            let route = code
                .find(&method.to_uppercase(), &url)
                .ok_or("No route fits that. Call it without url to see them all.")?;
            let (path, line) = code.place(route);
            let mut out = vec![format!(
                "{} {} ({}:{line})",
                route.method,
                route.path,
                shown(&path)
            )];
            out.extend(code.trace(route).iter().map(|step| {
                let what = match &step.what {
                    What::Function(name) => name.clone(),
                    What::Table(name, true) => format!("WRITES table {name}"),
                    What::Table(name, false) => format!("READS table {name}"),
                };
                let space = "  ".repeat(step.depth + 1);
                format!("{space}{what} ({}:{})", shown(&step.path), step.line)
            }));
            Ok(out.join("\n"))
        })
    }

    pub(super) fn checks_for_agent(&self, cx: &mut Context<Self>) -> Task<Done> {
        let git = self.git.read(cx);
        let (Some(root), Some(web)) = (git.root.clone(), git.web.clone()) else {
            return Task::ready(Err("This project has no repository on GitHub".into()));
        };
        git::query(cx, move || checks::failed(&web, &root))
    }

    pub(super) fn ticket_for_agent(&self, cx: &mut Context<Self>) -> Task<Done> {
        let git = self.git.read(cx);
        let (branch, web) = (git.status.branch.clone(), git.web.clone());
        let open: Vec<_> = self
            .all_items()
            .filter_map(|item| match item {
                Item::Ticket(view) => Some(view.read(cx).ticket.clone()),
                _ => None,
            })
            .collect();
        let known = self.tickets.read(cx).known(cx);
        let ticket = open
            .iter()
            .chain(&known)
            .find(|ticket| ticket.source.names_branch(&ticket.key, &branch))
            .or(open.first().filter(|_| open.len() == 1))
            .cloned();
        let Some(ticket) = ticket else {
            return Task::ready(Err("No ticket goes with this branch and none is open. Ask the user to open it in the tickets panel.".into()));
        };
        let account = Account::load(ticket.source, web, cx);
        cx.spawn(async move |_, cx| {
            let account = account
                .await
                .ok_or("That service is not connected any more.")?;
            let work = cx.update(|cx| git::query(cx, move || account.find(&ticket.id)));
            let found = work.map_err(|error| error.to_string())?.await?;
            Ok(found.brief(&[]))
        })
    }

    pub fn move_path(
        &mut self,
        from: PathBuf,
        to: PathBuf,
        saved: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Done> {
        if to.exists() {
            return Task::ready(Err(format!("{} already exists", to.display())));
        }
        if to.starts_with(&from) {
            return Task::ready(Err("A folder cannot go inside itself".into()));
        }
        if self.owner_of(&to).is_none() {
            return Task::ready(Err("The new place is outside the project".into()));
        }
        let lsp = self.servers_of(&from);
        let moved = json!({ "files": [{ "oldUri": lsp::uri(&from), "newUri": lsp::uri(&to) }] });
        let (lang, folder) = (Lang::for_path(&from), from.is_dir());
        let text = std::fs::read_to_string(&from).unwrap_or_default();
        cx.spawn_in(window, async move |this, cx| {
            let lsp = lsp?;
            let woken = !folder
                && text.len() < LARGE
                && lsp
                    .update(cx, |lsp, cx| lsp.wake(&from, lang, &text, cx))
                    .map_err(lost)?;
            for _ in 0..40 {
                let waiting = lsp
                    .read_with(cx, |lsp, _| woken && lsp.is_starting(lang.id))
                    .map_err(lost)?;
                if !waiting {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
            }
            let asked: Vec<_> = lsp
                .read_with(cx, |lsp, _| lsp.movers("willRename", &from))
                .map_err(lost)?
                .into_iter()
                .map(|rpc| rpc.request("workspace/willRenameFiles", moved.clone()))
                .collect();
            let limit = cx.background_executor().timer(Duration::from_secs(15));
            let replies = futures::future::join_all(asked);
            let replies = match futures::future::select(Box::pin(replies), limit).await {
                futures::future::Either::Left((replies, _)) => replies,
                _ => Vec::new(),
            };
            this.update_in(cx, |this, window, cx| {
                let edits: Vec<_> = replies
                    .into_iter()
                    .flatten()
                    .filter(|edit| !files_of(edit).is_empty())
                    .collect();
                if to.exists() {
                    return Err(format!("{} already exists", to.display()));
                }
                let mut out = Vec::new();
                for edit in &edits {
                    if saved {
                        out.push(this.apply_saved(edit, cx)?);
                    } else {
                        this.apply_edit(edit, window, cx);
                    }
                }
                if woken {
                    lsp.update(cx, |lsp, _| lsp.close(&from));
                }
                if let Some(parent) = to.parent() {
                    std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
                }
                std::fs::rename(&from, &to).map_err(|error| error.to_string())?;
                this.renamed(&from, &to, cx);
                for rpc in lsp.read(cx).movers("didRename", &to) {
                    rpc.notify("workspace/didRenameFiles", moved.clone());
                }
                Ok(if out.is_empty() {
                    "Moved. No imports had to change, or no language server for this file updates them: check the uses.".into()
                } else {
                    format!("Moved, and the files that use it were updated:\n{}", out.join("\n"))
                })
            })
            .map_err(lost)?
        })
    }

    pub(super) fn move_for_agent(
        &mut self,
        args: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Done> {
        let from = match self.place(args) {
            Ok(path) => path,
            Err(error) => return Task::ready(Err(error)),
        };
        let Some(to) = args["to"].as_str().filter(|to| !to.is_empty()) else {
            return Task::ready(Err("to is required".into()));
        };
        let to = self.locate(to);
        let plain = |path: &Path| {
            path.components()
                .all(|part| !matches!(part, std::path::Component::ParentDir))
        };
        if !plain(&to) || self.owner_of(&from).is_none() {
            return Task::ready(Err("Both places have to be inside the project".into()));
        }
        self.move_path(from, to, true, window, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_files_that_are_not_open() {
        let edit = |line: u64, from: u64, to: u64, text: &str| json!({ "range": { "start": { "line": line, "character": from }, "end": { "line": line, "character": to } }, "newText": text });
        let edits = [edit(1, 4, 7, "total"), edit(0, 3, 6, "total")];
        assert_eq!(
            patched("añ sum\r\nx = sum\r\n", Path::new("a.py"), &edits),
            "añ total\r\nx = total\r\n"
        );
    }

    #[test]
    fn reads_both_shapes_of_edits() {
        let one =
            json!({ "changes": { "file:///nowhere/a.rs": [{}], "file:///nowhere/b.rs": [] } });
        let other = json!({ "documentChanges": [{ "textDocument": { "uri": "file:///nowhere/a.rs" }, "edits": [{}] }, { "kind": "rename" }] });
        assert_eq!(files_of(&one).len(), 1);
        assert_eq!(files_of(&other).len(), 1);
    }
}
