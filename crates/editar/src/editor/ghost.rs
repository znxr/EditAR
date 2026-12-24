use std::{ops::Range, path::PathBuf, time::Duration};

use gpui::Context;
use serde_json::{Value, json};

use super::{Editor, EditorEvent};
use crate::{
    copilot,
    git::writer,
    language::{extras::Hint, lsp},
    settings,
};

const PAUSE: Duration = Duration::from_millis(90);
const LARGEST: usize = 600_000;

pub struct Ghost {
    at: usize,
    text: String,
    tail: String,
    rest: usize,
    place: usize,
    item: Value,
}

impl Ghost {
    pub fn hints(&self) -> Vec<Hint> {
        let first = self.text.split('\n').next().unwrap_or_default();
        let split = first.len().min(self.place);
        let after = first.get(split + self.tail.len()..).unwrap_or_default();
        [
            (self.at, &first[..split]),
            (self.at + self.tail.len(), after),
        ]
        .into_iter()
        .filter(|(_, text)| !text.is_empty())
        .map(|(at, text)| Hint {
            at,
            text: text.replace('\t', "    "),
            after_caret: true,
            ghost: true,
        })
        .collect()
    }

    pub fn lines(&self) -> impl Iterator<Item = String> + '_ {
        self.text.split('\n').map(|line| line.replace('\t', "    "))
    }
}

fn place(text: &str, tail: &str) -> Option<usize> {
    let first = text.split('\n').next()?;
    let place = first.rfind(tail).or_else(|| text.rfind(tail))?;
    let new = text[..place].trim().len() + text[place + tail.len()..].trim().len();
    (new > 0).then_some(place)
}

fn first_word(text: &str) -> usize {
    let start = text.len() - text.trim_start().len();
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let rest = &text[start..];
    let end = if rest.starts_with(word) {
        rest.find(|c| !word(c))
    } else {
        rest.find(|c: char| word(c) || c.is_whitespace())
    };
    start + end.unwrap_or(rest.len())
}

impl Editor {
    fn fit_ghost(&self, mut ghost: Ghost) -> Option<Ghost> {
        let line = self.buffer.line_end(self.buffer.line_of(ghost.at));
        let end = line.saturating_sub(ghost.rest).max(ghost.at);
        ghost.tail = self.buffer.slice(ghost.at..end).to_string();
        ghost.place = place(&ghost.text, &ghost.tail)?;
        Some(ghost)
    }

    pub fn ghost_rows(&self) -> usize {
        self.ghost.as_ref().map_or(1, |ghost| ghost.lines().count())
    }

    pub fn follow_ghost(&mut self, cx: &mut Context<Self>) {
        let (head, version) = (self.head(), self.buffer.version);
        let edited = std::mem::replace(&mut self.ghost_version, version) != version;
        let alone = self.buffer.selections.len() == 1 && self.buffer.selections[0].is_empty();
        let kept = self.ghost.take().and_then(|mut ghost| {
            let typed = (alone && head >= ghost.at)
                .then(|| self.buffer.slice(ghost.at..head).to_string())?;
            ghost.text = ghost.text.strip_prefix(&typed)?.to_string();
            ghost.at = head;
            self.fit_ghost(ghost)
        });
        self.ghost_task = None;
        self.ghost = kept;
        if self.ghost.is_none()
            && edited
            && alone
            && settings::text("ai_completion", cx) == "On"
            && copilot::is_on(cx)
        {
            self.ask_ghost(false, cx);
        }
    }

    pub fn ask_ghost(&mut self, asked: bool, cx: &mut Context<Self>) {
        let resting = self
            .vim
            .as_ref()
            .is_some_and(|vim| vim.mode != crate::vim::Mode::Insert);
        let secret = |path: &PathBuf| writer::is_secret(&path.to_string_lossy());
        if resting
            || self.readonly
            || !self.suggests
            || self.buffer.len() >= LARGEST
            || self.path.as_ref().is_some_and(secret)
        {
            return;
        }
        let uri = self
            .path
            .as_deref()
            .map_or_else(|| format!("untitled:Untitled-{}", cx.entity_id()), lsp::uri);
        if !copilot::is_on(cx) {
            if asked {
                cx.emit(EditorEvent::Message(
                    "Turn on “Complete code with AI” in Settings › Agent.".into(),
                ));
            }
            return;
        }
        let (head, version) = (self.head(), self.buffer.version);
        let pause = if asked { Duration::ZERO } else { PAUSE };
        self.ghost_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(pause).await;
            let reply = this.update(cx, |this, cx| {
                let unit = &this.buffer.indent;
                let params = json!({
                    "position": this.buffer.lsp_position(head),
                    "context": { "triggerKind": if asked { 1 } else { 2 } },
                    "formattingOptions": { "tabSize": if unit == "\t" { 4 } else { unit.len() }, "insertSpaces": unit != "\t" },
                });
                let language = this.buffer.lang.id;
                let text = (&this.buffer.rope, version);
                copilot::shared(cx).update(cx, |copilot, cx| {
                    copilot.suggest((uri, language), text, params, cx)
                })
            });
            let Ok(Some(reply)) = reply else {
                return;
            };
            let reply = reply.await;
            this.update(cx, |this, cx| {
                if this.buffer.version != version || this.head() != head {
                    return;
                }
                let items = reply.as_ref().ok().and_then(|reply| reply["items"].as_array());
                let found = items
                    .and_then(|items| items.iter().find_map(|item| this.read_ghost(head, item)));
                let last = match (&reply, &found) {
                    (Err(error), _) => error.clone(),
                    (_, Some(_)) => "Suggested something".into(),
                    _ => "Nothing to suggest".into(),
                };
                copilot::shared(cx).update(cx, |copilot, _| copilot.last = last.into());
                this.ghost = found;
                if let Some(ghost) = &this.ghost {
                    let shown = json!({ "item": ghost.item });
                    copilot::shared(cx)
                        .read(cx)
                        .notify("textDocument/didShowCompletion", shown);
                    this.hide_hover(cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn read_ghost(&self, head: usize, item: &Value) -> Option<Ghost> {
        let range: Range<usize> = self.buffer.lsp_range(&item["range"]);
        let before = self.buffer.slice(range.start.min(head)..head).to_string();
        let text = item["insertText"].as_str()?.replace("\r\n", "\n");
        let line = self.buffer.line_end(self.buffer.line_of(head));
        self.fit_ghost(Ghost {
            at: head,
            text: text.strip_prefix(&before)?.to_string(),
            tail: String::new(),
            rest: line.saturating_sub(range.end.max(head)),
            place: 0,
            item: item.clone(),
        })
    }

    pub fn accept_ghost(&mut self, word: bool, cx: &mut Context<Self>) -> bool {
        let Some(ghost) = self
            .ghost
            .take_if(|ghost| ghost.at == self.buffer.selections[0].head)
        else {
            return false;
        };
        let size = if word && ghost.place > 0 {
            first_word(&ghost.text).min(ghost.place)
        } else {
            ghost.text.len()
        };
        let text = ghost.text[..size].to_string();
        let whole = size == ghost.text.len();
        let over = if whole { ghost.tail.len() } else { 0 };
        if whole {
            copilot::shared(cx).read(cx).run(&ghost.item["command"]);
        } else {
            self.ghost = Some(ghost);
        }
        self.completion = None;
        self.completion_task = None;
        self.each(true, cx, |_, selection| {
            (selection.head..selection.head + over, text.clone())
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_is_already_there() {
        assert_eq!(place("a + b\n}", ""), Some(5));
        assert_eq!(place("a, b)", ")"), Some(4));
        assert_eq!(place("$a as $b) {\n    f($a);\n}", ")"), Some(8));
        assert_eq!(place("\n    1,\n];", "]"), Some(8));
        assert_eq!(place("a", ")"), None);
        assert_eq!(place(")", ")"), None);
        assert_eq!(first_word(" total + 1"), 6);
        assert_eq!(first_word("(a)"), 1);
        assert_eq!(first_word("\n  end"), 6);
    }
}
