use std::{ops::Range, time::Duration};

use gpui::Context;
use serde_json::{Value, json};

use crate::{
    editor::{Editor, EditorEvent, syntax::Kind},
    language::lsp::from_uri,
    settings,
};

const AROUND: usize = 150;
const MOST_TOKENS: usize = 600_000;
const LONGEST: usize = 40;

pub const TOKEN_TYPES: [&str; 13] = [
    "namespace",
    "type",
    "class",
    "enum",
    "interface",
    "struct",
    "typeParameter",
    "enumMember",
    "function",
    "method",
    "macro",
    "variable",
    "property",
];

#[derive(Clone, Debug, PartialEq)]
pub struct Hint {
    pub at: usize,
    pub text: String,
    pub after_caret: bool,
    pub ghost: bool,
}

pub fn kind_of(name: &str) -> Option<Kind> {
    Some(match name {
        "namespace" | "type" | "class" | "enum" | "interface" | "struct" | "typeParameter"
        | "typeAlias" | "union" | "trait" | "builtinType" | "concept" => Kind::Type,
        "function" | "method" | "macro" => Kind::Function,
        "enumMember" | "const" | "constParameter" => Kind::Constant,
        _ => return None,
    })
}

fn tokens(data: &Value, legend: &[Option<Kind>]) -> Vec<(u64, u64, u64, Kind)> {
    let data: Vec<u64> = data
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_u64)
        .collect();
    let (mut line, mut column) = (0, 0);
    data.as_chunks::<5>()
        .0
        .iter()
        .filter_map(|[down, along, length, kind, _]| {
            line += down;
            column = if *down > 0 { *along } else { column + along };
            let kind = legend.get(*kind as usize).copied().flatten()?;
            Some((line, column, *length, kind))
        })
        .collect()
}

fn label(hint: &Value) -> String {
    let text = match &hint["label"] {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| part["value"].as_str())
            .collect(),
        _ => String::new(),
    };
    let text = text.replace(['\n', '\r', '\t'], " ");
    let mut shown: String = text.chars().take(LONGEST).collect();
    if shown.len() < text.len() {
        shown.push('…');
    }
    let pad = |side: &str| if hint[side] == true { " " } else { "" };
    if shown.is_empty() {
        return shown;
    }
    format!("{}{shown}{}", pad("paddingLeft"), pad("paddingRight"))
}

impl Editor {
    pub fn enrich(&mut self, lines: Range<usize>, cx: &mut Context<Self>) {
        let known = self.enriched.as_ref().is_some_and(|(version, range)| {
            *version == self.buffer.version && range.start <= lines.start && lines.end <= range.end
        });
        if known || self.enriching.is_some() || self.results.is_some() {
            return;
        }
        let hints = settings::flag("inlay_hints", cx) && self.offers("inlayHintProvider", cx);
        let colors = settings::flag("semantic_colors", cx)
            && self.buffer.len() < MOST_TOKENS
            && self.offers("semanticTokensProvider", cx);
        if !hints {
            self.buffer.hints.clear();
        }
        if !colors {
            self.buffer.tokens.clear();
        }
        if !hints && !colors {
            self.enriched = Some((self.buffer.version, 0..usize::MAX));
            return;
        }
        self.enriching = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(200))
                .await;
            let Ok((version, range, asked_hints, asked_tokens)) = this.update(cx, |this, cx| {
                let last = this.buffer.line_count() - 1;
                let range = lines.start.saturating_sub(AROUND)..(lines.end + AROUND).min(last + 1);
                let mut asked_hints = Vec::new();
                if hints {
                    let end = this.buffer.line_end((range.end - 1).min(last));
                    let start = this.buffer.line_start(range.start.min(last));
                    let params = json!({
                        "textDocument": this.document(),
                        "range": {
                            "start": this.buffer.lsp_position(start),
                            "end": this.buffer.lsp_position(end),
                        },
                    });
                    asked_hints =
                        this.ask("inlayHintProvider", "textDocument/inlayHint", params, cx);
                }
                let stale = this
                    .enriched
                    .as_ref()
                    .is_none_or(|(version, _)| *version != this.buffer.version);
                let mut asked_tokens = Vec::new();
                if colors && stale {
                    let params = json!({ "textDocument": this.document() });
                    let method = "textDocument/semanticTokens/full";
                    asked_tokens = this.ask("semanticTokensProvider", method, params, cx);
                }
                (this.buffer.version, range, asked_hints, asked_tokens)
            }) else {
                return;
            };
            let (mut found, mut colored) = (Vec::new(), None);
            for (_, reply) in asked_hints {
                if let Ok(Value::Array(items)) = reply.await {
                    found.extend(items);
                }
            }
            for ((name, _), reply) in asked_tokens {
                if let Ok(reply) = reply.await
                    && reply["data"].is_array()
                {
                    colored = Some((name, reply));
                    break;
                }
            }
            this.update(cx, |this, cx| {
                this.enriching = None;
                cx.notify();
                if this.buffer.version != version {
                    return;
                }
                if let Some((name, reply)) = colored {
                    let legend = this
                        .lsp
                        .as_ref()
                        .map(|lsp| lsp.read(cx).legend(&name))
                        .unwrap_or_default();
                    let place = |line: u64, column: u64| {
                        this.buffer
                            .from_lsp(&json!({ "line": line, "character": column }))
                    };
                    this.buffer.tokens = tokens(&reply["data"], &legend)
                        .into_iter()
                        .map(|(line, column, length, kind)| {
                            (place(line, column)..place(line, column + length), kind)
                        })
                        .collect();
                    this.highlights = None;
                }
                if hints {
                    let mut all: Vec<_> = found
                        .iter()
                        .map(|hint| Hint {
                            at: this.buffer.from_lsp(&hint["position"]),
                            text: label(hint),
                            after_caret: hint["kind"] != 2,
                            ghost: false,
                        })
                        .filter(|hint| !hint.text.is_empty())
                        .collect();
                    all.sort_by_key(|hint| hint.at);
                    this.buffer.hints = all;
                }
                this.enriched = Some((version, range));
            })
            .ok();
        }));
    }

    pub fn refresh_extras(&mut self, cx: &mut Context<Self>) {
        self.enriched = None;
        self.forget_lenses();
        cx.notify();
    }

    pub fn show_calls(&mut self, incoming: bool, cx: &mut Context<Self>) {
        let at = self.head();
        let word = self.buffer.slice(self.buffer.word_at(at)).to_string();
        let requests = self.ask(
            "callHierarchyProvider",
            "textDocument/prepareCallHierarchy",
            self.position_params(at),
            cx,
        );
        if requests.is_empty() {
            return cx.emit(EditorEvent::Message(
                "The language server of this file does not follow calls".into(),
            ));
        }
        cx.spawn(async move |this, cx| {
            let mut found = Vec::new();
            for ((_, rpc), reply) in requests {
                let Ok(Value::Array(items)) = reply.await else {
                    continue;
                };
                for item in items {
                    let method = if incoming {
                        "callHierarchy/incomingCalls"
                    } else {
                        "callHierarchy/outgoingCalls"
                    };
                    let calls = rpc.request(method, json!({ "item": item })).await;
                    found.extend(places(&calls.unwrap_or_default(), incoming));
                }
            }
            this.update(cx, |_, cx| {
                cx.emit(match (found.is_empty(), incoming) {
                    (true, true) => EditorEvent::Message(format!("Nothing calls “{word}”")),
                    (true, false) => EditorEvent::Message(format!("“{word}” calls nothing here")),
                    _ => EditorEvent::Locations {
                        title: if incoming {
                            "Calls to"
                        } else {
                            "Calls made by"
                        }
                        .into(),
                        word,
                        found,
                        defined: Vec::new(),
                    },
                })
            })
            .ok();
        })
        .detach();
    }
}

pub fn places(calls: &Value, incoming: bool) -> Vec<Value> {
    let mut out = Vec::new();
    for call in calls.as_array().into_iter().flatten() {
        let other = &call[if incoming { "from" } else { "to" }];
        if other["uri"].as_str().and_then(from_uri).is_none() {
            continue;
        }
        let place = |range: &Value| json!({ "uri": other["uri"], "range": range });
        match call["fromRanges"].as_array().filter(|_| incoming) {
            Some(ranges) => out.extend(ranges.iter().map(place)),
            None => out.push(place(&other["selectionRange"])),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_tokens() {
        let legend = [None, kind_of("class"), kind_of("method")];
        let data = json!([0, 4, 3, 1, 0, 0, 5, 2, 0, 0, 0, 3, 4, 2, 0, 2, 1, 1, 1, 0]);
        assert_eq!(
            tokens(&data, &legend),
            [
                (0, 4, 3, Kind::Type),
                (0, 12, 4, Kind::Function),
                (2, 1, 1, Kind::Type)
            ]
        );
    }

    #[test]
    fn labels_and_calls() {
        let hint = json!({ "label": [{ "value": ": " }, { "value": "i32" }] });
        assert_eq!(label(&hint), ": i32");
        assert_eq!(
            label(&json!({ "label": "a:", "paddingRight": true })),
            "a: "
        );
        let calls = json!([{ "from": { "uri": "file:///a.rs", "selectionRange": 1 }, "fromRanges": [2, 3] }]);
        assert_eq!(places(&calls, true).len(), 2);
        assert_eq!(places(&calls, false).len(), 0);
    }
}
