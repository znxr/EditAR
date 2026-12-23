use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::{
    agent::agents, commands, editor::syntax::Lang, language::lsp::SERVERS,
    language::options as server_options, language::store, language::tools::TOOLS, settings,
};

const ABOUT: &str = include_str!("settings_schema.txt");
const PER_LANGUAGE: [&str; 4] = ["format_on_save", "trim_on_save", "final_newline", "indent"];

static SCHEMA: Mutex<Option<Arc<Value>>> = Mutex::new(None);

pub fn current() -> Option<Arc<Value>> {
    SCHEMA.lock().ok()?.clone()
}

fn kind(value: &Value) -> Value {
    match value {
        Value::Bool(_) => json!("boolean"),
        Value::Number(_) => json!("number"),
        Value::String(_) => json!("string"),
        Value::Array(_) => json!("array"),
        Value::Object(_) => json!("object"),
        Value::Null => json!(["number", "null"]),
    }
}

fn strict(properties: Value, rest: Value) -> Value {
    json!({ "type": "object", "properties": properties, "additionalProperties": rest })
}

pub struct Names {
    themes: Vec<String>,
    agents: Vec<String>,
    projects: Vec<String>,
}

pub fn names(root: Option<&std::path::Path>, cx: &gpui::App) -> Names {
    let recents = settings::state()["recents"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|path| path.as_str().map(str::to_string))
        .collect::<Vec<_>>();
    let mut projects: Vec<String> = root
        .map(|root| root.to_string_lossy().into_owned())
        .into_iter()
        .collect();
    projects.extend(
        recents
            .into_iter()
            .filter(|path| root.is_none_or(|root| root.to_string_lossy() != path.as_str())),
    );
    Names {
        themes: theme::themes(cx)
            .into_iter()
            .map(|meta| meta.name.to_string())
            .collect(),
        agents: agents::names(cx),
        projects,
    }
}

pub fn build(names: &Names, options: bool) {
    let defaults = settings::defaults();
    let languages: Vec<&str> = Lang::all().map(|lang| lang.id).collect();
    let mut all = serde_json::Map::new();
    for line in ABOUT.lines() {
        let mut parts = line.splitn(3, '|');
        let (Some(key), Some(choices), Some(about)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let mut one =
            json!({ "type": kind(&defaults[key]), "description": about, "default": defaults[key] });
        let list: Vec<String> = match (key, choices) {
            ("theme", _) => names.themes.clone(),
            (_, "@agents") => names.agents.clone(),
            (_, "@accents") => theme::Accent::ALL
                .iter()
                .map(|accent| accent.label().to_string())
                .collect(),
            (_, "") => Vec::new(),
            (_, choices) => choices.split(';').map(str::to_string).collect(),
        };
        if !list.is_empty() {
            one["enum"] = json!(list);
        }
        all.insert(key.into(), one);
    }
    let servers: Vec<String> = SERVERS
        .iter()
        .map(|def| def.name.to_string())
        .chain(store::extras().into_iter().map(|(name, _)| name))
        .collect();
    let each = |keys: Vec<String>, value: Value| {
        Value::Object(keys.into_iter().map(|key| (key, value.clone())).collect())
    };
    let own = Value::Object(
        PER_LANGUAGE
            .iter()
            .map(|key| (key.to_string(), all[*key].clone()))
            .collect(),
    );
    let ids = json!({ "type": "array", "items": { "type": "string", "enum": languages } });
    let inside = [
        (
            "languages",
            strict(
                each(
                    languages.iter().map(|id| id.to_string()).collect(),
                    strict(own, json!(false)),
                ),
                json!(false),
            ),
        ),
        (
            "associations",
            json!({ "type": "object", "additionalProperties": { "type": "string", "enum": languages } }),
        ),
        (
            "exclude",
            json!({ "type": "array", "items": { "type": "string" } }),
        ),
        (
            "servers",
            strict(
                each(
                    servers,
                    json!({ "type": "boolean", "default": false, "description": "false turns it off" }),
                ),
                json!({ "type": "boolean" }),
            ),
        ),
        (
            "tools",
            strict(
                each(
                    TOOLS.iter().map(|tool| tool.name.to_string()).collect(),
                    ids,
                ),
                json!(true),
            ),
        ),
        (
            "agents",
            json!({ "type": "object", "additionalProperties": { "type": "array", "items": { "type": "string" } } }),
        ),
        (
            "tickets",
            each(
                ["github", "jira", "trello"].map(String::from).to_vec(),
                json!(true),
            ),
        ),
        (
            "own_languages",
            json!({ "type": "object", "additionalProperties": { "type": "object", "required": ["files"], "properties": {
            "files": { "type": "array", "items": { "type": "string" }, "description": "How its files end, like .zeb" },
            "like": { "type": ["string", "null"], "description": "Language with the same colours, like Rust" },
            "comment": { "type": "string", "description": "What a comment starts with, or its start and end with a space between" },
            "keywords": { "type": "string", "description": "Words to highlight, with spaces, when like is not set" },
            "server": { "type": "string", "description": "Command of its language server" },
        } } }),
        ),
        (
            "mcp",
            json!({ "type": "object", "additionalProperties": { "type": "object", "properties": {
            "command": { "type": "string", "description": "Program to run" },
            "args": { "type": "array", "items": { "type": "string" } },
            "env": { "type": "object", "description": "An empty value is read from the keychain" },
            "url": { "type": "string", "description": "Address of a service on the web" },
            "headers": { "type": "object", "description": "An empty value is read from the keychain" },
            "off": { "type": "boolean", "default": false },
        } } }),
        ),
        (
            "custom_commands",
            json!({ "type": "array", "items": { "type": "object", "required": ["name", "kind", "run"], "properties": {
            "name": { "type": "string", "description": "Title in the palette" },
            "kind": { "type": "string", "enum": commands::KINDS.map(|(kind, ..)| kind), "description": "terminal, quiet (in the background), agent, open (a link or file) or editar (palette commands)" },
            "run": { "type": "string", "description": format!("What it does. It can use {}", commands::SLOTS) },
            "key": { "type": "string", "description": "Shortcut, like ctrl-alt-d" },
            "confirm": { "type": "boolean", "default": false, "description": "Ask before running it" },
        } } }),
        ),
        (
            "projects",
            strict(
                each(
                    names.projects.clone(),
                    json!({ "$ref": "#/definitions/settings" }),
                ),
                json!({ "$ref": "#/definitions/settings" }),
            ),
        ),
        (
            "server_settings",
            if options {
                server_options::schema()
            } else {
                json!({ "type": "object" })
            },
        ),
    ];
    for (key, mut value) in inside {
        value["description"] = all[key]["description"].clone();
        value["default"] = defaults[key].clone();
        all.insert(key.into(), value);
    }
    let whole = json!({ "type": "object", "properties": all, "additionalProperties": false, "definitions": { "settings": { "type": "object", "properties": all, "additionalProperties": false } } });
    if let Ok(mut place) = SCHEMA.lock() {
        *place = Some(Arc::new(whole));
    }
}

struct Frame {
    object: bool,
    key: Option<String>,
    value: bool,
    keys: Vec<String>,
}

pub struct Spot {
    path: Vec<String>,
    key: bool,
    keys: Vec<String>,
    pub start: usize,
}

pub fn spot(text: &str, at: usize) -> Option<Spot> {
    let mut stack: Vec<Frame> = Vec::new();
    let mut chars = text[..at].char_indices().peekable();
    let mut open = None;
    let mut word = at;
    while let Some((ix, c)) = chars.next() {
        if !(c.is_alphanumeric() || c == '_') {
            word = at;
        } else if word == at {
            word = ix;
        }
        match c {
            '"' => {
                let mut string = String::new();
                let mut closed = false;
                while let Some((_, next)) = chars.next() {
                    match next {
                        '"' => {
                            closed = true;
                            break;
                        }
                        '\\' => string.extend(chars.next().map(|(_, c)| c)),
                        c => string.push(c),
                    }
                }
                if !closed {
                    open = Some(ix + 1);
                    break;
                }
                if let Some(frame) = stack
                    .last_mut()
                    .filter(|frame| frame.object && !frame.value)
                {
                    frame.keys.push(string.clone());
                    frame.key = Some(string);
                }
            }
            '/' if chars.peek().is_some_and(|(_, next)| *next == '/') => {
                if chars.by_ref().all(|(_, c)| c != '\n') {
                    return None;
                }
            }
            '{' | '[' => stack.push(Frame {
                object: c == '{',
                key: None,
                value: false,
                keys: Vec::new(),
            }),
            '}' | ']' => drop(stack.pop()),
            ':' => stack
                .iter_mut()
                .last()
                .into_iter()
                .for_each(|frame| frame.value = true),
            ',' => stack
                .iter_mut()
                .last()
                .into_iter()
                .for_each(|frame| (frame.value, frame.key) = (false, None)),
            _ => {}
        }
    }
    let last = stack.last()?;
    if last.object && !last.value && open.is_none() && last.key.is_some() {
        return None;
    }
    let key = last.object && !last.value;
    let mut path: Vec<String> = stack[..stack.len() - 1]
        .iter()
        .map(|frame| frame.key.clone().unwrap_or("*".into()))
        .collect();
    path.extend(if key {
        None
    } else {
        Some(last.key.clone().unwrap_or("*".into()))
    });
    let mut keys = last.keys.clone();
    if key {
        let mut depth = 0;
        let rest = &text[at..];
        for (ix, c) in rest.char_indices() {
            match c {
                '{' | '[' => depth += 1,
                '}' | ']' if depth == 0 => break,
                '}' | ']' => depth -= 1,
                ':' if depth == 0 => keys.extend(
                    rest[..ix]
                        .trim_end()
                        .strip_suffix('"')
                        .and_then(|text| text.rsplit('"').next())
                        .map(str::to_string),
                ),
                _ => {}
            }
        }
    }
    Some(Spot {
        path,
        key,
        keys,
        start: open.unwrap_or(word),
    })
}

fn follow<'a>(schema: &'a Value, one: &'a Value) -> &'a Value {
    one["$ref"]
        .as_str()
        .and_then(|place| schema.pointer(place.trim_start_matches('#')))
        .unwrap_or(one)
}

fn starter(schema: &Value, one: &Value) -> String {
    let one = follow(schema, one);
    let escape = |text: &str| {
        text.replace('\\', "\\\\")
            .replace('$', "\\$")
            .replace('}', "\\}")
    };
    let of = |kind: &str| {
        one["type"] == kind
            || one["type"]
                .as_array()
                .is_some_and(|all| all.iter().any(|one| one == kind))
    };
    match &one["default"] {
        Value::String(text) => format!("\"${{1:{}}}\"", escape(text)),
        value @ (Value::Bool(_) | Value::Number(_)) => format!("${{1:{value}}}"),
        _ if of("array") => "[$1]".into(),
        _ if of("object") || one["properties"].is_object() => "{\n\t$1\n}".into(),
        _ if of("boolean") => "${1:true}".into(),
        _ if of("string") => "\"$1\"".into(),
        _ => "$1".into(),
    }
}

pub fn suggest(schema: &Value, spot: &Spot) -> Vec<Value> {
    let place = spot
        .path
        .iter()
        .try_fold(follow(schema, schema), |now, key| {
            let next = if key == "*" && now["items"].is_object() {
                &now["items"]
            } else {
                now["properties"]
                    .get(key)
                    .unwrap_or(&now["additionalProperties"])
            };
            next.is_object().then(|| follow(schema, next))
        });
    let Some(place) = place else {
        return Vec::new();
    };
    if spot.key {
        let all = place["properties"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(key, _)| !spot.keys.contains(key));
        return all.map(|(key, one)| json!({ "label": key, "kind": 10, "detail": one["description"], "editar": "key", "value": starter(schema, one) })).collect();
    }
    let mut values: Vec<Value> = place["enum"].as_array().cloned().unwrap_or_default();
    if place["type"] == "boolean" {
        values = vec![json!(true), json!(false)];
    }
    values.into_iter().map(|value| json!({ "label": value.as_str().map_or_else(|| value.to_string(), str::to_string), "kind": 12, "detail": if value == place["default"] { "Default" } else { "" }, "editar": "value", "value": value.to_string() })).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(text: &str) -> Vec<String> {
        let at = text.find('|').unwrap();
        let schema = current().unwrap();
        spot(&text.replace('|', ""), at)
            .map(|spot| suggest(&schema, &spot))
            .unwrap_or_default()
            .into_iter()
            .map(|item| item["label"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn suggests_settings() {
        build(
            &Names {
                themes: vec!["Midnight".into()],
                agents: vec!["Codex".into()],
                projects: vec!["/a".into()],
            },
            false,
        );
        let schema = current().unwrap();
        let listed = schema["properties"].as_object().unwrap();
        for (key, _) in settings::defaults().as_object().unwrap() {
            assert!(
                listed
                    .get(key)
                    .is_some_and(|one| one["description"].is_string()),
                "{key} has no description"
            );
        }
        assert_eq!(
            listed.len(),
            settings::defaults().as_object().unwrap().len()
        );
        for (key, one) in listed {
            assert!(
                one["enum"].is_null()
                    || one["default"].is_null()
                    || key == "agent"
                    || one["enum"].as_array().unwrap().contains(&one["default"]),
                "{key}"
            );
        }
        let top = labels("{\n \"theme\": \"x\",\n \"|\"\n \"ai\": true }");
        assert!(
            top.contains(&"minimap".into())
                && !top.contains(&"theme".into())
                && !top.contains(&"ai".into())
        );
        assert_eq!(labels("{ \"density\": \"|\" }"), ["Comfortable", "Compact"]);
        assert_eq!(labels("{ \"ai\": t|"), ["true", "false"]);
        assert_eq!(
            labels("{ \"projects\": { \"/a\": { \"theme\": \"|"),
            ["Midnight"]
        );
        assert!(labels("{ \"projects\": { \"/other\": { \"|").contains(&"minimap".into()));
        assert_eq!(labels("{ \"projects\": { \"|"), ["/a"]);
        assert_eq!(labels("{ \"languages\": { \"php\": { \"|").len(), 4);
        assert!(labels("{ \"tools\": { \"pint\": [\"|").contains(&"php".into()));
        assert_eq!(
            labels("{ \"custom_commands\": [{ \"name\": \"a\", \"|")[0],
            "kind"
        );
        assert!(labels("{ \"theme\"|").is_empty() && labels("// \"|").is_empty());
    }
}
