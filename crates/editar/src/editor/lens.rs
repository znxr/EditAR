use std::{ops::Range, path::PathBuf, time::Duration};

use futures::future::join_all;
use gpui::{Context, Window};
use serde_json::{Value, json};

use super::{Editor, EditorEvent, lsp::Provider};
use crate::{actions::quote, settings, workspace::act};

const AROUND: usize = 60;
const MANY: usize = 80;

#[derive(Clone)]
pub struct Lens {
    pub line: usize,
    pub title: String,
    at: usize,
    command: Value,
    provider: Provider,
}

fn shows_places(command: &str) -> bool {
    command.ends_with("showReferences") || command.ends_with(".show.references")
}

fn cargo_line(args: &Value) -> Option<(String, Option<PathBuf>)> {
    let list = |key: &str| {
        let all = args[key].as_array().into_iter().flatten();
        all.filter_map(Value::as_str).map(quote).collect::<Vec<_>>()
    };
    let mut line = vec!["cargo".to_string()];
    line.extend(list("cargoArgs"));
    let own = list("executableArgs");
    if line.len() == 1 {
        return None;
    }
    if !own.is_empty() {
        line.push("--".into());
        line.extend(own);
    }
    let folder = args["workspaceRoot"].as_str().or(args["cwd"].as_str());
    Some((line.join(" "), folder.map(PathBuf::from)))
}

impl Editor {
    pub fn load_lenses(&mut self, lines: Range<usize>, cx: &mut Context<Self>) {
        let version = self.buffer.version;
        let known = self.lensed.as_ref().is_some_and(|(at, range)| {
            *at == version && range.start <= lines.start && lines.end <= range.end
        });
        if known || self.lensing.is_some() {
            return;
        }
        if !settings::flag("code_lens", cx) || !self.offers("codeLensProvider", cx) {
            self.lenses.clear();
            self.lensed = Some((version, 0..usize::MAX));
            return;
        }
        self.lensing = Some(cx.spawn(async move |this, cx| {
            let pause = Duration::from_millis(700);
            cx.background_executor().timer(pause).await;
            let Ok((version, asked)) = this.update(cx, |this, cx| {
                let params = json!({ "textDocument": this.document() });
                let method = "textDocument/codeLens";
                let asked = this.ask("codeLensProvider", method, params, cx);
                (this.buffer.version, asked)
            }) else {
                return;
            };
            let range = lines.start.saturating_sub(AROUND)..lines.end + AROUND;
            let mut near = Vec::new();
            for (provider, reply) in asked {
                let items = reply.await.unwrap_or_default();
                let items = items.as_array().cloned().unwrap_or_default();
                near.extend(
                    items
                        .into_iter()
                        .filter(|item| {
                            let line = item["range"]["start"]["line"].as_u64().unwrap_or(0);
                            range.contains(&(line as usize))
                        })
                        .map(|item| (provider.clone(), item)),
                );
            }
            near.truncate(MANY);
            let whole = near.into_iter().map(|(provider, item)| async move {
                let item = if item["command"].is_null() {
                    let asked = provider.1.request("codeLens/resolve", item);
                    asked.await.unwrap_or_default()
                } else {
                    item
                };
                (provider, item)
            });
            let whole = join_all(whole).await;
            this.update(cx, |this, cx| {
                this.lensing = None;
                cx.notify();
                if this.buffer.version != version {
                    return;
                }
                this.lenses = whole
                    .into_iter()
                    .filter_map(|(provider, item)| this.lens(provider, &item, cx))
                    .collect();
                this.lenses.sort_by_key(|lens| lens.at);
                this.lensed = Some((version, range));
            })
            .ok();
        }));
    }

    fn lens(&self, provider: Provider, item: &Value, cx: &gpui::App) -> Option<Lens> {
        let command = &item["command"];
        let name = command["command"].as_str()?;
        let title = command["title"].as_str()?.replace(['▶', '\u{fe0e}'], "");
        let title = title.trim().to_string();
        let runs = name == "rust-analyzer.runSingle" && !title.contains("Test");
        let known = shows_places(name)
            || runs
            || self
                .lsp
                .as_ref()
                .is_some_and(|lsp| lsp.read(cx).runs(&provider.0, name));
        let at = self.buffer.from_lsp(&item["range"]["start"]);
        (known && !title.is_empty()).then(|| Lens {
            line: self.buffer.line_of(at),
            title,
            at,
            command: command.clone(),
            provider,
        })
    }

    pub fn forget_lenses(&mut self) {
        self.lensed = None;
    }

    pub fn lenses_at(&self, line: usize) -> impl Iterator<Item = (usize, &Lens)> {
        let fresh = self
            .lensed
            .as_ref()
            .is_some_and(|(version, _)| *version == self.buffer.version);
        let all = self.lenses.iter().enumerate();
        all.filter(move |(_, lens)| fresh && lens.line == line)
    }

    pub fn run_lens(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(lens) = self.lenses.get(ix).cloned() else {
            return;
        };
        let name = lens.command["command"].as_str().unwrap_or_default();
        let args = &lens.command["arguments"];
        if shows_places(name) {
            let found = args[2].as_array().cloned().unwrap_or_default();
            let word = self.buffer.word_at(self.buffer.from_lsp(&args[1]));
            let word = self.buffer.slice(word).to_string();
            return cx.emit(if found.is_empty() {
                EditorEvent::Message(format!("Nothing uses “{word}”"))
            } else {
                EditorEvent::Locations {
                    title: "References to".into(),
                    word,
                    found,
                    defined: Vec::new(),
                }
            });
        }
        if name == "rust-analyzer.runSingle" {
            if let Some((line, folder)) = cargo_line(&args[0]["args"]) {
                act(window, cx, move |workspace, window, cx| {
                    workspace.run_in_terminal(Some("Run".into()), line, folder, window, cx)
                });
            }
            return;
        }
        let action = json!({ "command": lens.command });
        cx.emit(EditorEvent::Fix(action, lens.provider.1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_what_the_server_says() {
        let args = json!({ "cargoArgs": ["run", "--package", "shop"], "executableArgs": ["a b"], "workspaceRoot": "/shop" });
        let (line, folder) = cargo_line(&args).unwrap();
        assert!(line.starts_with("cargo run --package shop -- ") && line.contains("a b"));
        assert_eq!(folder, Some("/shop".into()));
        assert!(cargo_line(&json!({})).is_none());
        assert!(shows_places("editor.action.showReferences") && !shows_places("gopls.tidy"));
    }
}
