use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use gpui::{Context, Window};
use serde_json::{Value, json};
use ui::prelude::*;

use crate::{
    editor::location,
    editor::syntax::Lang,
    language::lsp::{self, SERVERS},
    language::store,
    language::tools::TOOLS,
    palette::Item as Entry,
    workspace::{Target, Workspace},
};

enum After {
    Nothing(&'static str),
    Go,
    Show,
    Browse,
}

const RUST: [(&str, &str, IconName, &str, After); 8] = [
    (
        "Run the check now",
        "rust-analyzer/runFlycheck",
        IconName::CheckCircle,
        "project",
        After::Nothing("Checking the project"),
    ),
    (
        "Clear the check results",
        "rust-analyzer/clearFlycheck",
        IconName::Close,
        "project",
        After::Nothing("Cleared"),
    ),
    (
        "Reload the workspace",
        "rust-analyzer/reloadWorkspace",
        IconName::Refresh,
        "none",
        After::Nothing("Workspace reloaded"),
    ),
    (
        "Rebuild proc macros and build scripts",
        "rust-analyzer/rebuildProcMacros",
        IconName::Wrench,
        "none",
        After::Nothing("Rebuilt"),
    ),
    (
        "Expand the macro here",
        "rust-analyzer/expandMacro",
        IconName::Code,
        "here",
        After::Show,
    ),
    (
        "Go to the parent module",
        "experimental/parentModule",
        IconName::ArrowUp,
        "here",
        After::Go,
    ),
    (
        "Open Cargo.toml",
        "experimental/openCargoToml",
        IconName::FileText,
        "file",
        After::Go,
    ),
    (
        "Open the docs of this symbol",
        "experimental/externalDocs",
        IconName::ExternalLink,
        "here",
        After::Browse,
    ),
];

fn kind_title(kind: &str) -> Option<String> {
    let parts: Vec<&str> = kind.strip_prefix("source.")?.split('.').collect();
    let known = match parts[0] {
        "organizeImports" => "Organize imports",
        "sortImports" => "Sort imports",
        "fixAll" => "Fix everything it can",
        "removeUnused" => "Remove unused code",
        "removeUnusedImports" => "Remove unused imports",
        "addMissingImports" => "Add missing imports",
        other => {
            let words = other.chars().fold(String::new(), |mut out, c| {
                if c.is_uppercase() {
                    out.push(' ');
                }
                out.extend(c.to_lowercase());
                out
            });
            return Some(
                words
                    .chars()
                    .take(1)
                    .flat_map(char::to_uppercase)
                    .chain(words.chars().skip(1))
                    .collect(),
            );
        }
    };
    Some(known.into())
}

pub fn present<'a>(files: impl Iterator<Item = &'a String>) -> HashSet<&'static str> {
    let ends: HashSet<&str> = files
        .map(|file| file.rsplit('/').next().unwrap_or(file))
        .map(|name| {
            name.trim_start_matches('.').find('.').map_or(name, |at| {
                &name[at + name.len() - name.trim_start_matches('.').len()..]
            })
        })
        .collect();
    ends.into_iter()
        .map(|end| Lang::for_path(format!("a{end}").as_ref()).id)
        .collect()
}

impl Workspace {
    pub fn server_entries(&self, cx: &App) -> Vec<Entry> {
        let (Some(root), Some(view)) = (self.root.as_deref(), self.lsp.as_ref()) else {
            return Vec::new();
        };
        let lsp = view.read(cx);
        let path = self.active_path(cx);
        let editor = self.active_editor();
        let language = editor.as_ref().map(|editor| editor.read(cx).buffer.lang.id);
        let mut inside = self.file_kinds();
        inside.extend(language);
        let mut out = Vec::new();
        if let Some(path) = &path {
            let mut seen = HashSet::new();
            for (server, kind) in lsp.source_kinds(path) {
                let Some(title) = kind_title(&kind)
                    .map(|title| format!("{server}: {title}"))
                    .filter(|title| seen.insert(title.clone()))
                else {
                    continue;
                };
                let path = path.clone();
                out.push(Entry::new(
                    IconName::Wand,
                    title,
                    "This file",
                    move |this, window, cx| this.source_action(&server, &kind, &path, window, cx),
                ));
            }
        }
        for (name, ready) in lsp.running() {
            if name.as_ref() == "rust-analyzer" && ready {
                for (ix, (title, _, icon, scope, _)) in RUST.iter().enumerate() {
                    if language == Some("rust") || ["project", "none"].contains(scope) {
                        out.push(Entry::new(
                            *icon,
                            format!("rust-analyzer: {title}"),
                            "",
                            move |this, window, cx| this.ask_rust(ix, window, cx),
                        ));
                    }
                }
            }
            let again = name.clone();
            out.push(Entry::new(
                IconName::RotateCcw,
                format!("{name}: Restart"),
                "",
                move |this, _, cx| {
                    if let Some(lsp) = &this.lsp {
                        lsp.update(cx, |lsp, cx| lsp.restart_one(&again, cx));
                    }
                },
            ));
        }
        let known = SERVERS
            .iter()
            .filter(|def| def.is_installed() && def.languages.iter().any(|id| inside.contains(id)))
            .map(|def| (def.name.to_string(), def.registry.to_string()));
        let extras = store::extras()
            .into_iter()
            .filter(|(_, languages)| languages.iter().any(|id| inside.contains(id.as_str())))
            .map(|(name, _)| (name.clone(), name));
        for (title, name) in known.chain(extras) {
            out.push(Entry::new(
                IconName::Settings,
                format!("{title}: Open its options"),
                "",
                move |this, window, cx| this.configure_server(name.clone(), window, cx),
            ));
        }
        for tool in TOOLS
            .iter()
            .filter(|tool| tool.languages.iter().any(|id| inside.contains(id)))
        {
            let title = tool.title;
            if !tool.is_ready(Some(root)) {
                out.push(Entry::new(
                    IconName::Download,
                    format!("{title}: Install"),
                    "",
                    move |this, window, cx| this.show_tools(tool.lint, window, cx),
                ));
                continue;
            }
            let fits = language.is_some_and(|id| tool.languages.contains(&id));
            if let Some(path) = path.clone().filter(|_| fits) {
                if tool.lint {
                    out.push(Entry::new(
                        IconName::CheckCircle,
                        format!("{title}: Check this file"),
                        "This file",
                        move |this, window, cx| {
                            if let Some(lsp) = &this.lsp {
                                lsp.update(cx, |lsp, cx| lsp.check_with(tool, &path, cx));
                            }
                            this.show_problems(window, cx);
                        },
                    ));
                } else {
                    out.push(Entry::new(
                        IconName::Wand,
                        format!("{title}: Format this file"),
                        "This file",
                        move |this, _, cx| {
                            if let Some(editor) = this.active_editor() {
                                editor.update(cx, |editor, cx| {
                                    editor.format_by(Some(tool.name.into()), false, cx)
                                });
                            }
                        },
                    ));
                }
            }
            for (label, command) in tool.project_commands(root, cx) {
                let root = root.to_path_buf();
                out.push(Entry::new(
                    IconName::Terminal,
                    format!("{title}: {label}"),
                    "In the terminal",
                    move |this, window, cx| {
                        this.run_in_terminal(
                            Some(title.into()),
                            command.clone(),
                            Some(root.clone()),
                            window,
                            cx,
                        )
                    },
                ));
            }
            if let Some(file) = tool.config(root) {
                let file = root.join(file);
                out.push(Entry::new(
                    IconName::FileText,
                    format!("{title}: Open its configuration"),
                    "",
                    move |this, window, cx| this.open(file.clone(), None, window, cx),
                ));
            }
            if !tool.flags.is_empty() {
                out.push(Entry::new(
                    IconName::Settings,
                    format!("{title}: Open its options"),
                    "",
                    move |this, window, cx| this.configure_server(tool.name.into(), window, cx),
                ));
            }
        }
        out
    }

    fn source_action(
        &mut self,
        server: &str,
        kind: &str,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(lsp), Some(editor)) = (self.lsp.clone(), self.editor_for(path, cx)) else {
            return;
        };
        let Some(rpc) = lsp.read(cx).rpc(server) else {
            return;
        };
        let problems: Vec<Value> = lsp
            .read(cx)
            .diagnostics(path)
            .into_iter()
            .map(|item| item.raw)
            .collect();
        let buffer = &editor.read(cx).buffer;
        let range = json!({ "start": { "line": 0, "character": 0 }, "end": buffer.lsp_position(buffer.len()) });
        let params = json!({ "textDocument": { "uri": lsp::uri(path) }, "range": range, "context": { "diagnostics": problems, "only": [kind], "triggerKind": 1 } });
        let (reply, kind) = (
            rpc.request("textDocument/codeAction", params),
            kind.to_string(),
        );
        cx.spawn_in(window, async move |this, cx| {
            let reply = reply.await;
            this.update_in(cx, |this, window, cx| {
                let found = match &reply {
                    Ok(reply) => reply
                        .as_array()
                        .into_iter()
                        .flatten()
                        .find(|item| {
                            item["kind"]
                                .as_str()
                                .is_some_and(|one| one.starts_with(&kind))
                        })
                        .cloned(),
                    Err(error) => return this.toast(error.clone(), true, cx),
                };
                match found {
                    Some(action) => this.run_code_action(action, rpc, window, cx),
                    None => this.toast("Nothing to change here", false, cx),
                }
            })
            .ok();
        })
        .detach();
    }

    fn ask_rust(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (_, method, _, scope, after) = &RUST[ix];
        let Some(rpc) = self
            .lsp
            .as_ref()
            .and_then(|lsp| lsp.read(cx).rpc("rust-analyzer"))
        else {
            return;
        };
        let place = self.active_editor().and_then(|editor| {
            let editor = editor.read(cx);
            Some((
                lsp::uri(editor.path.as_ref()?),
                editor.buffer.lsp_position(editor.head()),
            ))
        });
        let params = match (*scope, place) {
            ("project", _) => {
                rpc.notify(method, json!({ "textDocument": null }));
                if let After::Nothing(done) = after {
                    self.toast(*done, false, cx);
                }
                return;
            }
            ("none", _) => Value::Null,
            ("file", Some((uri, _))) => json!({ "textDocument": { "uri": uri } }),
            (_, Some((uri, position))) => {
                json!({ "textDocument": { "uri": uri }, "position": position })
            }
            _ => return,
        };
        let reply = rpc.request(method, params);
        cx.spawn_in(window, async move |this, cx| {
            let reply = reply.await;
            this.update_in(cx, |this, window, cx| {
                let reply = match reply {
                    Ok(reply) => reply,
                    Err(error) => return this.toast(error, true, cx),
                };
                let done = match after {
                    After::Nothing(done) => return this.toast(*done, false, cx),
                    After::Show => reply["expansion"]
                        .as_str()
                        .map(|text| this.open_scratch(text, "a.rs", window, cx)),
                    After::Go => location(if reply.is_array() { &reply[0] } else { &reply }).map(
                        |(path, range): (PathBuf, Value)| {
                            this.open(path, Some(Target::Range(range)), window, cx)
                        },
                    ),
                    After::Browse => reply
                        .as_str()
                        .or(reply["web"].as_str())
                        .map(|url| crate::os::browse(url, cx)),
                };
                if done.is_none() {
                    this.toast("There is nothing for that here", false, cx);
                }
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_things() {
        assert_eq!(
            kind_title("source.organizeImports.ts").as_deref(),
            Some("Organize imports")
        );
        assert_eq!(
            kind_title("source.convertImportFormat").as_deref(),
            Some("Convert import format")
        );
        assert!(kind_title("refactor").is_none());
        let files = [
            "app/a.blade.php",
            "b.php",
            ".env",
            "Dockerfile",
            "x/.prettierrc.json",
        ]
        .map(String::from);
        let found = present(files.iter());
        assert!(
            found.contains("blade") && found.contains("php") && found.contains("json"),
            "{found:?}"
        );
    }
}
