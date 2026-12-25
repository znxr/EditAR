use std::{collections::HashSet, ops::Range, path::Path};

use gpui::{
    ClipboardItem, FocusHandle, Focusable, ScrollStrategy, Subscription, UniformListScrollHandle,
    WeakEntity, uniform_list,
};
use tree_sitter::Node;
use ui::{EmptyState, Switch, menu::Cancel, prelude::*};

use crate::{
    editor::buffer::Selection,
    editor::syntax::Lang,
    editor::{Editor, EditorEvent, Reveal},
};

gpui::actions!(form, [NextField, PreviousField, UndoField, RedoField]);

const MAX_FORM: usize = 1_000_000;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Format {
    Env,
    Json,
    Yaml,
    Toml,
}

pub fn format_of(path: &Path, lang: &Lang) -> Option<Format> {
    let name = path.file_name()?.to_string_lossy();
    match lang.id {
        _ if name.starts_with(".env") || name.ends_with(".env") => Some(Format::Env),
        "json" => Some(Format::Json),
        "yaml" => Some(Format::Yaml),
        "toml" => Some(Format::Toml),
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Quote {
    Plain,
    Single,
    Double,
}

#[derive(Clone, PartialEq, Debug)]
enum Value {
    Text(String, Quote),
    Number(String),
    Bool(bool),
    Null,
    Fixed(String),
    Group {
        array: bool,
        count: usize,
        last: Option<Range<usize>>,
    },
}

#[derive(Clone, PartialEq, Debug)]
struct Field {
    id: String,
    key: String,
    key_range: Option<Range<usize>>,
    value: Value,
    range: Range<usize>,
    whole: Range<usize>,
    depth: usize,
}

struct Walker<'a> {
    text: &'a str,
    format: Format,
    out: Vec<Field>,
}

fn unquote(raw: &str, format: Format) -> (String, Quote) {
    if raw.len() >= 2 && raw.starts_with('"') && raw.ends_with('"') {
        let inner = &raw[1..raw.len() - 1];
        let text = serde_json::from_str(raw).unwrap_or_else(|_| inner.to_string());
        return (text, Quote::Double);
    }
    if raw.len() >= 2 && raw.starts_with('\'') && raw.ends_with('\'') {
        let inner = &raw[1..raw.len() - 1];
        let text = if format == Format::Yaml {
            inner.replace("''", "'")
        } else {
            inner.into()
        };
        return (text, Quote::Single);
    }
    (raw.to_string(), Quote::Plain)
}

fn quoted(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_default()
}

fn encode(text: &str, old: &Value, format: Format) -> String {
    let quote = match old {
        Value::Text(_, quote) => *quote,
        _ => Quote::Plain,
    };
    let number = text.parse::<f64>().is_ok_and(f64::is_finite)
        && !text.starts_with('+')
        && !text.ends_with('.');
    let typed = matches!(old, Value::Number(_)) && number;
    match format {
        _ if typed => text.to_string(),
        Format::Json => quoted(text),
        Format::Toml if quote == Quote::Single && !text.contains(['\'', '\n']) => {
            format!("'{text}'")
        }
        Format::Toml => quoted(text),
        Format::Yaml if quote == Quote::Single && !text.contains('\n') => {
            format!("'{}'", text.replace('\'', "''"))
        }
        Format::Yaml => {
            let reserved = ["", "~", "null", "true", "false", "yes", "no", "on", "off"]
                .contains(&text.to_lowercase().as_str());
            let first = text.chars().next().unwrap_or(' ');
            let safe = !reserved
                && !number
                && (first.is_alphanumeric() || "/._".contains(first))
                && !text.ends_with([' ', ':'])
                && !text.contains(": ")
                && !text.contains(" #")
                && !text.contains(['\n', '\t', '"', '\\']);
            if safe && quote == Quote::Plain {
                text.into()
            } else {
                quoted(text)
            }
        }
        Format::Env => {
            let plain = !text.contains([' ', '#', '"', '\'', '\\', '\n', '\t', '`']);
            match quote {
                Quote::Plain if plain => text.into(),
                Quote::Single if !text.contains(['\'', '\n']) => format!("'{text}'"),
                _ => format!(
                    "\"{}\"",
                    text.replace('\\', "\\\\")
                        .replace('"', "\\\"")
                        .replace('\n', "\\n")
                ),
            }
        }
    }
}

impl Walker<'_> {
    fn raw(&self, node: Node) -> &str {
        &self.text[node.byte_range()]
    }

    fn children<'t>(node: Node<'t>) -> Vec<Node<'t>> {
        let mut cursor = node.walk();
        node.named_children(&mut cursor)
            .filter(|child| child.kind() != "comment")
            .collect()
    }

    fn scalar(&self, node: Node) -> Value {
        let raw = self.raw(node);
        match node.kind() {
            "true" | "false" | "boolean" | "boolean_scalar" => match raw.to_lowercase().as_str() {
                "true" => Value::Bool(true),
                "false" => Value::Bool(false),
                _ => Value::Text(raw.into(), Quote::Plain),
            },
            "null" | "null_scalar" => Value::Null,
            "number" | "integer" | "float" | "integer_scalar" | "float_scalar" => {
                Value::Number(raw.into())
            }
            "string" | "double_quote_scalar" | "single_quote_scalar" | "string_scalar" => {
                let (text, quote) = unquote(raw, self.format);
                if text.contains('\n') || raw.contains('\n') {
                    Value::Fixed(text.lines().map(str::trim).collect::<Vec<_>>().join(" ⏎ "))
                } else {
                    Value::Text(text, quote)
                }
            }
            _ => Value::Fixed(raw.lines().next().unwrap_or_default().to_string()),
        }
    }

    fn push(
        &mut self,
        parent: &str,
        key: String,
        key_range: Option<Range<usize>>,
        value: Value,
        range: Range<usize>,
        whole: Range<usize>,
        depth: usize,
    ) -> String {
        let id = format!("{parent}\u{1f}{key}");
        self.out.push(Field {
            id: id.clone(),
            key,
            key_range,
            value,
            range,
            whole,
            depth,
        });
        id
    }

    fn visit(
        &mut self,
        node: Node,
        parent: &str,
        key: String,
        key_range: Option<Range<usize>>,
        whole: Range<usize>,
        depth: usize,
    ) {
        match node.kind() {
            "object" | "inline_table" | "block_mapping" | "flow_mapping" | "array"
            | "block_sequence" | "flow_sequence" => {
                let items = Self::children(node);
                let array = matches!(node.kind(), "array" | "block_sequence" | "flow_sequence");
                let last = items.last().map(|item| item.byte_range());
                let value = Value::Group {
                    array,
                    count: items.len(),
                    last,
                };
                let id = self.push(
                    parent,
                    key,
                    key_range,
                    value,
                    node.byte_range(),
                    whole,
                    depth,
                );
                self.items(items, &id, array, depth + 1);
            }
            "block_node" | "flow_node" | "plain_scalar" => {
                match Self::children(node).into_iter().next_back() {
                    Some(child) if node.named_child_count() == 1 => {
                        self.visit(child, parent, key, key_range, whole, depth)
                    }
                    _ => {
                        let value =
                            Value::Fixed(self.raw(node).lines().next().unwrap_or_default().into());
                        self.push(
                            parent,
                            key,
                            key_range,
                            value,
                            node.byte_range(),
                            whole,
                            depth,
                        );
                    }
                }
            }
            _ => {
                let value = self.scalar(node);
                self.push(
                    parent,
                    key,
                    key_range,
                    value,
                    node.byte_range(),
                    whole,
                    depth,
                );
            }
        }
    }

    fn items(&mut self, items: Vec<Node>, parent: &str, array: bool, depth: usize) {
        for (ix, item) in items.into_iter().enumerate() {
            match item.kind() {
                _ if array => {
                    let inner = if item.kind() == "block_sequence_item" {
                        Self::children(item).into_iter().next()
                    } else {
                        Some(item)
                    };
                    if let Some(inner) = inner {
                        self.visit(
                            inner,
                            parent,
                            (ix + 1).to_string(),
                            None,
                            item.byte_range(),
                            depth,
                        );
                    }
                }
                "pair" | "block_mapping_pair" | "flow_pair" => self.pair(item, parent, depth),
                _ => {}
            }
        }
    }

    fn pair(&mut self, pair: Node, parent: &str, depth: usize) {
        let parts = Self::children(pair);
        let Some(name) = parts.first() else {
            return;
        };
        let key = unquote(self.raw(*name), self.format).0;
        let range = Some(name.byte_range());
        match parts.get(1) {
            Some(value) => self.visit(*value, parent, key, range, pair.byte_range(), depth),
            None => {
                let end = pair.end_byte();
                self.push(
                    parent,
                    key,
                    range,
                    Value::Null,
                    end..end,
                    pair.byte_range(),
                    depth,
                );
            }
        }
    }

    fn document(&mut self, root: Node) {
        for node in Self::children(root) {
            match node.kind() {
                "document" | "block_node" | "flow_node" => self.document(node),
                "object" | "block_mapping" => self.items(Self::children(node), "", false, 0),
                "array" | "block_sequence" => self.items(Self::children(node), "", true, 0),
                "pair" => self.pair(node, "", 0),
                "table" | "table_array_element" => {
                    let mut parts = Self::children(node).into_iter();
                    let Some(name) = parts.next() else {
                        continue;
                    };
                    let items: Vec<_> = parts.collect();
                    let last = items.last().map_or(
                        node.start_byte()
                            ..name.end_byte() + node.kind().contains("array") as usize + 1,
                        |item| item.byte_range(),
                    );
                    let twins = self
                        .out
                        .iter()
                        .filter(|field| field.depth == 0 && field.key == self.raw(name))
                        .count();
                    let parent = if twins > 0 {
                        format!("{twins}")
                    } else {
                        String::new()
                    };
                    let value = Value::Group {
                        array: false,
                        count: items.len(),
                        last: Some(last),
                    };
                    let key = self.raw(name).to_string();
                    let id = self.push(
                        &parent,
                        key,
                        None,
                        value,
                        node.byte_range(),
                        node.byte_range(),
                        0,
                    );
                    self.items(items, &id, false, 1);
                }
                _ => {}
            }
        }
    }
}

fn env_fields(text: &str) -> Vec<Field> {
    let mut rows: Vec<(usize, Field)> = Vec::new();
    let (mut at, mut block) = (0, 0);
    for line in text.split_inclusive('\n') {
        let start = at;
        at += line.len();
        let body = line.trim_end_matches(['\n', '\r']);
        let lead = body.len() - body.trim_start().len();
        if body.trim().is_empty() {
            block += 1;
            continue;
        }
        let Some((name, rest)) = body
            .split_once('=')
            .filter(|_| !body.trim_start().starts_with('#'))
        else {
            continue;
        };
        let key = name.trim().trim_start_matches("export ").trim();
        if key.is_empty()
            || !key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
        {
            continue;
        }
        let key_start = start + lead + name[lead..].find(key).unwrap_or(0);
        let skip = rest.len() - rest.trim_start().len();
        let value_start = start + name.len() + 1 + skip;
        let rest = rest.trim_start();
        let raw = match rest.chars().next() {
            Some(quote @ ('"' | '\'')) => {
                let mut escaped = false;
                let end = rest[1..].find(|c| {
                    let done = c == quote && !escaped;
                    escaped = c == '\\' && !escaped;
                    done
                });
                end.map_or(rest, |end| &rest[..end + 2])
            }
            _ => rest.find(" #").map_or(rest, |ix| &rest[..ix]).trim_end(),
        };
        let (value, quote) = unquote(raw, Format::Env);
        let value = match value.to_lowercase().as_str() {
            "true" if quote == Quote::Plain => Value::Bool(true),
            "false" if quote == Quote::Plain => Value::Bool(false),
            _ => Value::Text(value, quote),
        };
        let field = Field {
            id: format!("\u{1f}{key}"),
            key: key.into(),
            key_range: Some(key_start..key_start + key.len()),
            value,
            range: value_start..value_start + raw.len(),
            whole: start..start + body.len(),
            depth: 1,
        };
        rows.push((block, field));
    }
    let mut out: Vec<Field> = Vec::new();
    for group in rows.chunk_by(|a, b| a.0 == b.0) {
        let prefix = |key: &str| key.split('_').next().unwrap_or(key).to_string();
        let first = prefix(&group[0].1.key);
        let shared = group.iter().all(|(_, field)| prefix(&field.key) == first);
        let names: Vec<String> = group.iter().map(|(_, field)| prefix(&field.key)).collect();
        let common = names
            .iter()
            .max_by_key(|name| names.iter().filter(|other| other == name).count())
            .cloned()
            .unwrap_or_default();
        let title = if shared || group.len() > 1 {
            common
        } else {
            first
        };
        let last = group.last().map(|(_, field)| field.whole.clone());
        out.push(Field {
            id: format!("{}\u{1f}{title}", group[0].0),
            key: title,
            key_range: None,
            value: Value::Group {
                array: false,
                count: group.len(),
                last,
            },
            range: group[0].1.whole.start..group[0].1.whole.start,
            whole: group[0].1.whole.clone(),
            depth: 0,
        });
        out.extend(group.iter().map(|(_, field)| field.clone()));
    }
    out
}

fn bare(text: &str) -> String {
    let mut out = text.as_bytes().to_vec();
    let (mut at, mut comma) = (0, None);
    while at < out.len() {
        match out[at] {
            b'"' => {
                comma = None;
                at += 1;
                while at < out.len() && out[at] != b'"' {
                    at += 1 + (out[at] == b'\\') as usize;
                }
            }
            b'/' if text[at..].starts_with("//") || text[at..].starts_with("/*") => {
                let close = if out[at + 1] == b'/' { "\n" } else { "*/" };
                let end = text[at + 2..]
                    .find(close)
                    .map_or(out.len(), |ix| at + 2 + ix + close.len());
                for byte in &mut out[at..end] {
                    if *byte != b'\n' {
                        *byte = b' ';
                    }
                }
                at = end;
                continue;
            }
            b',' => comma = Some(at),
            b'}' | b']' => {
                if let Some(comma) = comma.take() {
                    out[comma] = b' ';
                }
            }
            byte if byte.is_ascii_whitespace() => {}
            _ => comma = None,
        }
        at += 1;
    }
    String::from_utf8(out).unwrap_or_default()
}

fn fields(text: &str, format: Format, lang: &Lang) -> Option<Vec<Field>> {
    if text.len() > MAX_FORM {
        return None;
    }
    if format == Format::Env {
        return Some(env_fields(text));
    }
    let tree = if format == Format::Json {
        lang.tree(&bare(text))
    } else {
        lang.tree(text)
    }?;
    if tree.root_node().has_error() {
        return None;
    }
    let mut walker = Walker {
        text,
        format,
        out: Vec::new(),
    };
    walker.document(tree.root_node());
    Some(walker.out)
}

fn indent_of(text: &str, at: usize) -> &str {
    let start = text[..at].rfind('\n').map_or(0, |ix| ix + 1);
    let line = &text[start..];
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

fn removal(text: &str, field: &Field, format: Format) -> Range<usize> {
    let range = field.whole.clone();
    let line = text[..range.start].rfind('\n').map_or(0, |ix| ix + 1);
    let alone = text[line..range.start].trim().is_empty();
    if format != Format::Json && alone && !text[..range.start].trim_end().ends_with([',', '{', '['])
    {
        let end = text[range.end..]
            .find('\n')
            .map_or(text.len(), |ix| range.end + ix + 1);
        return line..end;
    }
    let after = &text[range.end..];
    let gap = after.len() - after.trim_start().len();
    if after.trim_start().starts_with(',') {
        let rest = &after[gap + 1..];
        return range.start..range.end + gap + 1 + rest.len() - rest.trim_start().len();
    }
    let before = text[..range.start].trim_end();
    match before.strip_suffix(',') {
        Some(before) => before.len()..range.end,
        None => range,
    }
}

fn insertion(
    text: &str,
    parent: Option<&Field>,
    all: &[Field],
    format: Format,
    key: &str,
) -> (usize, String) {
    let name = match format {
        Format::Json => format!("{}: ", quoted(key)),
        Format::Yaml => format!("{key}: "),
        Format::Toml => format!("{key} = "),
        Format::Env => format!("{key}="),
    };
    let empty = if format == Format::Env { "" } else { "\"\"" };
    let (array, last, range) = match parent.map(|parent| (&parent.value, &parent.range)) {
        Some((Value::Group { array, last, .. }, range)) => {
            (*array, last.clone(), Some(range.clone()))
        }
        _ => {
            let top = all.iter().rfind(|field| field.depth == 0);
            let array = top.is_some_and(|field| field.key_range.is_none())
                && format != Format::Toml
                && format != Format::Env;
            let last = match format {
                Format::Toml => all
                    .iter()
                    .take_while(|field| !matches!(field.value, Value::Group { .. }))
                    .last()
                    .map(|field| field.whole.clone()),
                Format::Env => None,
                _ => top.map(|field| field.whole.clone()),
            };
            (array, last, None)
        }
    };
    let item = if array {
        empty.to_string()
    } else {
        format!("{name}{empty}")
    };
    let Some(last) = last else {
        return match (format, range) {
            (Format::Json, None) => match bare(text).find('{') {
                Some(at) => (at + 1, format!("\n  {item}\n")),
                None => (text.len(), format!("{{\n  {item}\n}}\n")),
            },
            (Format::Env, _) => {
                let gap = if text.is_empty() || text.ends_with('\n') {
                    ""
                } else {
                    "\n"
                };
                (text.len(), format!("{gap}{item}\n"))
            }
            (Format::Toml, None) => (0, format!("{item}\n")),
            (_, None) => (text.len(), format!("{item}\n")),
            (_, Some(range)) => (range.start + 1, item),
        };
    };
    let flow = format == Format::Json
        || range.is_some_and(|range| {
            text[range.start..].starts_with(['{', '[']) && format != Format::Toml
        })
        || (format == Format::Toml && text[last.end..].trim_start().starts_with([',', '}', ']']));
    let line = text[..last.start].rfind('\n').map_or(0, |ix| ix + 1);
    let alone = text[line..last.start].trim().is_empty();
    if flow {
        let gap = if alone {
            format!("\n{}", indent_of(text, last.start))
        } else {
            " ".into()
        };
        return (last.end, format!(",{gap}{item}"));
    }
    let indent = " ".repeat(last.start - line);
    let bullet = if array && format == Format::Yaml {
        "- "
    } else {
        ""
    };
    let end = text[last.end..]
        .find('\n')
        .map_or(text.len(), |ix| last.end + ix);
    let end = if format == Format::Yaml {
        last.start + text[last.clone()].trim_end().len()
    } else {
        end
    };
    (end, format!("\n{indent}{bullet}{item}"))
}

#[derive(Clone, Copy, PartialEq)]
enum Part {
    Key,
    Value,
}

struct Editing {
    id: String,
    part: Part,
    input: Entity<TextInput>,
    _subscriptions: [Subscription; 2],
}

pub struct FormView {
    editor: WeakEntity<Editor>,
    format: Format,
    version: Option<usize>,
    fields: Option<Vec<Field>>,
    shown: Vec<usize>,
    closed: HashSet<String>,
    visible: HashSet<String>,
    editing: Option<Editing>,
    search: Entity<TextInput>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    _subscriptions: [Subscription; 2],
}

impl Focusable for FormView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

pub fn missing_keys(example: &str, own: &str) -> Vec<String> {
    let keys = |text: &str| -> Vec<String> {
        let lines = text
            .lines()
            .map(|line| line.trim().trim_start_matches("export "))
            .filter(|line| !line.starts_with('#'));
        lines
            .filter_map(|line| Some(line.split_once('=')?.0.trim().to_string()))
            .collect()
    };
    let have = keys(own);
    keys(example)
        .into_iter()
        .filter(|key| !have.contains(key))
        .collect()
}

pub fn is_secret(key: &str) -> bool {
    let key = key.to_uppercase();
    [
        "PASSWORD",
        "SECRET",
        "TOKEN",
        "PRIVATE",
        "_KEY",
        "PASSPHRASE",
        "CREDENTIAL",
    ]
    .iter()
    .any(|word| key.contains(word))
        || key == "KEY"
}

impl FormView {
    pub fn new(editor: &Entity<Editor>, format: Format, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("Filter fields")
                .icon(IconName::Search)
                .compact()
        });
        let subscriptions = [
            cx.observe(editor, |this, _, cx| this.sync(cx)),
            cx.subscribe(&search, |this, _, _, cx| this.filter(cx)),
        ];
        Self {
            editor: editor.downgrade(),
            format,
            version: None,
            fields: None,
            shown: Vec::new(),
            closed: HashSet::new(),
            visible: HashSet::new(),
            editing: None,
            search,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    pub fn sync(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.upgrade() else {
            return;
        };
        let buffer = &editor.read(cx).buffer;
        if self.version == Some(buffer.version) {
            return;
        }
        let first = self.version.is_none();
        self.version = Some(buffer.version);
        self.fields = fields(&buffer.rope.to_string(), self.format, buffer.lang);
        if let Some(fields) = self
            .fields
            .as_ref()
            .filter(|fields| first && fields.len() > 120)
        {
            let groups = fields
                .iter()
                .filter(|field| field.depth > 0 && matches!(field.value, Value::Group { .. }));
            self.closed = groups.map(|field| field.id.clone()).collect();
        }
        self.filter(cx);
    }

    fn filter(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).text().trim().to_lowercase();
        self.shown.clear();
        let mut hidden: Option<usize> = None;
        let mut parents: Vec<usize> = Vec::new();
        for (ix, field) in self.fields.iter().flatten().enumerate() {
            if !query.is_empty() {
                parents.truncate(field.depth);
                parents.push(ix);
                let value = match &field.value {
                    Value::Text(text, _) | Value::Number(text) | Value::Fixed(text)
                        if !is_secret(&field.key) =>
                    {
                        text.to_lowercase()
                    }
                    _ => String::new(),
                };
                if field.key.to_lowercase().contains(&query) || value.contains(&query) {
                    for parent in &parents {
                        if self.shown.last().is_none_or(|last| last < parent) {
                            self.shown.push(*parent);
                        }
                    }
                }
                continue;
            }
            if hidden.is_some_and(|depth| field.depth > depth) {
                continue;
            }
            hidden = self.closed.contains(&field.id).then_some(field.depth);
            self.shown.push(ix);
        }
        cx.notify();
    }

    fn field(&self, id: &str) -> Option<&Field> {
        self.fields.iter().flatten().find(|field| field.id == id)
    }

    fn replace(&mut self, range: Range<usize>, text: String, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.upgrade() else {
            return;
        };
        editor.update(cx, |editor, cx| {
            let caret = Selection::caret(range.start);
            editor.change(vec![(range, text)], Some(vec![caret]), false, cx);
        });
        self.sync(cx);
    }

    fn text(&self, cx: &App) -> String {
        self.editor
            .upgrade()
            .map(|editor| editor.read(cx).buffer.rope.to_string())
            .unwrap_or_default()
    }

    fn edit(&mut self, id: String, part: Part, window: &mut Window, cx: &mut Context<Self>) {
        self.commit(window, cx);
        let Some(field) = self.field(&id) else {
            return;
        };
        let text = match (&field.value, part) {
            (_, Part::Key) => field.key.clone(),
            (Value::Text(text, _) | Value::Number(text), _) => text.clone(),
            (Value::Null, _) => String::new(),
            _ => return,
        };
        let input = cx.new(|cx| {
            let input = TextInput::new(cx).compact().mono();
            if part == Part::Key {
                input.with_text_selected(text)
            } else {
                input.with_text(text)
            }
        });
        window.focus(&input.focus_handle(cx));
        let subscriptions = [
            cx.subscribe_in(&input, window, |this, _, event, window, cx| {
                if *event == TextInputEvent::Submitted {
                    this.commit(window, cx);
                    window.focus(&this.focus);
                }
            }),
            cx.on_blur(&input.focus_handle(cx), window, |this, window, cx| {
                this.commit(window, cx)
            }),
        ];
        self.editing = Some(Editing {
            id,
            part,
            input,
            _subscriptions: subscriptions,
        });
        cx.notify();
    }

    fn commit(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = self.editing.take() else {
            return;
        };
        cx.notify();
        let text = editing.input.read(cx).text().to_string();
        let Some(field) = self.field(&editing.id).cloned() else {
            return;
        };
        if editing.part == Part::Key {
            let name = text.trim();
            if let Some(range) = field
                .key_range
                .filter(|_| !name.is_empty() && name != field.key)
            {
                let plain = name
                    .chars()
                    .all(|c| c.is_alphanumeric() || "_-.".contains(c));
                let key = match self.format {
                    Format::Json => quoted(name),
                    Format::Env => {
                        name.replace(|c: char| !(c.is_ascii_alphanumeric() || c == '_'), "_")
                    }
                    _ if plain => name.to_string(),
                    _ => quoted(name),
                };
                self.replace(range, key, cx);
            }
            return;
        }
        let same = match &field.value {
            Value::Text(old, _) | Value::Number(old) => *old == text,
            Value::Null => text.is_empty(),
            _ => true,
        };
        if !same {
            let gap = field.range.is_empty() && self.format == Format::Yaml;
            let value = encode(&text, &field.value, self.format);
            self.replace(
                field.range,
                if gap { format!(" {value}") } else { value },
                cx,
            );
        }
    }

    fn step(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let editable = |field: &Field| {
            matches!(
                field.value,
                Value::Text(..) | Value::Number(_) | Value::Null
            )
        };
        let fields = self.fields.iter().flatten().collect::<Vec<_>>();
        let ids: Vec<(usize, String)> = self
            .shown
            .iter()
            .enumerate()
            .filter(|(_, ix)| fields.get(**ix).is_some_and(|field| editable(field)))
            .map(|(row, ix)| (row, fields[*ix].id.clone()))
            .collect();
        let part = self.editing.as_ref().map(|editing| editing.part);
        let at = self
            .editing
            .as_ref()
            .and_then(|editing| ids.iter().position(|(_, id)| *id == editing.id));
        let next = match (at, back, part) {
            (Some(at), false, Some(Part::Key)) => Some(at),
            (Some(at), false, _) => Some(at + 1),
            (Some(at), true, _) => at.checked_sub(1),
            _ => Some(0),
        };
        let row = next.and_then(|next| ids.get(next)).map(|(row, _)| *row);
        self.commit(window, cx);
        let id = row
            .and_then(|row| self.fields.as_ref()?.get(*self.shown.get(row)?))
            .map(|field| field.id.clone());
        if let Some((row, id)) = row.zip(id) {
            self.scroll.scroll_to_item(row, ScrollStrategy::Center);
            self.edit(id, Part::Value, window, cx);
        }
    }

    fn add(&mut self, parent: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.commit(window, cx);
        let text = self.text(cx);
        let all = self.fields.clone().unwrap_or_default();
        let base = if self.format == Format::Env {
            "NEW_VARIABLE"
        } else {
            "new_key"
        };
        let mut key = base.to_string();
        let mut count = 2;
        while all.iter().any(|field| field.key == key) {
            key = format!("{base}_{count}");
            count += 1;
        }
        let group = parent
            .as_ref()
            .and_then(|id| all.iter().find(|field| field.id == *id));
        let (at, inserted) = insertion(&text, group, &all, self.format, &key);
        if let Some(parent) = &parent {
            self.closed.remove(parent);
        }
        self.search.update(cx, |search, cx| search.set_text("", cx));
        self.replace(at..at, inserted.clone(), cx);
        let inside = at..at + inserted.len();
        let fresh = self
            .fields
            .iter()
            .flatten()
            .rfind(|field| inside.contains(&field.whole.start) || field.key == key)
            .map(|field| (field.id.clone(), field.key_range.is_some()));
        if let Some((id, named)) = fresh {
            let row = self.shown.iter().position(|ix| {
                self.fields
                    .as_ref()
                    .is_some_and(|fields| fields[*ix].id == id)
            });
            self.scroll
                .scroll_to_item(row.unwrap_or(0), ScrollStrategy::Center);
            self.edit(id, if named { Part::Key } else { Part::Value }, window, cx);
        }
    }

    fn remove(&mut self, id: &str, cx: &mut Context<Self>) {
        self.editing = None;
        if let Some(field) = self.field(id).cloned() {
            let range = removal(&self.text(cx), &field, self.format);
            self.replace(range, String::new(), cx);
        }
    }

    fn show_text(&self, at: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.upgrade() else {
            return;
        };
        window.defer(cx, move |window, cx| {
            editor.update(cx, |editor, cx| {
                editor.set_form(false, cx);
                if let Some(at) = at {
                    editor.select(vec![Selection::caret(at)], Reveal::Center, cx);
                }
                window.focus(&editor.focus);
            })
        });
    }

    fn render_rows(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(fields) = &self.fields else {
            return Vec::new();
        };
        range
            .filter_map(|row| Some(self.render_field(row, fields.get(*self.shown.get(row)?)?, cx)))
            .collect()
    }

    fn editing(&self, id: &str, part: Part) -> Option<Entity<TextInput>> {
        self.editing
            .as_ref()
            .filter(|editing| editing.id == id && editing.part == part)
            .map(|editing| editing.input.clone())
    }

    fn render_field(&self, row: usize, field: &Field, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        let id = field.id.clone();
        let group = SharedString::from(format!("field-{row}"));
        let indent = px(18. * field.depth as f32);
        let hidden = is_secret(&field.key) && !self.visible.contains(&id);
        let item = |name: &'static str, icon: IconName, tip: &'static str| {
            IconButton::new((name, row), icon)
                .size(ButtonSize::Compact)
                .icon_size(IconSize::XSmall)
                .tooltip(tip)
        };
        let base = h_flex()
            .id(("field", row))
            .group(group.clone())
            .w_full()
            .h(ui::fit(38., 30.))
            .px_4()
            .gap_3();
        let removed = id.clone();
        let delete = item("field-delete", IconName::Trash, "Delete")
            .on_click(cx.listener(move |this, _, _, cx| this.remove(&removed, cx)));
        if let Value::Group { array, count, .. } = &field.value {
            let open = !self.closed.contains(&id);
            let (toggled, parent) = (id.clone(), id.clone());
            let section = field.depth == 0;
            let deletable = field.key_range.is_some() && self.format != Format::Env;
            return base
                .cursor_pointer()
                .rounded_md()
                .hover(|style| style.bg(colors.element_hover))
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .pl(indent)
                        .gap_2()
                        .child(
                            Icon::new(if open {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .size(IconSize::XSmall),
                        )
                        .child(
                            Icon::new(if *array {
                                IconName::List
                            } else {
                                IconName::Braces
                            })
                            .size(IconSize::Small)
                            .color(Color::Accent),
                        )
                        .child(
                            Label::new(if field.key_range.is_none() && *array {
                                format!("Item {}", field.key)
                            } else {
                                field.key.clone()
                            })
                            .map(|label| {
                                if section {
                                    label.semibold()
                                } else {
                                    label.medium()
                                }
                            }),
                        )
                        .child(
                            Label::new(format!(
                                "{count} {}",
                                if *count == 1 { "field" } else { "fields" }
                            ))
                            .size(LabelSize::XSmall)
                            .color(Color::Placeholder),
                        ),
                )
                .child(
                    h_flex()
                        .invisible()
                        .group_hover(group, |style| style.visible())
                        .child(
                            item("field-add", IconName::Plus, "Add a field here").on_click(
                                cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.add(Some(parent.clone()), window, cx)
                                }),
                            ),
                        )
                        .when(deletable, |this| this.child(delete)),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.closed.remove(&toggled) {
                        this.closed.insert(toggled.clone());
                    }
                    this.filter(cx);
                }))
                .into_any_element();
        }
        let key = match self.editing(&id, Part::Key) {
            Some(input) => div().w_full().child(input).into_any_element(),
            None => {
                let renamed = id.clone();
                let label = if field.key_range.is_none() {
                    format!("Item {}", field.key)
                } else {
                    field.key.clone()
                };
                let editable = field.key_range.is_some();
                div()
                    .id(("field-key", row))
                    .min_w_0()
                    .font_mono(cx)
                    .text_size(LabelSize::Small.px())
                    .text_color(if editable {
                        colors.text
                    } else {
                        colors.text_muted
                    })
                    .ellipsis(label)
                    .when(editable, |this| {
                        this.cursor_text()
                            .tooltip(Tooltip::text("Click to rename"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.edit(renamed.clone(), Part::Key, window, cx)
                            }))
                    })
                    .into_any_element()
            }
        };
        let boxed = |text: String, color: Hsla| {
            div()
                .w_full()
                .h(ui::fit(28., 23.))
                .px_2p5()
                .flex()
                .items_center()
                .rounded_md()
                .border_1()
                .border_color(colors.border_variant)
                .bg(colors.input)
                .font_mono(cx)
                .text_size(LabelSize::Small.px())
                .text_color(color)
                .child(div().w_full().min_w_0().ellipsis(text))
        };
        let copied = match &field.value {
            Value::Text(text, _) | Value::Number(text) | Value::Fixed(text) => text.clone(),
            Value::Bool(on) => on.to_string(),
            _ => String::new(),
        };
        let value =
            match (&field.value, self.editing(&id, Part::Value)) {
                (_, Some(input)) => div().w_full().child(input).into_any_element(),
                (Value::Bool(on), _) => {
                    let (on, range) = (*on, field.range.clone());
                    let upper = self.text_case(&range, cx);
                    h_flex()
                        .gap_2()
                        .child(Switch::new(("field-switch", row), on).on_click(cx.listener(
                            move |this, _, _, cx| {
                                let text = if upper {
                                    if on { "False" } else { "True" }
                                } else if on {
                                    "false"
                                } else {
                                    "true"
                                };
                                this.replace(range.clone(), text.into(), cx)
                            },
                        )))
                        .child(
                            Label::new(if on { "true" } else { "false" })
                                .size(LabelSize::Small)
                                .color(Color::Muted)
                                .mono(),
                        )
                        .into_any_element()
                }
                (Value::Fixed(text), _) => {
                    let at = field.range.start;
                    boxed(text.clone(), colors.text_muted)
                        .id(("field-fixed", row))
                        .cursor_pointer()
                        .tooltip(Tooltip::text(
                            "Several lines or a special value. Click to edit it in the text.",
                        ))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.show_text(Some(at), window, cx)
                        }))
                        .into_any_element()
                }
                (value, _) => {
                    let (text, color) = match value {
                        Value::Text(text, _) if text.is_empty() => {
                            ("empty".into(), colors.text_placeholder)
                        }
                        Value::Text(_, _) if hidden => ("••••••••••••".into(), colors.text_muted),
                        Value::Text(text, _) => (text.clone(), colors.text),
                        Value::Number(text) => (text.clone(), cx.theme().syntax.number),
                        _ => ("null".into(), colors.text_placeholder),
                    };
                    let edited = id.clone();
                    boxed(text, color)
                        .id(("field-value", row))
                        .cursor_text()
                        .hover(|style| style.border_color(colors.border))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.edit(edited.clone(), Part::Value, window, cx)
                        }))
                        .into_any_element()
                }
            };
        let revealed = id.clone();
        base.child(
            div()
                .w(relative(0.34))
                .flex_none()
                .min_w_0()
                .pl(indent)
                .child(key),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .max_w(rems_from_px(680.))
                .child(value),
        )
        .child(
            h_flex()
                .flex_none()
                .w(rems_from_px(72.))
                .invisible()
                .group_hover(group, |style| style.visible())
                .when(is_secret(&field.key), |this| {
                    this.child(
                        item(
                            "field-reveal",
                            if hidden {
                                IconName::Eye
                            } else {
                                IconName::EyeOff
                            },
                            if hidden { "Show" } else { "Hide" },
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.visible.remove(&revealed) {
                                this.visible.insert(revealed.clone());
                            }
                            cx.notify();
                        })),
                    )
                })
                .child(item("field-copy", IconName::Copy, "Copy value").on_click(
                    move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))
                    },
                ))
                .child(delete),
        )
        .into_any_element()
    }

    fn text_case(&self, range: &Range<usize>, cx: &App) -> bool {
        self.editor.upgrade().is_some_and(|editor| {
            editor
                .read(cx)
                .buffer
                .char_after(range.start)
                .is_some_and(char::is_uppercase)
        })
    }

    fn undo(&self, redo: bool, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.upgrade() {
            editor.update(cx, |editor, cx| editor.step_history(redo, cx));
        }
    }
}

impl Render for FormView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync(cx);
        let colors = cx.theme().colors;
        let count = self.shown.len();
        let total = self
            .fields
            .iter()
            .flatten()
            .filter(|field| !matches!(field.value, Value::Group { .. }))
            .count();
        let kind = match self.format {
            Format::Env => "variables",
            _ => "fields",
        };
        let root = v_flex()
            .key_context("Form")
            .track_focus(&self.focus)
            .size_full()
            .bg(colors.editor)
            .on_action(cx.listener(|this, _: &NextField, window, cx| this.step(false, window, cx)))
            .on_action(
                cx.listener(|this, _: &PreviousField, window, cx| this.step(true, window, cx)),
            )
            .on_action(cx.listener(|this, _: &crate::editor::Find, window, cx| {
                if this.fields.is_some() {
                    this.search.read(cx).focus(window)
                } else {
                    cx.propagate()
                }
            }))
            .on_action(cx.listener(|this, _: &UndoField, _, cx| this.undo(false, cx)))
            .on_action(cx.listener(|this, _: &RedoField, _, cx| this.undo(true, cx)))
            .on_action(cx.listener(|this, _: &Cancel, window, cx| {
                this.editing = None;
                window.focus(&this.focus);
                cx.notify();
            }));
        if self.fields.is_none() {
            return root.child(
                EmptyState::new(
                    IconName::AlertTriangle,
                    "This file can't be shown as a form",
                    "It has a syntax error or is too large. Fix it in the text and come back.",
                )
                .action(
                    Button::new("form-text", "Edit the text")
                        .style(ButtonStyle::Filled)
                        .size(ButtonSize::Compact)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.show_text(None, window, cx)),
                        ),
                ),
            );
        }
        root.child(
            h_flex()
                .flex_none()
                .h(ui::density_rems(44., 34., cx))
                .px_4()
                .gap_3()
                .border_b_1()
                .border_color(colors.border_variant)
                .child(div().w(rems_from_px(300.)).child(self.search.clone()))
                .child(
                    Label::new(format!("{total} {kind}"))
                        .size(LabelSize::XSmall)
                        .color(Color::Placeholder),
                )
                .child(div().flex_1())
                .child(
                    Button::new(
                        "form-add",
                        if self.format == Format::Env {
                            "Add variable"
                        } else {
                            "Add field"
                        },
                    )
                    .icon(IconName::Plus)
                    .size(ButtonSize::Compact)
                    .on_click(cx.listener(|this, _, window, cx| this.add(None, window, cx))),
                ),
        )
        .child(if count == 0 {
            EmptyState::new(
                IconName::List,
                "Nothing here",
                "Add the first field, or clear the filter.",
            )
            .into_any_element()
        } else {
            uniform_list(
                "form-rows",
                count,
                cx.processor(|this, range: Range<usize>, _, cx| this.render_rows(range, cx)),
            )
            .track_scroll(self.scroll.clone())
            .flex_1()
            .min_h_0()
            .w_full()
            .py_2()
            .into_any_element()
        })
    }
}

pub fn attach(editor: &Entity<Editor>, cx: &mut App) {
    let found = {
        let editor = editor.read(cx);
        editor
            .path
            .as_ref()
            .and_then(|path| format_of(path, editor.buffer.lang))
    };
    let Some(format) = found else {
        return;
    };
    let view = cx.new(|cx| FormView::new(editor, format, cx));
    let large = editor.read(cx).buffer.len() > MAX_FORM;
    editor.update(cx, |editor, cx| {
        let focus = view.read(cx).focus.clone();
        editor.form = Some(crate::editor::Alternate {
            name: "Form",
            view: view.into(),
            focus,
        });
        editor.show_form = !large && crate::settings::flag("form_view", cx);
        cx.emit(EditorEvent::Changed);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str, name: &str) -> (Vec<Field>, Format) {
        let path = Path::new(name);
        let lang = Lang::for_path(path);
        let format = format_of(path, lang).unwrap();
        (fields(text, format, lang).unwrap(), format)
    }

    fn set(text: &str, name: &str, key: &str, value: &str) -> String {
        let (fields, format) = parse(text, name);
        let field = fields
            .iter()
            .find(|field| field.key == key && !matches!(field.value, Value::Group { .. }))
            .unwrap();
        let mut out = text.to_string();
        out.replace_range(field.range.clone(), &encode(value, &field.value, format));
        parse(&out, name);
        out
    }

    fn cut(text: &str, name: &str, key: &str) -> String {
        let (fields, format) = parse(text, name);
        let field = fields
            .iter()
            .find(|field| field.key == key && field.key_range.is_some())
            .unwrap();
        let mut out = text.to_string();
        out.replace_range(removal(text, field, format), "");
        parse(&out, name);
        out
    }

    fn add(text: &str, name: &str, parent: Option<&str>) -> String {
        let (fields, format) = parse(text, name);
        let group = parent.map(|key| fields.iter().find(|field| field.key == key).unwrap());
        let (at, inserted) = insertion(text, group, &fields, format, "k");
        let mut out = text.to_string();
        out.insert_str(at, &inserted);
        parse(&out, name);
        out
    }

    #[test]
    fn env() {
        let text = "APP_NAME=Laravel # name\nAPP_DEBUG=true\n\n# db\nDB_HOST=\"127.0.0.1\"\nDB_PASSWORD='a b'\nEMPTY=\n";
        let (fields, _) = parse(text, ".env");
        let keys: Vec<_> = fields
            .iter()
            .map(|field| (field.key.as_str(), field.depth))
            .collect();
        assert_eq!(
            keys,
            [
                ("APP", 0),
                ("APP_NAME", 1),
                ("APP_DEBUG", 1),
                ("DB", 0),
                ("DB_HOST", 1),
                ("DB_PASSWORD", 1),
                ("EMPTY", 1)
            ]
        );
        assert_eq!(fields[2].value, Value::Bool(true));
        assert_eq!(
            set(text, ".env", "APP_NAME", "My App"),
            text.replace("Laravel #", "\"My App\" #")
        );
        assert_eq!(
            set(text, ".env", "DB_PASSWORD", "c#d"),
            text.replace("'a b'", "'c#d'")
        );
        assert_eq!(
            set(text, ".env.local", "EMPTY", "x"),
            text.replace("EMPTY=", "EMPTY=x")
        );
        assert_eq!(
            cut(text, ".env", "DB_HOST"),
            text.replace("DB_HOST=\"127.0.0.1\"\n", "")
        );
        assert!(add(text, ".env", None).ends_with("EMPTY=\nk=\n"));
        assert!(add(text, ".env", Some("APP")).contains("APP_DEBUG=true\nk=\n\n"));
    }

    #[test]
    fn json() {
        let text = "{\n  // note\n  \"a\": \"x\\ty\",\n  \"n\": 1.5,\n  \"o\": { \"b\": true, \"l\": [1, null] },\n  \"e\": {}\n}\n";
        let (fields, _) = parse(text, "a.json");
        let keys: Vec<_> = fields
            .iter()
            .map(|field| (field.key.as_str(), field.depth))
            .collect();
        assert_eq!(
            keys,
            [
                ("a", 0),
                ("n", 0),
                ("o", 0),
                ("b", 1),
                ("l", 1),
                ("1", 2),
                ("2", 2),
                ("e", 0)
            ]
        );
        assert_eq!(fields[0].value, Value::Text("x\ty".into(), Quote::Double));
        assert_eq!(
            set(text, "a.json", "a", "q\"z"),
            text.replace("x\\ty", "q\\\"z")
        );
        assert_eq!(set(text, "a.json", "n", "2"), text.replace("1.5", "2"));
        assert_eq!(
            set(text, "a.json", "n", "two"),
            text.replace("1.5", "\"two\"")
        );
        assert_eq!(cut(text, "a.json", "e"), text.replace(",\n  \"e\": {}", ""));
        assert_eq!(cut(text, "a.json", "b"), text.replace("\"b\": true, ", ""));
        assert_eq!(
            add(text, "a.json", None),
            text.replace("{}\n", "{},\n  \"k\": \"\"\n")
        );
        assert_eq!(
            add(text, "a.json", Some("e")),
            text.replace("{}", "{\"k\": \"\"}")
        );
        assert_eq!(
            add(text, "a.json", Some("l")),
            text.replace("null]", "null, \"\"]")
        );
        assert_eq!(add("{}", "a.json", None), "{\n  \"k\": \"\"\n}");
    }

    #[test]
    fn yaml() {
        let text = "# top\nname: app\nports:\n  - 80\n  - \"443\"\nweb:\n  image: 'php:8'\n  debug: false\n  empty:\nlast: 1\n";
        let (fields, _) = parse(text, "a.yml");
        let keys: Vec<_> = fields
            .iter()
            .map(|field| (field.key.as_str(), field.depth))
            .collect();
        assert_eq!(
            keys,
            [
                ("name", 0),
                ("ports", 0),
                ("1", 1),
                ("2", 1),
                ("web", 0),
                ("image", 1),
                ("debug", 1),
                ("empty", 1),
                ("last", 0)
            ]
        );
        assert_eq!(
            set(text, "a.yml", "name", "true"),
            text.replace("name: app", "name: \"true\"")
        );
        assert_eq!(
            set(text, "a.yml", "name", "my app"),
            text.replace("name: app", "name: my app")
        );
        assert_eq!(
            set(text, "a.yml", "image", "it's"),
            text.replace("php:8", "it''s")
        );
        assert_eq!(
            cut(text, "a.yml", "debug"),
            text.replace("  debug: false\n", "")
        );
        assert_eq!(cut(text, "a.yml", "web").lines().count(), 6);
        assert_eq!(
            add(text, "a.yml", Some("ports")),
            text.replace("\"443\"\n", "\"443\"\n  - \"\"\n")
        );
        assert_eq!(
            add(text, "a.yml", Some("web")),
            text.replace("  empty:\n", "  empty:\n  k: \"\"\n")
        );
        assert_eq!(
            add(text, "a.yml", None),
            format!("{text}k: \"\"\n").replace("1\nk: \"\"\n", "1\nk: \"\"\n")
        );
    }

    #[test]
    fn toml() {
        let text = "title = \"x\"\n\n[package]\nname = \"a\" # c\nedition = 2024\ntags = [\"p\", \"q\"]\n\n[dependencies]\nserde = { version = \"1\", default = true }\n";
        let (fields, _) = parse(text, "Cargo.toml");
        assert_eq!(fields.iter().filter(|field| field.depth == 0).count(), 3);
        assert_eq!(
            set(text, "a.toml", "edition", "2027"),
            text.replace("2024", "2027")
        );
        assert_eq!(
            set(text, "a.toml", "version", "2"),
            text.replace("\"1\"", "\"2\"")
        );
        assert_eq!(
            cut(text, "a.toml", "name"),
            text.replace("name = \"a\" # c\n", "")
        );
        assert_eq!(
            add(text, "a.toml", Some("package")),
            text.replace("\"q\"]\n", "\"q\"]\nk = \"\"\n")
        );
        assert_eq!(
            add(text, "a.toml", Some("serde")),
            text.replace("true }", "true, k = \"\" }")
        );
        assert_eq!(
            add(text, "a.toml", None),
            text.replace("\"x\"\n", "\"x\"\nk = \"\"\n")
        );
    }

    #[test]
    fn json_with_comments() {
        let text = "// {a}\n// \"b\"\n{\n  // c, }\n  \"lsp\": {\n    /* ñ */\n    \"ols\": [\n      { \"name\": \"x // y\", \"path\": \"../y\" }, // z\n    ],\n    // \"q\": 1,\n  },\n}\n";
        let (fields, _) = parse(text, "a.jsonc");
        assert_eq!(fields.len(), 5);
        assert_eq!(fields[3].value, Value::Text("x // y".into(), Quote::Double));
        assert_eq!(set(text, "a.jsonc", "path", "z"), text.replace("../y", "z"));
        let (left, _) = parse(&add(text, "a.jsonc", None), "a.jsonc");
        assert_eq!(left.len(), 6);
        assert_eq!(
            add("// {a}\n{\n  // b\n}\n", "a.jsonc", None),
            "// {a}\n{\n  \"k\": \"\"\n\n  // b\n}\n"
        );
        assert!(parse("// a\n// b\n", "a.jsonc").0.is_empty());
    }

    #[test]
    fn broken_files_have_no_form() {
        let lang = Lang::for_path("a.json".as_ref());
        assert!(fields("{\"a\": }", Format::Json, lang).is_none());
    }
}
