use std::{ops::Range, time::Duration};

use gpui::Context;
use serde_json::{Value, json};

use super::{Editor, EditorEvent};
use crate::{copilot, git::writer, language::extras::Hint, settings};

const PAUSE: Duration = Duration::from_millis(90);
const LARGEST: usize = 600_000;

pub struct Ghost {
    at: usize,
    pub text: String,
    item: Value,
}

impl Ghost {
    pub fn hint(&self) -> Hint {
        Hint {
            at: self.at,
            text: self.lines().next().unwrap_or_default(),
            after_caret: true,
            ghost: true,
        }
    }

    pub fn lines(&self) -> impl Iterator<Item = String> + '_ {
        self.text.split('\n').map(|line| line.replace('\t', "    "))
    }
}

fn missing(text: &str, before: &str, after: &str) -> Option<String> {
    let text = text.replace("\r\n", "\n");
    let left = text.strip_prefix(before)?;
    let left = if after.is_empty() {
        left
    } else {
        left.strip_suffix(after)?
    };
    (!left.trim().is_empty()).then(|| left.to_string())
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
    fn closers(&self, at: usize) -> String {
        let end = self.buffer.line_end(self.buffer.line_of(at));
        let tail = self.buffer.slice(at..end).to_string();
        let only = !tail.is_empty() && tail.chars().all(|c| ")]}\"'`;,>".contains(c));
        if only { tail } else { String::new() }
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
            let tail = self.closers(head);
            if edited && !tail.is_empty() {
                ghost.text = ghost.text.strip_suffix(&tail).unwrap_or(&ghost.text).into();
            }
            (!ghost.text.trim().is_empty()).then_some(ghost)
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
        let Some(path) = self.path.clone().filter(|path| {
            !resting
                && !self.readonly
                && self.buffer.len() < LARGEST
                && !writer::is_secret(&path.to_string_lossy())
        }) else {
            return;
        };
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
                    copilot.suggest((&path, language), text, params, cx)
                })
            });
            let Ok(Some(reply)) = reply else {
                return;
            };
            let Ok(reply) = reply.await else {
                return;
            };
            this.update(cx, |this, cx| {
                if this.buffer.version == version && this.head() == head {
                    this.ghost = this.read_ghost(head, &reply["items"][0]);
                    if let Some(ghost) = &this.ghost {
                        let shown = json!({ "item": ghost.item });
                        copilot::shared(cx)
                            .read(cx)
                            .notify("textDocument/didShowCompletion", shown);
                    }
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    fn read_ghost(&self, head: usize, item: &Value) -> Option<Ghost> {
        let range: Range<usize> = self.buffer.lsp_range(&item["range"]);
        let (before, after) = (range.start.min(head)..head, head..range.end.max(head));
        let text = missing(
            item["insertText"].as_str()?,
            &self.buffer.slice(before).to_string(),
            &self.buffer.slice(after).to_string(),
        )?;
        Some(Ghost {
            at: head,
            text,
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
        let size = if word {
            first_word(&ghost.text)
        } else {
            ghost.text.len()
        };
        let text = ghost.text[..size].to_string();
        let whole = size == ghost.text.len();
        if whole {
            copilot::shared(cx).read(cx).run(&ghost.item["command"]);
        } else {
            self.ghost = Some(ghost);
        }
        self.completion = None;
        self.completion_task = None;
        self.each(true, cx, |_, selection| (selection.range(), text.clone()));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_is_missing() {
        assert_eq!(
            missing("  return a + b\r\n}", "  return ", "").as_deref(),
            Some("a + b\n}")
        );
        assert_eq!(missing("f(a, b)", "f(", ")").as_deref(), Some("a, b"));
        assert_eq!(missing("g(a)", "f(", ")"), None);
        assert_eq!(missing("f(", "f(", ""), None);
        assert_eq!(first_word(" total + 1"), 6);
        assert_eq!(first_word("(a)"), 1);
        assert_eq!(first_word("\n  end"), 6);
    }
}
