use std::{collections::HashMap, path::Path, time::Duration};

use futures::{FutureExt, future::join_all};
use gpui::{Subscription, Task};
use serde_json::{Map, Value, json};
use ui::{Switch, prelude::*};

use crate::{
    api::shell_words,
    language::rpc::{Framing, Rpc},
    os, settings, web,
};

const KNOWN: [(&str, &str, &str); 5] = [
    (
        "Playwright",
        "npx -y @playwright/mcp@latest",
        "Opens your site in a browser and tries it",
    ),
    (
        "Context7",
        "https://mcp.context7.com/mcp",
        "Up-to-date docs of your libraries",
    ),
    (
        "Sentry",
        "npx -y mcp-remote https://mcp.sentry.dev/mcp",
        "Errors of your app in production",
    ),
    (
        "Atlassian",
        "npx -y mcp-remote https://mcp.atlassian.com/v1/mcp",
        "Jira and Confluence",
    ),
    (
        "Notion",
        "npx -y mcp-remote https://mcp.notion.com/mcp",
        "Your pages and databases",
    ),
];
const SECRET: [&str; 2] = ["env", "headers"];
const WAIT: Duration = Duration::from_secs(120);

fn name_of(spec: &Value) -> String {
    let args = spec["args"].as_array().into_iter().flatten();
    let mut words = args.filter_map(Value::as_str);
    let link = |text: &str| text.starts_with("http");
    let address = spec["url"]
        .as_str()
        .or_else(|| words.clone().find(|word| link(word)));
    let name = match address {
        Some(url) => {
            let host = url.split('/').nth(2).unwrap_or(url);
            let host = host.split(':').next().unwrap_or(host);
            let parts: Vec<_> = host.split('.').collect();
            parts[parts.len().saturating_sub(2)]
        }
        None => {
            let command = spec["command"].as_str().unwrap_or_default();
            let package = words
                .find(|word| !word.starts_with('-') && !["run", "exec", "dlx"].contains(word))
                .unwrap_or(command);
            let (scope, name) = package.rsplit_once('/').unwrap_or(("", package));
            let name = name.split('@').next().unwrap_or(name);
            if name == "mcp" {
                scope.trim_start_matches('@')
            } else {
                name
            }
        }
    };
    let name = name
        .trim_start_matches("mcp-")
        .trim_start_matches("server-")
        .trim_end_matches("-server")
        .trim_end_matches("-mcp");
    if name.is_empty() { "service" } else { name }.to_string()
}

pub fn read(text: &str) -> Result<Vec<(String, Value)>, &'static str> {
    let text = text.trim();
    if text.is_empty() {
        return Err("Paste a link, a command or the JSON from its page.");
    }
    if text.starts_with("https://")
        || text.starts_with("http://localhost")
        || text.starts_with("http://127.0.0.1")
    {
        let spec = json!({ "url": text });
        return Ok(vec![(name_of(&spec), spec)]);
    }
    if text.starts_with("http://") {
        return Err("That link is not safe: it has to start with https.");
    }
    if !text.starts_with('{') && !text.starts_with('"') {
        let mut words = shell_words(text).into_iter();
        let spec = json!({ "command": words.next(), "args": words.collect::<Vec<_>>() });
        return Ok(vec![(name_of(&spec), spec)]);
    }
    let whole = if text.starts_with('"') {
        format!("{{{text}}}")
    } else {
        text.into()
    };
    let value = settings::parse(&whole)
        .map_err(|_| "That JSON is not complete. Copy it again, with every bracket.")?;
    let inside = ["mcpServers", "servers", "context_servers", "mcp"]
        .iter()
        .find_map(|key| value.get(key))
        .unwrap_or(&value);
    let is_spec = |value: &Value| value["command"].is_string() || value["url"].is_string();
    let clean = |value: &Value| {
        let mut spec = Map::new();
        for key in ["command", "args", "env", "url", "headers"] {
            if let Some(part) = value.get(key) {
                spec.insert(key.into(), part.clone());
            }
        }
        Value::Object(spec)
    };
    let found: Vec<_> = if is_spec(inside) {
        vec![(name_of(inside), clean(inside))]
    } else {
        let all = inside.as_object().into_iter().flatten();
        all.filter(|(_, spec)| is_spec(spec))
            .map(|(name, spec)| (name.clone(), clean(spec)))
            .collect()
    };
    if found.is_empty() {
        return Err("There is no service in that JSON: it needs a “command” or a “url”.");
    }
    Ok(found)
}

fn hide(spec: &mut Value) -> Value {
    let mut secret = json!({});
    for part in SECRET {
        for (key, value) in spec[part].as_object_mut().into_iter().flatten() {
            if value.as_str().is_some_and(|value| !value.is_empty()) {
                secret[part][key] = value.take();
                *value = json!("");
            }
        }
        if spec[part].is_null()
            && let Some(spec) = spec.as_object_mut()
        {
            spec.remove(part);
        }
    }
    secret
}

fn show(spec: &mut Value, secret: &Value) {
    for part in SECRET {
        let own = spec.get_mut(part).and_then(Value::as_object_mut);
        for (key, value) in own.into_iter().flatten() {
            if value == "" && !secret[part][key].is_null() {
                *value = secret[part][key].clone();
            }
        }
    }
}

fn pairs(value: &Value) -> Vec<(String, String)> {
    let all = value.as_object().into_iter().flatten();
    all.filter_map(|(key, value)| Some((key.clone(), value.as_str()?.to_string())))
        .collect()
}

fn command(spec: &Value) -> Option<Vec<String>> {
    let program = spec["command"].as_str()?;
    let program = os::on_path(program).map_or(program.to_string(), |path| {
        path.to_string_lossy().into_owned()
    });
    let args = spec["args"].as_array().into_iter().flatten();
    Some(
        [program]
            .into_iter()
            .chain(args.filter_map(|arg| arg.as_str().map(str::to_string)))
            .collect(),
    )
}

fn for_agent(name: &str, spec: &Value) -> Option<Value> {
    let named = |part: &str| -> Vec<_> {
        let all = pairs(&spec[part]).into_iter();
        all.map(|(name, value)| json!({ "name": name, "value": value }))
            .collect()
    };
    if let Some(url) = spec["url"].as_str() {
        return Some(
            json!({ "type": "http", "name": name, "url": url, "headers": named("headers") }),
        );
    }
    let command = command(spec)?;
    Some(json!({ "name": name, "command": command[0], "args": command[1..], "env": named("env") }))
}

fn place(name: &str) -> String {
    format!("mcp/{name}")
}

fn full(name: &str, spec: &Value, cx: &App) -> Task<Value> {
    let mut spec = spec.clone();
    let hidden = SECRET.iter().any(|part| {
        let mut values = spec[*part].as_object().into_iter().flatten();
        values.any(|(_, value)| value == "")
    });
    if !hidden {
        return Task::ready(spec);
    }
    let secret = web::kept(&place(name), cx);
    cx.background_executor().spawn(async move {
        show(&mut spec, &secret.await);
        spec
    })
}

pub fn for_session(root: &Path, links: bool, cx: &App) -> (Task<Vec<Value>>, Vec<String>) {
    let all = settings::of(root, "mcp", cx);
    let (mut found, mut skipped) = (Vec::new(), Vec::new());
    for (name, spec) in all.as_object().into_iter().flatten() {
        if spec["off"] == true {
            continue;
        }
        if !links && spec["url"].is_string() {
            skipped.push(name.clone());
            continue;
        }
        let (name, spec) = (name.clone(), full(name, spec, cx));
        found.push(async move { for_agent(&name, &spec.await) });
    }
    let found = cx
        .background_executor()
        .spawn(async move { join_all(found).await.into_iter().flatten().collect() });
    (found, skipped)
}

#[derive(Clone, PartialEq)]
enum State {
    Trying,
    Works(usize),
    Login,
    Failed(SharedString),
}

fn hello() -> Value {
    json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "editar", "version": env!("CARGO_PKG_VERSION") } })
}

fn count(reply: &Value) -> State {
    State::Works(reply["tools"].as_array().map_or(0, Vec::len))
}

fn try_link(url: &str, mut headers: Vec<(String, String)>) -> Result<State, String> {
    headers.push(("Content-Type".into(), "application/json".into()));
    headers.push((
        "Accept".into(),
        "application/json, text/event-stream".into(),
    ));
    let ask = |method: &str, params: Value, id: Option<u8>, headers: &[(String, String)]| {
        let mut body = json!({ "jsonrpc": "2.0", "method": method, "params": params });
        if let Some(id) = id {
            body["id"] = json!(id);
        }
        web::call("POST", url, headers, Some(&body))
    };
    let first = ask("initialize", hello(), Some(1), &headers)?;
    match first.status {
        200..300 => {}
        401 | 403 => return Ok(State::Login),
        status => return Err(format!("It answered with error {status}")),
    }
    if first.json()["result"].is_null() {
        return Err("That link is not an MCP server".into());
    }
    if let Some(session) = first.header("mcp-session-id") {
        headers.push(("Mcp-Session-Id".into(), session.into()));
    }
    headers.push(("MCP-Protocol-Version".into(), "2025-06-18".into()));
    ask("notifications/initialized", json!({}), None, &headers)?;
    let tools = ask("tools/list", json!({}), Some(2), &headers)?;
    Ok(count(&tools.json()["result"]))
}

fn attempt(spec: Value, cx: &App) -> Task<State> {
    let clock = cx.background_executor().timer(WAIT);
    let work = async move {
        if let Some(url) = spec["url"].as_str() {
            return try_link(url, pairs(&spec["headers"]));
        }
        let command = command(&spec).ok_or("It has no command")?;
        let env = pairs(&spec["env"]);
        let started = Rpc::spawn_with(&command, &os::home(), Framing::Lines, &env);
        let (rpc, mut events) = started.map_err(|error| format!("{}: {error}", command[0]))?;
        let ask = async {
            rpc.request("initialize", hello()).await?;
            rpc.notify("notifications/initialized", json!({}));
            rpc.request("tools/list", json!({})).await
        };
        match ask.await {
            Ok(reply) => Ok(count(&reply)),
            Err(error) => {
                drop(rpc);
                let mut tail = String::new();
                while let Some(event) = futures::StreamExt::next(&mut events).await {
                    if let crate::language::rpc::Incoming::Closed(text) = event {
                        tail = text;
                        break;
                    }
                }
                let mut lines = tail.lines().rev();
                let last = lines.find(|line| !line.trim().is_empty());
                Err(last.map_or(error, |line| line.trim().to_string()))
            }
        }
    };
    cx.background_executor().spawn(async move {
        futures::select_biased! {
            state = Box::pin(work.fuse()) => state.unwrap_or_else(|error: String| State::Failed(error.into())),
            _ = clock.fuse() => State::Failed("It did not answer in two minutes".into()),
        }
    })
}

struct Keys {
    name: String,
    fields: Vec<(&'static str, String, Entity<TextInput>)>,
}

pub struct ServicesView {
    input: Entity<TextInput>,
    issue: Option<SharedString>,
    states: HashMap<String, State>,
    keys: Option<Keys>,
    _subscriptions: [Subscription; 2],
}

impl ServicesView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("Paste a link, a command or the JSON from its page")
                .multiline(10)
                .mono()
        });
        Self {
            _subscriptions: [
                cx.observe_global::<settings::Settings>(|_, cx| cx.notify()),
                cx.observe(&input, |this, _, cx| {
                    this.issue = None;
                    cx.notify();
                }),
            ],
            input,
            issue: None,
            states: HashMap::new(),
            keys: None,
        }
    }

    fn store(name: &str, spec: Option<Value>, cx: &mut App) {
        let mut all = settings::get("mcp", cx);
        match spec {
            Some(spec) => all[name] = spec,
            None => drop(all.as_object_mut().and_then(|all| all.remove(name))),
        }
        settings::set("mcp", all, cx);
    }

    fn add(&mut self, cx: &mut Context<Self>) {
        match read(self.input.read(cx).text()) {
            Ok(found) => {
                self.input.update(cx, |input, cx| input.clear(cx));
                for (name, spec) in found {
                    self.put(name, spec, cx);
                }
            }
            Err(issue) => self.issue = Some(issue.into()),
        }
        cx.notify();
    }

    fn put(&mut self, name: String, mut spec: Value, cx: &mut Context<Self>) {
        let secret = hide(&mut spec);
        let saved = (secret != json!({})).then(|| web::keep(&place(&name), &secret, cx));
        self.states.insert(name.clone(), State::Trying);
        cx.spawn(async move |this, cx| {
            let saved = match saved {
                Some(saved) => saved.await,
                None => Ok(()),
            };
            this.update(cx, |this, cx| match saved {
                Ok(()) => {
                    Self::store(&name, Some(spec), cx);
                    this.attempt(name, cx);
                }
                Err(error) => {
                    this.states.remove(&name);
                    this.issue = Some(error.into());
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn attempt(&mut self, name: String, cx: &mut Context<Self>) {
        let spec = full(&name, &settings::get("mcp", cx)[&name], cx);
        self.states.insert(name.clone(), State::Trying);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let spec = spec.await;
            let Ok(tried) = cx.update(|cx| attempt(spec, cx)) else {
                return;
            };
            let state = tried.await;
            this.update(cx, |this, cx| {
                this.states.insert(name, state);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn edit_keys(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let spec = settings::get("mcp", cx)[&name].clone();
        let mut wanted: Vec<_> = SECRET
            .into_iter()
            .flat_map(|part| {
                pairs(&spec[part])
                    .into_iter()
                    .map(move |(key, _)| (part, key))
            })
            .collect();
        if wanted.is_empty() && spec["url"].is_string() {
            wanted.push(("headers", "Authorization".into()));
        }
        let fields: Vec<_> = wanted
            .into_iter()
            .map(|(part, key)| {
                let hint = if key == "Authorization" {
                    "Bearer …"
                } else {
                    "New value"
                };
                let input = cx.new(|cx| TextInput::new(cx).placeholder(hint).mono().masked());
                (part, key, input)
            })
            .collect();
        if let Some((_, _, first)) = fields.first() {
            first.read(cx).focus(window);
        }
        self.keys = Some(Keys { name, fields });
        cx.notify();
    }

    fn save_keys(&mut self, cx: &mut Context<Self>) {
        let Some(keys) = self.keys.take() else {
            return;
        };
        let spec = full(&keys.name, &settings::get("mcp", cx)[&keys.name], cx);
        let typed: Vec<_> = keys
            .fields
            .into_iter()
            .map(|(part, key, input)| (part, key, input.read(cx).text().trim().to_string()))
            .filter(|(_, _, value)| !value.is_empty())
            .collect();
        cx.spawn(async move |this, cx| {
            let mut spec = spec.await;
            for (part, key, value) in typed {
                spec[part][key] = json!(value);
            }
            this.update(cx, |this, cx| this.put(keys.name, spec, cx))
                .ok();
        })
        .detach();
        cx.notify();
    }

    fn render_service(&self, ix: usize, name: &str, spec: &Value, cx: &mut Context<Self>) -> Div {
        let colors = cx.theme().colors;
        let on = spec["off"] != true;
        let state = self.states.get(name).filter(|_| on);
        let about = spec["url"].as_str().map_or_else(
            || command_text(spec),
            |url| url.trim_start_matches("https://").to_string(),
        );
        let (text, color) = match state {
            None if on => ("On".into(), Color::Muted),
            None => ("Off".into(), Color::Placeholder),
            Some(State::Trying) => ("Trying it…".into(), Color::Accent),
            Some(State::Works(1)) => ("Works, 1 tool".into(), Color::Success),
            Some(State::Works(count)) => (format!("Works, {count} tools").into(), Color::Success),
            Some(State::Login) => ("Asks you to sign in".into(), Color::Warning),
            Some(State::Failed(error)) => (error.clone(), Color::Danger),
        };
        let has_keys = spec["url"].is_string() || spec["env"].is_object();
        let own = |run: fn(&mut Self, String, &mut Window, &mut Context<Self>)| {
            let name = name.to_string();
            cx.listener(move |this, _, window, cx| run(this, name.clone(), window, cx))
        };
        let login = (state == Some(&State::Login)).then(|| {
            h_flex()
                .gap_2()
                .pl(rems_from_px(28.))
                .child(
                    Button::new(("service-login", ix), "Sign in with the browser")
                        .style(ButtonStyle::Filled)
                        .size(ButtonSize::Compact)
                        .on_click(own(|this, name, _, cx| {
                            let url = settings::get("mcp", cx)[&name]["url"].clone();
                            this.put(
                                name,
                                json!({ "command": "npx", "args": ["-y", "mcp-remote", url] }),
                                cx,
                            );
                        })),
                )
                .child(
                    Button::new(("service-key", ix), "Use a key")
                        .size(ButtonSize::Compact)
                        .on_click(own(Self::edit_keys)),
                )
        });
        let keys = self
            .keys
            .as_ref()
            .filter(|keys| keys.name == name)
            .map(|keys| {
                v_flex()
                    .w_full()
                    .pl(rems_from_px(28.))
                    .gap_2()
                    .children(keys.fields.iter().map(|(_, key, input)| {
                        v_flex()
                            .gap_1()
                            .child(
                                Label::new(key.clone())
                                    .size(LabelSize::Small)
                                    .color(Color::Muted),
                            )
                            .child(input.clone())
                    }))
                    .child(
                        Label::new("Saved in the keychain of your system, never in settings.json.")
                            .size(LabelSize::Small)
                            .color(Color::Placeholder),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("keys-save", "Save")
                                    .style(ButtonStyle::Filled)
                                    .size(ButtonSize::Compact)
                                    .on_click(cx.listener(|this, _, _, cx| this.save_keys(cx))),
                            )
                            .child(
                                Button::new("keys-cancel", "Cancel")
                                    .style(ButtonStyle::Ghost)
                                    .size(ButtonSize::Compact)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.keys = None;
                                        cx.notify();
                                    })),
                            ),
                    )
            });
        v_flex()
            .w_full()
            .py(ui::fit(12., 7.))
            .gap_2()
            .border_b_1()
            .border_color(colors.border_variant)
            .child(
                h_flex()
                    .w_full()
                    .gap_3()
                    .child(Icon::new(IconName::Plug).color(if on {
                        Color::Accent
                    } else {
                        Color::Disabled
                    }))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(Label::new(name.to_string()).medium().truncate())
                            .child(
                                Label::new(about)
                                    .size(LabelSize::Small)
                                    .color(Color::Muted)
                                    .mono()
                                    .truncate(),
                            )
                            .child(
                                Label::new(text)
                                    .size(LabelSize::Small)
                                    .color(color)
                                    .truncate(),
                            ),
                    )
                    .when(on, |this| {
                        this.child(
                            Button::new(("service-try", ix), "Try")
                                .size(ButtonSize::Compact)
                                .disabled(state == Some(&State::Trying))
                                .on_click(own(|this, name, _, cx| this.attempt(name, cx))),
                        )
                    })
                    .when(has_keys, |this| {
                        this.child(
                            IconButton::new(("service-keys", ix), IconName::Key)
                                .size(ButtonSize::Compact)
                                .tooltip("Change its keys")
                                .on_click(own(Self::edit_keys)),
                        )
                    })
                    .child(
                        IconButton::new(("service-remove", ix), IconName::Trash)
                            .size(ButtonSize::Compact)
                            .tooltip("Remove")
                            .on_click(own(|this, name, _, cx| {
                                web::forget(&place(&name), cx);
                                this.states.remove(&name);
                                Self::store(&name, None, cx);
                            })),
                    )
                    .child(
                        Switch::new(("service-on", ix), on).on_click(own(|_, name, _, cx| {
                            let mut spec = settings::get("mcp", cx)[&name].clone();
                            if spec["off"] == true {
                                spec.as_object_mut().map(|spec| spec.remove("off"));
                            } else {
                                spec["off"] = json!(true);
                            }
                            Self::store(&name, Some(spec), cx);
                        })),
                    ),
            )
            .children(login)
            .children(keys)
    }
}

fn command_text(spec: &Value) -> String {
    let args = spec["args"].as_array().into_iter().flatten();
    [&spec["command"]]
        .into_iter()
        .chain(args)
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join(" ")
}

impl Render for ServicesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let all = settings::get("mcp", cx);
        let all: Vec<_> = all.as_object().cloned().into_iter().flatten().collect();
        let known: Vec<_> = KNOWN
            .iter()
            .filter(|(name, ..)| !all.iter().any(|(own, _)| own.eq_ignore_ascii_case(name)))
            .enumerate()
            .map(|(ix, (name, text, about))| {
                Button::new(("service-known", ix), *name)
                    .icon(IconName::Plus)
                    .size(ButtonSize::Compact)
                    .tooltip(*about)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some((_, spec)) =
                            read(text).ok().and_then(|found| found.into_iter().next())
                        {
                            this.put(name.to_string(), spec, cx);
                        }
                    }))
            })
            .collect();
        let rows: Vec<_> = all
            .iter()
            .enumerate()
            .map(|(ix, (name, spec))| self.render_service(ix, name, spec, cx))
            .collect();
        v_flex()
            .w_full()
            .gap_3()
            .child(self.input.clone())
            .children(self.issue.clone().map(|issue| {
                Label::new(issue)
                    .size(LabelSize::Small)
                    .color(Color::Danger)
            }))
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new("service-add", "Add and try")
                            .icon(IconName::Plus)
                            .style(ButtonStyle::Filled)
                            .disabled(self.input.read(cx).is_empty())
                            .on_click(cx.listener(|this, _, _, cx| this.add(cx))),
                    )
                    .children(known),
            )
            .child(v_flex().w_full().children(rows))
            .child(
                Label::new("The agent uses them from the next chat on. A command runs on your computer: add only services you trust.")
                    .size(LabelSize::Small)
                    .color(Color::Placeholder),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_people_paste() {
        let names = |text: &str| -> Vec<String> {
            read(text)
                .unwrap()
                .into_iter()
                .map(|(name, _)| name)
                .collect()
        };
        assert_eq!(names("https://mcp.sentry.dev/mcp"), ["sentry"]);
        assert_eq!(names("npx -y @playwright/mcp@latest"), ["playwright"]);
        assert_eq!(
            names("npx -y @modelcontextprotocol/server-github"),
            ["github"]
        );
        assert_eq!(names("uvx mcp-server-git --repository ."), ["git"]);
        assert_eq!(
            names(r#"{"mcpServers":{"a":{"command":"x"},"b":{"url":"https://b.c"}}}"#),
            ["a", "b"]
        );
        assert_eq!(names(r#""own": { "command": "x", "args": [] }"#), ["own"]);
        assert!(read("http://example.com/mcp").is_err());
        assert!(read("{ \"a\": 1 }").is_err() && read("{ \"a\"").is_err());
    }

    #[test]
    fn keys_never_stay_in_the_settings() {
        let text = r#"{"command":"x","env":{"TOKEN":"abc","EMPTY":""}}"#;
        let (_, mut spec) = read(text).unwrap().remove(0);
        let whole = spec.clone();
        let secret = hide(&mut spec);
        assert!(!spec.to_string().contains("abc"));
        show(&mut spec, &secret);
        assert_eq!(spec, whole);
        let sent = for_agent("s", &spec).unwrap()["env"].to_string();
        assert!(sent.contains(r#""name":"TOKEN","value":"abc""#), "{sent}");
    }
}
