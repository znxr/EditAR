use std::{
    collections::{BTreeSet, HashMap, HashSet},
    io::Write,
    ops::Range,
    path::{Path, PathBuf},
    process::{Child, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

use gpui::{
    ClipboardItem, FocusHandle, Focusable, PromptLevel, Subscription, Task, WeakEntity, img,
    uniform_list,
};
use serde_json::{Value, json};
use ui::{
    EmptyState, Faded, ListItem, SectionHeader, Switch, deploy_context_menu,
    menu::{Cancel, Confirm, SelectNext, SelectPrevious},
    prelude::*,
};

mod import;

use crate::{
    editor::syntax::Lang,
    editor::{Editor, EditorEvent},
    git::{self, Git},
    language::lsp,
    palette::Item as Entry,
    settings,
    workspace::act,
};

use import::Import;

gpui::actions!(
    api,
    [
        ToggleField,
        RemoveField,
        SendRequest,
        DeleteRequests,
        RenameRequest,
        SelectRequests,
        UndoDelete
    ]
);

const METHODS: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];
const BODIES: [&str; 5] = ["None", "JSON", "Form", "URL encoded", "Text"];
const AUTHS: [&str; 3] = ["None", "Bearer token", "Basic"];
const MAX_BODY: usize = 8_000_000;

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Pair {
    on: bool,
    key: String,
    value: String,
}

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Request {
    id: u64,
    folder: String,
    name: String,
    method: String,
    url: String,
    params: Vec<Pair>,
    headers: Vec<Pair>,
    auth: usize,
    secret: (String, String),
    body: usize,
    text: String,
    form: Vec<Pair>,
}

fn pairs(value: &Value) -> Vec<Pair> {
    let text = |item: &Value, key: &str| item[key].as_str().unwrap_or_default().to_string();
    value
        .as_array()
        .into_iter()
        .flatten()
        .map(|item| Pair {
            on: item["on"] != json!(false),
            key: text(item, "key"),
            value: text(item, "value"),
        })
        .collect()
}

fn pairs_json(pairs: &[Pair]) -> Value {
    json!(
        pairs
            .iter()
            .map(|pair| json!({ "on": pair.on, "key": pair.key, "value": pair.value }))
            .collect::<Vec<_>>()
    )
}

impl Request {
    fn matches(&self, query: &str) -> bool {
        format!(
            "{} {} {} {}",
            self.method,
            self.title(),
            self.url,
            self.folder
        )
        .to_lowercase()
        .contains(query)
    }

    fn load(value: &Value) -> Self {
        let text = |key: &str| value[key].as_str().unwrap_or_default().to_string();
        let number =
            |key: &str, limit: usize| (value[key].as_u64().unwrap_or(0) as usize).min(limit - 1);
        Self {
            id: value["id"].as_u64().unwrap_or(0),
            folder: text("folder"),
            name: text("name"),
            method: Some(text("method"))
                .filter(|method| !method.is_empty())
                .unwrap_or("GET".into()),
            url: text("url"),
            params: pairs(&value["params"]),
            headers: pairs(&value["headers"]),
            auth: number("auth", AUTHS.len()),
            secret: (text("user"), text("secret")),
            body: number("body", BODIES.len()),
            text: text("text"),
            form: pairs(&value["form"]),
        }
    }

    fn json(&self) -> Value {
        json!({
            "id": self.id, "folder": self.folder, "name": self.name, "method": self.method, "url": self.url,
            "params": pairs_json(&self.params), "headers": pairs_json(&self.headers), "auth": self.auth,
            "user": self.secret.0, "secret": self.secret.1, "body": self.body, "text": self.text,
            "form": pairs_json(&self.form),
        })
    }

    fn title(&self) -> String {
        if !self.name.is_empty() {
            return self.name.clone();
        }
        let path = self.url.split("://").last().unwrap_or(&self.url);
        let path = path.strip_prefix("{{base_url}}").unwrap_or(path);
        if path.is_empty() {
            "New request".into()
        } else {
            path.into()
        }
    }

    fn filled(&self, variables: &[Pair]) -> Result<Self, String> {
        let fill = |text: &str| fill(text, variables);
        let list = |pairs: &[Pair]| {
            pairs
                .iter()
                .filter(|pair| pair.on && !pair.key.trim().is_empty())
                .map(|pair| {
                    Ok(Pair {
                        on: true,
                        key: fill(&pair.key)?,
                        value: fill(&pair.value)?,
                    })
                })
                .collect::<Result<Vec<_>, String>>()
        };
        Ok(Self {
            url: fill(self.url.trim())?,
            params: list(&self.params)?,
            headers: list(&self.headers)?,
            secret: (fill(&self.secret.0)?, fill(&self.secret.1)?),
            text: if matches!(self.body, 1 | 4) {
                fill(&self.text)?
            } else {
                String::new()
            },
            form: list(&self.form)?,
            ..self.clone()
        })
    }

    fn full_url(&self) -> String {
        let mut url = if self.url.contains("://") {
            self.url.clone()
        } else {
            format!("http://{}", self.url)
        };
        let (base, hash) = url
            .split_once('#')
            .map_or((url.clone(), String::new()), |(base, hash)| {
                (base.into(), format!("#{hash}"))
            });
        url = base;
        for pair in &self.params {
            url.push(if url.contains('?') { '&' } else { '?' });
            url.push_str(&format!("{}={}", encode(&pair.key), encode(&pair.value)));
        }
        url.replace(' ', "%20") + &hash
    }

    fn all_headers(&self) -> Vec<(String, String)> {
        let mut out: Vec<_> = self
            .headers
            .iter()
            .map(|pair| (pair.key.trim().to_string(), pair.value.trim().to_string()))
            .collect();
        let has = |out: &[(String, String)], name: &str| {
            out.iter().any(|(key, _)| key.eq_ignore_ascii_case(name))
        };
        if self.body == 1 && !has(&out, "content-type") {
            out.push(("Content-Type".into(), "application/json".into()));
        }
        if self.auth == 1 && !self.secret.1.is_empty() && !has(&out, "authorization") {
            out.push(("Authorization".into(), format!("Bearer {}", self.secret.1)));
        }
        out
    }

    fn config(&self, body: &Path, insecure: bool) -> String {
        let mut out = String::new();
        let mut line = |name: &str, value: &str| {
            let value = value
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('\n', "\\n")
                .replace('\r', "\\r")
                .replace('\t', "\\t");
            out.push_str(&format!("{name} = \"{value}\"\n"));
        };
        line("url", &self.full_url());
        for (name, value) in self.all_headers() {
            let clean = |text: &str| text.replace(['\r', '\n'], " ");
            let (name, value) = (clean(&name), clean(&value));
            line(
                "header",
                &if value.is_empty() {
                    format!("{name};")
                } else {
                    format!("{name}: {value}")
                },
            );
        }
        if self.auth == 2 {
            line("user", &format!("{}:{}", self.secret.0, self.secret.1));
        }
        match self.body {
            1 | 4 if !self.text.is_empty() => line("data-binary", &format!("@{}", body.display())),
            2 => self
                .form
                .iter()
                .for_each(|pair| line("form-string", &format!("{}={}", pair.key, pair.value))),
            3 => self.form.iter().for_each(|pair| {
                line(
                    "data",
                    &format!("{}={}", encode(&pair.key), encode(&pair.value)),
                )
            }),
            _ => {}
        }
        match self.method.as_str() {
            "HEAD" => out.push_str("head\n"),
            "GET" if self.body == 0 => {}
            method => out.push_str(&format!("request = \"{method}\"\n")),
        }
        if insecure {
            out.push_str("insecure\n");
        }
        out
    }

    fn curl(&self) -> String {
        let quote = |text: &str| format!("'{}'", text.replace('\'', r"'\''"));
        let mut out = format!("curl -X {} {}", self.method, quote(&self.full_url()));
        for (name, value) in self.all_headers() {
            out.push_str(&format!(" \\\n  -H {}", quote(&format!("{name}: {value}"))));
        }
        if self.auth == 2 {
            out.push_str(&format!(
                " \\\n  -u {}",
                quote(&format!("{}:{}", self.secret.0, self.secret.1))
            ));
        }
        match self.body {
            1 | 4 if !self.text.is_empty() => {
                out.push_str(&format!(" \\\n  --data-raw {}", quote(&self.text)))
            }
            2 => self.form.iter().for_each(|pair| {
                out.push_str(&format!(
                    " \\\n  --form-string {}",
                    quote(&format!("{}={}", pair.key, pair.value))
                ))
            }),
            3 => self.form.iter().for_each(|pair| {
                out.push_str(&format!(
                    " \\\n  --data-urlencode {}",
                    quote(&format!("{}={}", pair.key, pair.value))
                ))
            }),
            _ => {}
        }
        out
    }
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

fn fill(text: &str, variables: &[Pair]) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let Some(length) = rest[start..].find("}}") else {
            break;
        };
        let name = rest[start + 2..start + length].trim();
        out.push_str(&rest[..start]);
        match variables.iter().find(|pair| pair.on && pair.key == name) {
            Some(pair) => out.push_str(&pair.value),
            None if name
                .chars()
                .all(|c| c.is_alphanumeric() || "_-.".contains(c)) =>
            {
                return Err(format!(
                    "The variable {{{{{name}}}}} has no value. Add it under Variables."
                ));
            }
            None => out.push_str(&rest[start..start + length + 2]),
        }
        rest = &rest[start + length + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

pub fn shell_words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' => word
                .get_or_insert_default()
                .extend(chars.by_ref().take_while(|c| *c != '\'')),
            '"' => {
                let word = word.get_or_insert_default();
                while let Some(c) = chars.next().filter(|c| *c != '"') {
                    match c {
                        '\\' if chars.peek().is_some_and(|next| "\"\\$`".contains(*next)) => {
                            word.extend(chars.next())
                        }
                        c => word.push(c),
                    }
                }
            }
            '\\' => {
                if let Some(next) = chars.next().filter(|next| *next != '\n') {
                    word.get_or_insert_default().push(next);
                }
            }
            '$' if chars.peek() == Some(&'\'') && word.is_none() => {}
            c if c.is_whitespace() => out.extend(word.take()),
            c => word.get_or_insert_default().push(c),
        }
    }
    out.extend(word);
    out
}

pub fn from_http(text: &str) -> Vec<(String, Request)> {
    let mut variables: Vec<(String, String)> = Vec::new();
    let mut out = Vec::new();
    for (ix, block) in format!("\n{text}").split("\n###").enumerate() {
        let mut lines = block.lines();
        let mut title = if ix > 0 {
            lines.next().unwrap_or_default().trim().to_string()
        } else {
            String::new()
        };
        let mut request: Option<Request> = None;
        for line in lines.by_ref() {
            let line = line.trim();
            if let Some((name, value)) =
                line.strip_prefix('@').and_then(|line| line.split_once('='))
            {
                variables.push((name.trim().into(), value.trim().into()));
                continue;
            }
            if let Some(name) = line
                .trim_start_matches(['#', '/'])
                .trim()
                .strip_prefix("@name")
            {
                title = name.trim_start_matches([' ', '=']).trim().into();
            }
            if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
                if line.is_empty() && request.is_some() {
                    break;
                }
                continue;
            }
            match &mut request {
                None => {
                    let mut words = line.split_whitespace();
                    let first = words.next().unwrap_or_default();
                    let method = METHODS.iter().find(|method| **method == first);
                    let url = if method.is_some() {
                        words.next().unwrap_or_default()
                    } else {
                        first
                    };
                    if url.contains("://") || url.starts_with("{{") || url.starts_with('/') {
                        request = Some(Request {
                            method: method.unwrap_or(&"GET").to_string(),
                            url: url.into(),
                            ..Default::default()
                        });
                    }
                }
                Some(request) => {
                    if let Some((key, value)) = line.split_once(':') {
                        request.headers.push(Pair {
                            on: true,
                            key: key.trim().into(),
                            value: value.trim().into(),
                        });
                    } else if line.starts_with(['?', '&']) {
                        request.url.push_str(line);
                    }
                }
            }
        }
        let Some(mut request) = request else {
            continue;
        };
        let body = lines.collect::<Vec<_>>().join("\n").trim().to_string();
        if !body.is_empty() {
            request.body = if body.starts_with(['{', '[']) { 1 } else { 4 };
            request.text = body;
        }
        for (name, value) in variables.iter().rev() {
            let slot = format!("{{{{{name}}}}}");
            request.url = request.url.replace(&slot, value);
            request.text = request.text.replace(&slot, value);
            request
                .headers
                .iter_mut()
                .for_each(|header| header.value = header.value.replace(&slot, value));
        }
        let path = request
            .url
            .split("://")
            .last()
            .and_then(|rest| rest.split_once('/'))
            .map_or(request.url.clone(), |(_, path)| format!("/{path}"));
        let label = if title.is_empty() {
            format!("{} {path}", request.method)
        } else {
            title
        };
        request.name = label.clone();
        out.push((label, request));
    }
    out
}

pub fn from_curl(text: &str) -> Option<Request> {
    let mut words = shell_words(text.trim().trim_start_matches("$ ")).into_iter();
    words
        .next()
        .filter(|word| word == "curl" || word.ends_with("/curl"))?;
    let mut request = Request {
        method: String::new(),
        ..Default::default()
    };
    let mut data: Vec<String> = Vec::new();
    let mut query = false;
    let pair = |text: &str, split: char| {
        let (key, value) = text.split_once(split).unwrap_or((text, ""));
        Pair {
            on: true,
            key: key.trim().into(),
            value: value.trim().into(),
        }
    };
    while let Some(word) = words.next() {
        let (flag, joined) = match word.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => {
                (flag.to_string(), Some(value.to_string()))
            }
            _ if word.len() > 2
                && word.starts_with('-')
                && !word.starts_with("--")
                && "XHdubF".contains(&word[1..2]) =>
            {
                (word[..2].to_string(), Some(word[2..].to_string()))
            }
            _ => (word.clone(), None),
        };
        let mut take = || joined.clone().or_else(|| words.next()).unwrap_or_default();
        match flag.as_str() {
            "-X" | "--request" => request.method = take().to_uppercase(),
            "-H" | "--header" => request.headers.push(pair(&take(), ':')),
            "-d" | "--data" | "--data-raw" | "--data-binary" | "--data-ascii"
            | "--data-urlencode" => data.push(take()),
            "--json" => {
                data.push(take());
                request.headers.push(Pair {
                    on: true,
                    key: "Content-Type".into(),
                    value: "application/json".into(),
                });
            }
            "-F" | "--form" | "--form-string" => {
                request.form.push(pair(&take(), '='));
                request.body = 2;
            }
            "-u" | "--user" => {
                let user = pair(&take(), ':');
                request.auth = 2;
                request.secret = (user.key, user.value);
            }
            "-b" | "--cookie" => {
                let value = take();
                request.headers.push(Pair {
                    on: true,
                    key: "Cookie".into(),
                    value,
                });
            }
            "-G" | "--get" => query = true,
            "-I" | "--head" => request.method = "HEAD".into(),
            "--url" => request.url = take(),
            "-o" | "--output" | "-A" | "--user-agent" | "-e" | "--referer" | "-m"
            | "--max-time" | "--connect-timeout" | "-x" | "--proxy" => {
                take();
            }
            flag if flag.starts_with('-') => {}
            _ => request.url = word,
        }
    }
    let bearer = request.headers.iter().position(|header| {
        header.key.eq_ignore_ascii_case("authorization") && header.value.starts_with("Bearer ")
    });
    if let Some(ix) = bearer {
        request.secret.1 = request.headers.remove(ix).value[7..].to_string();
        request.auth = 1;
    }
    if query {
        request.params = data
            .iter()
            .flat_map(|data| data.split('&'))
            .map(|data| pair(data, '='))
            .collect();
    } else if !data.is_empty() {
        let text = data.join("&");
        let json = serde_json::from_str::<Value>(&text)
            .ok()
            .filter(|value| value.is_object() || value.is_array());
        match json {
            Some(value) => {
                request.body = 1;
                request.text = serde_json::to_string_pretty(&value).unwrap_or(text);
            }
            None if text.contains('=') && !text.contains('\n') => {
                request.body = 3;
                request.form = text.split('&').map(|data| pair(data, '=')).collect();
            }
            None => {
                request.body = 4;
                request.text = text;
            }
        }
    }
    if request.method.is_empty() {
        request.method = if request.body > 0 { "POST" } else { "GET" }.into();
    }
    (!request.url.is_empty()).then_some(request)
}

pub struct ApiStore {
    root: Option<Arc<Path>>,
    pub requests: Vec<Request>,
    folders: Vec<String>,
    variables: Vec<Pair>,
    deleted: Option<(Vec<Request>, Vec<String>)>,
    statuses: HashMap<u64, u16>,
    saving: Option<Task<()>>,
}

fn inside(folder: &str, parent: &str) -> bool {
    folder == parent
        || folder
            .strip_prefix(parent)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn tidy(folder: &str) -> String {
    folder
        .split('/')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("/")
}

fn store_path(root: &Path) -> PathBuf {
    let hash = root
        .to_string_lossy()
        .bytes()
        .fold(0xcbf29ce484222325u64, |hash, byte| {
            (hash ^ byte as u64).wrapping_mul(0x100000001b3)
        });
    let name = root
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    settings::data_dir()
        .join("api")
        .join(format!("{name}-{hash:016x}.json"))
}

impl ApiStore {
    pub fn new() -> Self {
        Self {
            root: None,
            requests: Vec::new(),
            folders: Vec::new(),
            variables: Vec::new(),
            deleted: None,
            statuses: HashMap::new(),
            saving: None,
        }
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.saving.take().is_some() {
            self.write();
        }
        *self = Self::new();
        cx.notify();
    }

    pub fn set_root(&mut self, root: Arc<Path>, cx: &mut Context<Self>) {
        self.close(cx);
        let saved = std::fs::read_to_string(store_path(&root))
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok());
        self.requests = saved
            .as_ref()
            .map(|saved| &saved["requests"])
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(Request::load)
            .collect();
        self.folders = saved
            .as_ref()
            .and_then(|saved| lsp::strings(&saved["folders"]))
            .unwrap_or_default();
        self.deleted = None;
        self.variables = saved
            .as_ref()
            .map(|saved| pairs(&saved["variables"]))
            .unwrap_or_default();
        if self.variables.is_empty() {
            let env = std::fs::read_to_string(root.join(".env")).unwrap_or_default();
            let url = env
                .lines()
                .find_map(|line| line.strip_prefix("APP_URL="))
                .map(|url| url.trim().trim_matches(['"', '\'']).to_string());
            let value = url
                .filter(|url| url.starts_with("http"))
                .unwrap_or("http://localhost:8000".into());
            self.variables = vec![Pair {
                on: true,
                key: "base_url".into(),
                value,
            }];
        }
        self.root = Some(root);
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        self.saving = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            this.update(cx, |this, _| this.write()).ok();
        }));
    }

    fn write(&self) {
        let Some(root) = &self.root else {
            return;
        };
        let path = store_path(root);
        let value = json!({
            "requests": self.requests.iter().map(Request::json).collect::<Vec<_>>(),
            "folders": self.folders,
            "variables": pairs_json(&self.variables),
        });
        if let Some(folder) = path.parent() {
            let _ = std::fs::create_dir_all(folder);
            crate::os::private(folder);
        }
        match settings::write_json(&path, &value) {
            Ok(()) => crate::os::private(&path),
            Err(error) => eprintln!("editar: the requests could not be saved: {error}"),
        }
    }

    pub fn has(&self, id: u64) -> bool {
        self.requests.iter().any(|request| request.id == id)
    }

    fn next_id(&self) -> u64 {
        self.requests
            .iter()
            .map(|request| request.id)
            .max()
            .unwrap_or(0)
            + 1
    }

    pub fn add(&mut self, mut request: Request, cx: &mut Context<Self>) -> u64 {
        request.id = self.next_id();
        let id = request.id;
        self.requests.push(request);
        self.save(cx);
        id
    }

    pub fn listed(&self, query: &str) -> Value {
        let query = query.to_lowercase();
        let found = self.requests.iter().filter(|one| {
            query.split_whitespace().all(|word| {
                format!("{} {} {} {}", one.method, one.name, one.url, one.folder)
                    .to_lowercase()
                    .contains(word)
            })
        });
        json!(found.take(300).map(|one| json!({ "id": one.id, "method": one.method, "name": one.title(), "url": one.url, "folder": one.folder })).collect::<Vec<_>>())
    }

    pub fn add_from(&mut self, args: &Value, cx: &mut Context<Self>) -> u64 {
        let text = |key: &str| args[key].as_str().unwrap_or_default().to_string();
        let mut request = Self::blank();
        let (method, body) = (text("method").to_uppercase(), text("body"));
        request.method = if METHODS.contains(&method.as_str()) {
            method
        } else if body.is_empty() {
            "GET".into()
        } else {
            "POST".into()
        };
        (request.url, request.name, request.folder) = (text("url"), text("name"), text("folder"));
        for (key, value) in args["headers"].as_object().into_iter().flatten() {
            request
                .headers
                .retain(|pair| !pair.key.eq_ignore_ascii_case(key));
            request.headers.push(Pair {
                on: true,
                key: key.clone(),
                value: value
                    .as_str()
                    .map_or_else(|| value.to_string(), str::to_string),
            });
        }
        if !body.is_empty() {
            request.body = 1;
            request.text = body;
        }
        self.add(request, cx)
    }

    pub fn blank() -> Request {
        Request {
            method: "GET".into(),
            url: "{{base_url}}/".into(),
            headers: vec![Pair {
                on: true,
                key: "Accept".into(),
                value: "application/json".into(),
            }],
            ..Default::default()
        }
    }

    fn put(&mut self, request: Request, cx: &mut Context<Self>) {
        if let Some(slot) = self.requests.iter_mut().find(|slot| slot.id == request.id)
            && *slot != request
        {
            *slot = request;
            self.save(cx);
        }
    }

    fn add_folder(&mut self, folder: &str, cx: &mut Context<Self>) {
        let folder = tidy(folder);
        if !folder.is_empty() && !self.folders.contains(&folder) {
            self.folders.push(folder);
            self.save(cx);
        }
    }

    fn move_to(&mut self, ids: &[u64], folder: &str, cx: &mut Context<Self>) {
        let folder = tidy(folder);
        for request in self
            .requests
            .iter_mut()
            .filter(|request| ids.contains(&request.id))
        {
            request.folder = folder.clone();
        }
        self.add_folder(&folder, cx);
        self.save(cx);
    }

    fn rename_folder(&mut self, from: &str, to: &str, cx: &mut Context<Self>) {
        let to = tidy(to);
        let moved = |folder: &str| tidy(&format!("{to}{}", &folder[from.len()..]));
        for request in self
            .requests
            .iter_mut()
            .filter(|request| inside(&request.folder, from))
        {
            request.folder = moved(&request.folder);
        }
        for folder in self
            .folders
            .iter_mut()
            .filter(|folder| inside(folder, from))
        {
            *folder = moved(folder);
        }
        self.folders.retain(|folder| !folder.is_empty());
        self.save(cx);
    }

    fn delete(
        &mut self,
        request: impl Fn(&Request) -> bool,
        folder: impl Fn(&str) -> bool,
        cx: &mut Context<Self>,
    ) {
        let (gone, kept) = std::mem::take(&mut self.requests)
            .into_iter()
            .partition(|item| request(item));
        let (folders, left) = std::mem::take(&mut self.folders)
            .into_iter()
            .partition(|item| folder(item));
        self.requests = kept;
        self.folders = left;
        self.deleted = Some((gone, folders));
        self.save(cx);
    }

    fn restore(&mut self, cx: &mut Context<Self>) {
        if let Some((requests, folders)) = self.deleted.take() {
            self.requests.extend(requests);
            self.requests.sort_by_key(|request| request.id);
            self.folders.extend(folders);
            self.save(cx);
        }
    }

    fn merge(&mut self, import: Import, cx: &mut Context<Self>) -> (usize, usize) {
        let blank = |request: &Request| {
            request.form.is_empty()
                && matches!(
                    request.text.split_whitespace().collect::<String>().as_str(),
                    "" | "{}"
                )
        };
        let fresh = self.requests.is_empty();
        let (mut added, mut filled) = (0, 0);
        for found in import.requests {
            let same = shape(&found.url);
            let Some(known) = self
                .requests
                .iter_mut()
                .find(|known| known.method == found.method && shape(&known.url) == same)
            else {
                let id = self.next_id();
                self.requests.push(Request { id, ..found });
                added += 1;
                continue;
            };
            let before = known.clone();
            if blank(known) && !blank(&found) {
                (known.text, known.form) = (found.text, found.form);
                if known.body < 2 {
                    known.body = found.body;
                }
            }
            if known.params.is_empty() {
                known.params = found.params;
            }
            if known.auth == 0 && found.auth > 0 {
                (known.auth, known.secret) = (found.auth, found.secret);
            }
            for header in found.headers {
                if !known
                    .headers
                    .iter()
                    .any(|own| own.key.eq_ignore_ascii_case(&header.key))
                {
                    known.headers.push(header);
                }
            }
            filled += (*known != before) as usize;
        }
        for name in import.variables {
            if !self.variables.iter().any(|known| known.key == name) {
                self.variables.push(Pair {
                    on: true,
                    key: name,
                    value: String::new(),
                });
            }
        }
        if let Some(server) = import.server.filter(|_| fresh)
            && let Some(base) = self
                .variables
                .iter_mut()
                .find(|known| known.key == "base_url" && known.value == "http://localhost:8000")
        {
            base.value = server;
        }
        self.save(cx);
        (added, filled)
    }
}

fn folder_of(path: &str) -> String {
    let parts: Vec<&str> = path
        .split('/')
        .filter(|part| !part.is_empty() && !part.starts_with('{'))
        .collect();
    match parts[..] {
        [] => "web".to_string(),
        [first, second, ..] if first == "api" => format!("{first}/{second}"),
        [first, ..] => first.to_string(),
    }
}

fn shape(url: &str) -> String {
    let path = url.split("://").last().unwrap_or(url);
    let path = path
        .split('?')
        .next()
        .unwrap_or_default()
        .trim_end_matches('/');
    path.split('/')
        .skip(1)
        .map(|part| {
            if part.starts_with('{') && !part.starts_with("{{") {
                "{}"
            } else {
                part
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

pub fn method_color(method: &str) -> Color {
    match method {
        "GET" => Color::Success,
        "POST" => Color::Warning,
        "PUT" | "PATCH" => Color::Info,
        "DELETE" => Color::Danger,
        _ => Color::Muted,
    }
}

#[derive(Clone)]
enum Row {
    Folder {
        path: String,
        name: String,
        depth: usize,
        count: usize,
    },
    Request(Request, usize),
}

#[derive(Clone)]
struct Dragged(Vec<u64>, SharedString);

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .px_2()
            .py_1()
            .elevation_1(cx)
            .font_ui(cx)
            .child(Label::new(self.1.clone()).size(LabelSize::Small))
    }
}

const SORTS: [(&str, &str); 4] = [
    ("Name", "Name"),
    ("Method", "Method"),
    ("URL", "URL"),
    ("Created", "Order added"),
];

pub struct ApiPanel {
    store: Entity<ApiStore>,
    search: Entity<TextInput>,
    closed: HashSet<String>,
    selected: Vec<u64>,
    cursor: Option<usize>,
    scroll: gpui::UniformListScrollHandle,
    picking: bool,
    importing: bool,
    variables: Option<PairList>,
    pub focus: FocusHandle,
    _subscriptions: [Subscription; 3],
}

impl Focusable for ApiPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.search.focus_handle(cx)
    }
}

fn read_routes(root: &Path, custom: Option<Vec<String>>) -> Result<Value, String> {
    if !crate::trust::allows(root) {
        return Err(crate::trust::BLOCKED.into());
    }
    let attempt = |command: &[String]| -> Result<Value, String> {
        let output = crate::guard::command(&command[0])
            .args(&command[1..])
            .args(["route:list", "--json"])
            .current_dir(root)
            .stdin(Stdio::null())
            .output()
            .map_err(|error| format!("{}: {error}", command[0]))?;
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        let found = text.match_indices('[').find_map(|(start, _)| {
            let mut values =
                serde_json::Deserializer::from_str(&text[start..]).into_iter::<Value>();
            values.next()?.ok().filter(|value| {
                value
                    .as_array()
                    .is_some_and(|routes| routes.iter().all(|route| route["uri"].is_string()))
            })
        });
        found.ok_or_else(|| {
            let errors = format!("{}\n{text}", String::from_utf8_lossy(&output.stderr));
            errors
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .unwrap_or("artisan printed nothing")
                .to_string()
        })
    };
    let words = |text: &str| text.split(' ').map(str::to_string).collect::<Vec<_>>();
    if let Some(custom) = custom {
        return attempt(&custom);
    }
    let mut first = match attempt(&words("php artisan")) {
        Ok(routes) => return Ok(routes),
        Err(error) => error,
    };
    let compose = [
        "compose.yml",
        "compose.yaml",
        "docker-compose.yml",
        "docker-compose.yaml",
    ]
    .iter()
    .any(|file| root.join(file).is_file());
    if compose {
        let listed = crate::os::command("docker")
            .args(["compose", "ps", "--services", "--status", "running"])
            .current_dir(root)
            .stdin(Stdio::null())
            .output();
        let services = listed
            .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
            .unwrap_or_default();
        for service in services
            .lines()
            .filter(|service| !service.trim().is_empty() && !service.starts_with('-'))
        {
            let mut command = words("docker compose exec -T");
            command.extend([service.trim().to_string(), "php".into(), "artisan".into()]);
            if let Ok(routes) = attempt(&command) {
                return Ok(routes);
            }
        }
        if services.trim().is_empty() {
            first.push_str(". The Docker containers of this project are not running");
        }
    }
    Err(first)
}

impl ApiPanel {
    pub fn new(store: Entity<ApiStore>, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("Filter requests")
                .icon(IconName::Search)
        });
        let subscriptions = [
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe(&search, |this, _, _, cx| {
                this.cursor = None;
                cx.notify()
            }),
            cx.observe_global::<settings::Settings>(|this: &mut Self, cx| {
                if let Some(list) = &this.variables {
                    list.cover(cx);
                }
                cx.notify()
            }),
        ];
        Self {
            store,
            search,
            closed: HashSet::new(),
            selected: Vec::new(),
            cursor: None,
            scroll: gpui::UniformListScrollHandle::new(),
            picking: false,
            importing: false,
            variables: None,
            focus: cx.focus_handle().tab_stop(true),
            _subscriptions: subscriptions,
        }
    }

    fn rows(&self, cx: &App) -> Vec<Row> {
        let query = self.search.read(cx).text().trim().to_lowercase();
        let store = self.store.read(cx);
        let sort = settings::text("api_sort", cx);
        let mut requests: Vec<_> = store
            .requests
            .iter()
            .filter(|request| query.is_empty() || request.matches(&query))
            .collect();
        let place = |method: &str| METHODS.iter().position(|known| *known == method);
        match sort.as_str() {
            "Method" => requests.sort_by_cached_key(|request| {
                (place(&request.method), request.title().to_lowercase())
            }),
            "URL" => {
                requests.sort_by(|a, b| (&a.url, place(&a.method)).cmp(&(&b.url, place(&b.method))))
            }
            "Created" => requests.sort_by_key(|request| request.id),
            _ => requests.sort_by_cached_key(|request| {
                (request.title().to_lowercase(), place(&request.method))
            }),
        }
        let mut folders: BTreeSet<String> = BTreeSet::new();
        let known = store
            .folders
            .iter()
            .filter(|_| query.is_empty())
            .map(String::as_str);
        for folder in known
            .chain(requests.iter().map(|request| request.folder.as_str()))
            .filter(|folder| !folder.is_empty())
        {
            folders.extend(
                folder
                    .match_indices('/')
                    .map(|(ix, _)| folder[..ix].to_string()),
            );
            folders.insert(folder.to_string());
        }
        let mut folders: Vec<_> = folders.into_iter().collect();
        folders.sort_by_cached_key(|folder| {
            folder
                .to_lowercase()
                .split('/')
                .map(str::to_string)
                .collect::<Vec<_>>()
        });
        let mut out = Vec::new();
        let mut hidden: Option<&String> = None;
        for folder in &folders {
            if hidden.is_some_and(|parent| inside(folder, parent)) {
                continue;
            }
            let depth = folder.matches('/').count();
            let count = requests
                .iter()
                .filter(|request| inside(&request.folder, folder))
                .count();
            let name = folder.rsplit('/').next().unwrap_or(folder).to_string();
            out.push(Row::Folder {
                path: folder.clone(),
                name,
                depth,
                count,
            });
            if query.is_empty() && self.closed.contains(folder) {
                hidden = Some(folder);
                continue;
            }
            hidden = None;
            out.extend(
                requests
                    .iter()
                    .filter(|request| request.folder == *folder)
                    .map(|request| Row::Request((*request).clone(), depth + 1)),
            );
        }
        out.extend(
            requests
                .iter()
                .filter(|request| request.folder.is_empty())
                .map(|request| Row::Request((*request).clone(), 0)),
        );
        out
    }

    fn import_laravel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let custom = lsp::strings(&settings::get("artisan", cx));
        self.import(window, cx, move |root| {
            let routes = read_routes(root, custom).map_err(|error| {
                format!("The routes could not be read: {error}. You can set the command to use as “artisan” in settings.json, for example [\"docker\", \"exec\", \"my-app\", \"php\", \"artisan\"].")
            })?;
            Ok(import::laravel(root, &routes))
        });
    }

    fn import(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        read: impl FnOnce(&Path) -> Result<Import, String> + Send + 'static,
    ) {
        let Some(root) = self.store.read(cx).root.clone().filter(|_| !self.importing) else {
            return;
        };
        self.importing = true;
        window.focus(&self.focus);
        cx.notify();
        let from = root.clone();
        let work = git::query(cx, move || read(&from));
        cx.spawn_in(window, async move |this, cx| {
            let found = work.await;
            this.update_in(cx, |this, window, cx| {
                this.importing = false;
                cx.notify();
                let moved = this.store.read(cx).root.as_ref() != Some(&root);
                let (text, error) = match found {
                    _ if moved => return,
                    Ok(found) => match this.store.update(cx, |store, cx| store.merge(found, cx)) {
                        (0, 0) => ("Everything was already here".to_string(), false),
                        (added, 0) => (format!("{added} requests added"), false),
                        (0, filled) => (
                            format!("{filled} requests completed with their fields"),
                            false,
                        ),
                        (added, filled) => (
                            format!(
                                "{added} requests added and {filled} completed with their fields"
                            ),
                            false,
                        ),
                    },
                    Err(error) => (error, true),
                };
                act(window, cx, move |workspace, _, cx| {
                    workspace.toast(text, error, cx)
                });
            })
            .ok();
        })
        .detach();
    }

    fn import_spec(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.store.read(cx).root.clone() else {
            return;
        };
        let work = git::query(cx, move || import::find(&root));
        cx.spawn_in(window, async move |this, cx| {
            let found = work.await;
            this.update_in(cx, |_, window, cx| {
                let weak = cx.entity().downgrade();
                let run = move |source: String, window: &mut Window, cx: &mut App| {
                    weak.update(cx, |this, cx| this.import(window, cx, move |root| import::read(source.trim(), root).map_err(|error| format!("It could not be imported: {error}")))).ok();
                };
                act(window, cx, move |workspace, window, cx| {
                    let other = run.clone();
                    let ask = move |workspace: &mut crate::workspace::Workspace, window: &mut Window, cx: &mut Context<crate::workspace::Workspace>| {
                        let run = other.clone();
                        workspace.ask("Path or address of an OpenAPI, Swagger or Postman file", "", window, cx, move |source, _, window, cx| {
                            let run = run.clone();
                            window.defer(cx, move |window, cx| run(source, window, cx));
                        })
                    };
                    if found.is_empty() {
                        return ask(workspace, window, cx);
                    }
                    let mut entries: Vec<_> = found.into_iter().map(|path| {
                        let (name, run) = (path.rsplit('/').next().unwrap_or(&path).to_string(), run.clone());
                        Entry::new(IconName::FileCode, name, path.clone(), move |_, window, cx| {
                            let (run, path) = (run.clone(), path.clone());
                            window.defer(cx, move |window, cx| run(path, window, cx));
                        })
                    }).collect();
                    entries.push(Entry::new(IconName::Link, "Another file or address…", "", ask));
                    workspace.pick("Import from".into(), entries, window, cx);
                });
            })
            .ok();
        })
        .detach();
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let rows = self.rows(cx);
        if rows.is_empty() {
            return;
        }
        let next = self.cursor.map_or(0, |at| {
            (at as isize + by).clamp(0, rows.len() as isize - 1) as usize
        });
        self.cursor = Some(next);
        self.selected = match &rows[next] {
            Row::Request(request, _) => vec![request.id],
            _ => Vec::new(),
        };
        self.scroll
            .scroll_to_item(next, gpui::ScrollStrategy::Center);
        cx.notify();
    }

    fn enter(&mut self, open: Option<bool>, window: &mut Window, cx: &mut Context<Self>) {
        match self.cursor.and_then(|at| self.rows(cx).get(at).cloned()) {
            Some(Row::Folder { path, .. }) => {
                if open.unwrap_or(self.closed.contains(&path)) {
                    self.closed.remove(&path);
                } else {
                    self.closed.insert(path);
                }
                cx.notify();
            }
            Some(Row::Request(request, _)) if open.is_none() => {
                act(window, cx, move |workspace, window, cx| {
                    workspace.open_request(request.id, window, cx)
                })
            }
            _ => {}
        }
    }

    fn toggle_variables(&mut self, cx: &mut Context<Self>) {
        self.variables = match self.variables.take() {
            Some(_) => None,
            None => {
                let pairs = self.store.read(cx).variables.clone();
                Some(PairList::new(
                    &pairs,
                    "name",
                    "value",
                    cx,
                    |this: &mut Self, cx| {
                        if let Some(list) = &this.variables {
                            let pairs = list.read(cx);
                            this.store.update(cx, |store, cx| {
                                store.variables = pairs;
                                store.save(cx);
                            });
                        }
                    },
                    |this| this.variables.as_mut(),
                ))
            }
        };
        cx.notify();
    }

    fn confirm(
        &self,
        question: String,
        label: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
        run: impl FnOnce(&mut ApiStore, &mut Context<ApiStore>) + 'static,
    ) {
        let answer = window.prompt(
            PromptLevel::Warning,
            &question,
            Some("Undo in this panel brings them back until you close the project."),
            &[label, "Cancel"],
            cx,
        );
        let store = self.store.clone();
        cx.spawn(async move |this, cx| {
            if answer.await == Ok(0) {
                store.update(cx, run).ok();
                this.update(cx, |this, cx| {
                    this.selected.clear();
                    this.picking = false;
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn delete_requests(&mut self, ids: Vec<u64>, window: &mut Window, cx: &mut Context<Self>) {
        let question = match ids.len() {
            0 => return,
            1 => "Delete this request?".to_string(),
            count => format!("Delete {count} requests?"),
        };
        self.confirm(question, "Delete", window, cx, move |store, cx| {
            let left: Vec<String> = store
                .requests
                .iter()
                .filter(|request| !ids.contains(&request.id))
                .map(|request| request.folder.clone())
                .collect();
            let emptied: Vec<String> = store
                .requests
                .iter()
                .filter(|request| ids.contains(&request.id))
                .map(|request| request.folder.clone())
                .collect();
            store.delete(
                |request| ids.contains(&request.id),
                |folder| {
                    emptied.iter().any(|own| inside(own, folder))
                        && !left.iter().any(|own| inside(own, folder))
                },
                cx,
            )
        });
    }

    fn delete_folder(&mut self, folder: String, window: &mut Window, cx: &mut Context<Self>) {
        let count = self
            .store
            .read(cx)
            .requests
            .iter()
            .filter(|request| inside(&request.folder, &folder))
            .count();
        let question = format!("Delete the folder “{folder}” and its {count} requests?");
        self.confirm(question, "Delete folder", window, cx, move |store, cx| {
            store.delete(
                |request| inside(&request.folder, &folder),
                |other| inside(other, &folder),
                cx,
            )
        });
    }

    fn delete_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.store.read(cx).requests.len();
        self.confirm(
            format!("Delete all {count} requests and folders?"),
            "Delete everything",
            window,
            cx,
            |store, cx| store.delete(|_| true, |_| true, cx),
        );
    }

    fn restore(&mut self, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| store.restore(cx));
    }

    fn rename(&self, id: u64, window: &mut Window, cx: &mut App) {
        let Some(title) = self
            .store
            .read(cx)
            .requests
            .iter()
            .find(|request| request.id == id)
            .map(Request::title)
        else {
            return;
        };
        let store = self.store.clone();
        act(window, cx, move |workspace, window, cx| {
            workspace.ask(
                "Name of the request",
                &title,
                window,
                cx,
                move |text, _, _, cx| {
                    store.update(cx, |store, cx| {
                        if let Some(request) = store
                            .requests
                            .iter()
                            .find(|request| request.id == id)
                            .cloned()
                        {
                            store.put(
                                Request {
                                    name: text,
                                    ..request
                                },
                                cx,
                            );
                        }
                    });
                },
            );
        });
    }

    fn ask_folder(
        &self,
        label: &'static str,
        text: String,
        window: &mut Window,
        cx: &mut App,
        run: impl Fn(&mut ApiStore, String, &mut Context<ApiStore>) + 'static,
    ) {
        let store = self.store.clone();
        act(window, cx, move |workspace, window, cx| {
            workspace.ask(label, &text, window, cx, move |text, _, _, cx| {
                store.update(cx, |store, cx| run(store, text, cx))
            });
        });
    }

    fn new_in(&self, folder: String, window: &mut Window, cx: &mut App) {
        act(window, cx, move |workspace, window, cx| {
            workspace.new_request(
                Request {
                    folder,
                    ..ApiStore::blank()
                },
                window,
                cx,
            )
        });
    }

    fn fold_all(&mut self, close: bool, cx: &mut Context<Self>) {
        self.closed.clear();
        if close {
            let store = self.store.read(cx);
            let all = store
                .folders
                .iter()
                .chain(store.requests.iter().map(|request| &request.folder));
            for folder in all.filter(|folder| !folder.is_empty()) {
                self.closed.extend(
                    folder
                        .match_indices('/')
                        .map(|(ix, _)| folder[..ix].to_string()),
                );
                self.closed.insert(folder.clone());
            }
        }
        cx.notify();
    }

    fn pick(&mut self, on: bool, cx: &mut Context<Self>) {
        self.picking = on;
        if !on {
            self.selected.clear();
        }
        cx.notify();
    }

    fn pick_all(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).text().trim().to_lowercase();
        let shown = self
            .store
            .read(cx)
            .requests
            .iter()
            .filter(|request| query.is_empty() || request.matches(&query));
        let all: Vec<u64> = shown.map(|request| request.id).collect();
        self.selected = if all.len() == self.selected.len() {
            Vec::new()
        } else {
            all
        };
        self.picking = true;
        cx.notify();
    }

    fn pick_folder(&mut self, folder: &str, cx: &mut Context<Self>) {
        let query = self.search.read(cx).text().trim().to_lowercase();
        let own: Vec<u64> = self
            .store
            .read(cx)
            .requests
            .iter()
            .filter(|request| {
                inside(&request.folder, folder) && (query.is_empty() || request.matches(&query))
            })
            .map(|request| request.id)
            .collect();
        let whole = own.iter().all(|id| self.selected.contains(id));
        self.selected.retain(|id| !own.contains(id));
        if !whole {
            self.selected.extend(own);
        }
        self.picking = true;
        cx.notify();
    }

    fn click(&mut self, id: u64, event: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus);
        let modifiers = event.modifiers();
        let ids: Vec<u64> = self
            .rows(cx)
            .iter()
            .filter_map(|row| match row {
                Row::Request(request, _) => Some(request.id),
                _ => None,
            })
            .collect();
        if modifiers.secondary() || self.picking && !modifiers.shift {
            match self.selected.iter().position(|selected| *selected == id) {
                Some(ix) => {
                    self.selected.remove(ix);
                }
                None => self.selected.push(id),
            }
        } else if modifiers.shift {
            let place = |wanted: u64| ids.iter().position(|id| *id == wanted);
            if let (Some(from), Some(to)) = (
                self.selected.first().and_then(|first| place(*first)),
                place(id),
            ) {
                let first = ids[from];
                self.selected = ids[from.min(to)..=from.max(to)].to_vec();
                self.selected.retain(|id| *id != first);
                self.selected.insert(0, first);
            }
        } else {
            self.selected = vec![id];
            self.cursor = self
                .rows(cx)
                .iter()
                .position(|row| matches!(row, Row::Request(request, _) if request.id == id));
            let stay = (event.click_count() < 2).then(|| self.focus.clone());
            act(window, cx, move |workspace, window, cx| {
                workspace.open_request(id, window, cx);
                if let Some(focus) = stay {
                    window.focus(&focus);
                }
            });
        }
        cx.notify();
    }

    fn targets(&self, id: u64) -> Vec<u64> {
        if self.selected.contains(&id) {
            self.selected.clone()
        } else {
            vec![id]
        }
    }

    fn render_folder(
        &self,
        ix: usize,
        path: String,
        name: String,
        depth: usize,
        count: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors;
        let open = !self.closed.contains(&path);
        let (toggled, dropped, created, menu_path, chosen) = (
            path.clone(),
            path.clone(),
            path.clone(),
            path.clone(),
            path.clone(),
        );
        let picked = if self.selected.len() > 1 || self.picking {
            self.store
                .read(cx)
                .requests
                .iter()
                .filter(|request| {
                    inside(&request.folder, &path) && self.selected.contains(&request.id)
                })
                .count()
        } else {
            0
        };
        let weak = cx.entity().downgrade();
        let group = SharedString::from(format!("api-row-{ix}"));
        div()
            .id(("api-folder-slot", ix))
            .group(group.clone())
            .relative()
            .w_full()
            .rounded_md()
            .drag_over::<Dragged>(move |style, _, _, _| style.bg(colors.accent.opacity(0.18)))
            .on_drop(cx.listener(move |this, dragged: &Dragged, _, cx| {
                this.store
                    .update(cx, |store, cx| store.move_to(&dragged.0, &dropped, cx));
            }))
            .child(
                ListItem::new(("api-folder", ix))
                    .skip_focus()
                    .depth(depth)
                    .toggle(Some(open))
                    .selected(self.cursor == Some(ix) && self.selected.is_empty())
                    .in_list(&self.focus)
                    .start_slot(
                        h_flex()
                            .gap_2()
                            .when(self.picking, |this| {
                                this.child(
                                    Checkbox::new(
                                        ("api-pick-folder", ix),
                                        picked > 0 && picked == count,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.pick_folder(&chosen, cx);
                                        },
                                    )),
                                )
                            })
                            .child(
                                Icon::new(if open {
                                    IconName::FolderOpen
                                } else {
                                    IconName::Folder
                                })
                                .size(IconSize::Small),
                            ),
                    )
                    .child(Label::new(name).truncate())
                    .end_slot(
                        div()
                            .group_hover(group.clone(), |style| style.invisible())
                            .child(
                                Label::new(if picked > 0 {
                                    format!("{picked} of {count}")
                                } else {
                                    count.to_string()
                                })
                                .size(LabelSize::XSmall)
                                .color(if picked > 0 {
                                    Color::Accent
                                } else {
                                    Color::Placeholder
                                }),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.closed.remove(&toggled) {
                            this.closed.insert(toggled.clone());
                        }
                        cx.notify();
                    }))
                    .context_menu(move |menu, _, _| {
                        folder_menu(menu, menu_path.clone(), weak.clone())
                    }),
            )
            .child(
                h_flex()
                    .absolute()
                    .right_1()
                    .top_0()
                    .h_full()
                    .invisible()
                    .group_hover(group, |style| style.visible())
                    .child(
                        IconButton::new(("api-folder-new", ix), IconName::Plus)
                            .size(ButtonSize::Compact)
                            .icon_size(IconSize::XSmall)
                            .style(ButtonStyle::Subtle)
                            .tooltip("New request here")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.new_in(created.clone(), window, cx)
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_request(
        &self,
        ix: usize,
        request: Request,
        depth: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = request.id;
        let weak = cx.entity().downgrade();
        let dragged = self.targets(id);
        let label: SharedString = if dragged.len() > 1 {
            format!("{} requests", dragged.len()).into()
        } else {
            request.title().into()
        };
        let status = self.store.read(cx).statuses.get(&id).copied();
        let method = if request.method == "DELETE" {
            "DEL".to_string()
        } else {
            request.method.chars().take(5).collect()
        };
        let item = ListItem::new(("api-request", ix))
            .skip_focus()
            .depth(depth)
            .selected(self.selected.contains(&id))
            .in_list(&self.focus)
            .start_slot(
                h_flex()
                    .gap_2()
                    .when(self.picking, |this| {
                        this.child(Checkbox::new(("api-pick", ix), self.selected.contains(&id)))
                    })
                    .child(
                        div().w(rems_from_px(40.)).child(
                            Label::new(method)
                                .size(LabelSize::XSmall)
                                .semibold()
                                .color(method_color(&request.method))
                                .mono(),
                        ),
                    ),
            )
            .child(Label::new(request.title()).truncate())
            .when_some(status, |this, status| {
                this.end_slot(
                    Label::new(status.to_string())
                        .size(LabelSize::XSmall)
                        .color(status_color(status))
                        .mono(),
                )
            })
            .on_click(cx.listener(move |this, event, window, cx| this.click(id, event, window, cx)))
            .context_menu(move |menu, _, cx| request_menu(menu, request.clone(), weak.clone(), cx));
        div()
            .id(("api-request-slot", ix))
            .w_full()
            .on_drag(Dragged(dragged, label), |dragged, _, _, cx| {
                cx.new(|_| dragged.clone())
            })
            .child(item)
            .into_any_element()
    }

    fn render_rows(
        &self,
        rows: &[Row],
        range: Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        range
            .filter_map(|ix| {
                Some(match rows.get(ix)?.clone() {
                    Row::Folder {
                        path,
                        name,
                        depth,
                        count,
                    } => self.render_folder(ix, path, name, depth, count, cx),
                    Row::Request(request, depth) => self.render_request(ix, request, depth, cx),
                })
            })
            .collect()
    }
}

type PanelRef = WeakEntity<ApiPanel>;

fn with(
    panel: &PanelRef,
    run: impl Fn(&mut ApiPanel, &mut Window, &mut Context<ApiPanel>) + 'static,
) -> impl Fn(&mut Window, &mut App) + 'static {
    let panel = panel.clone();
    move |window, cx| {
        panel.update(cx, |panel, cx| run(panel, window, cx)).ok();
    }
}

fn folder_menu(menu: ContextMenu, path: String, panel: PanelRef) -> ContextMenu {
    let name = path.clone();
    let (created, nested, renamed, marked, deleted) =
        (path.clone(), path.clone(), path.clone(), path.clone(), path);
    menu.header(name)
        .entry(
            "New request",
            Some(IconName::Plus),
            with(&panel, move |this, window, cx| {
                this.new_in(created.clone(), window, cx)
            }),
        )
        .entry(
            "New folder inside",
            Some(IconName::FolderPlus),
            with(&panel, move |this, window, cx| {
                let parent = nested.clone();
                this.ask_folder(
                    "Name of the folder",
                    String::new(),
                    window,
                    cx,
                    move |store, name, cx| store.add_folder(&format!("{parent}/{name}"), cx),
                )
            }),
        )
        .entry(
            "Rename or move",
            Some(IconName::Pencil),
            with(&panel, move |this, window, cx| {
                let from = renamed.clone();
                this.ask_folder(
                    "Folder, use / for nested folders",
                    from.clone(),
                    window,
                    cx,
                    move |store, name, cx| store.rename_folder(&from, &name, cx),
                )
            }),
        )
        .entry(
            "Select its requests",
            Some(IconName::CheckCircle),
            with(&panel, move |this, _, cx| this.pick_folder(&marked, cx)),
        )
        .separator()
        .item(
            ContextMenuItem::new("Delete folder")
                .icon(IconName::Trash)
                .danger()
                .on_click(with(&panel, move |this, window, cx| {
                    this.delete_folder(deleted.clone(), window, cx)
                })),
        )
}

fn request_menu(menu: ContextMenu, request: Request, panel: PanelRef, cx: &App) -> ContextMenu {
    let id = request.id;
    let ids = panel
        .upgrade()
        .map_or(vec![id], |panel| panel.read(cx).targets(id));
    let many = ids.len() > 1;
    let (moved, deleted, loose) = (ids.clone(), ids.clone(), ids.clone());
    let folder = request.folder.clone();
    let filed = !folder.is_empty();
    let menu = if many {
        menu.header(format!("{} requests", ids.len()))
    } else {
        let (copied, twin, linked, traced) =
            (request.clone(), request.clone(), request.clone(), request);
        menu.entry("Open", Some(IconName::ArrowRight), move |window, cx| {
            act(window, cx, move |workspace, window, cx| {
                workspace.open_request(id, window, cx)
            })
        })
        .entry(
            "Rename",
            Some(IconName::Pencil),
            with(&panel, move |this, window, cx| this.rename(id, window, cx)),
        )
        .entry(
            "Duplicate",
            Some(IconName::Copy),
            with(&panel, move |this, _, cx| {
                let twin = Request {
                    name: format!("{} copy", twin.title()),
                    ..twin.clone()
                };
                this.store.update(cx, |store, cx| store.add(twin, cx));
            }),
        )
        .separator()
        .entry(
            "Copy as cURL",
            Some(IconName::Terminal),
            with(&panel, move |this, _, cx| {
                let text = copied
                    .filled(&this.store.read(cx).variables)
                    .unwrap_or_else(|_| copied.clone())
                    .curl();
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }),
        )
        .entry(
            "Copy URL",
            Some(IconName::Link),
            with(&panel, move |this, _, cx| {
                let text = linked
                    .filled(&this.store.read(cx).variables)
                    .unwrap_or_else(|_| linked.clone())
                    .full_url();
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }),
        )
        .entry("Follow to the database", Some(IconName::Database), {
            let wanted = (traced.method.clone(), traced.url.clone());
            move |window, cx| {
                let wanted = wanted.clone();
                act(window, cx, move |workspace, window, cx| {
                    workspace.trace_route(Some(wanted), window, cx)
                })
            }
        })
        .separator()
    };
    menu.entry(
        "Move to folder…",
        Some(IconName::Folder),
        with(&panel, move |this, window, cx| {
            let ids = moved.clone();
            this.ask_folder(
                "Folder, use / for nested folders",
                folder.clone(),
                window,
                cx,
                move |store, name, cx| store.move_to(&ids, &name, cx),
            )
        }),
    )
    .item(
        ContextMenuItem::new("Take out of the folder")
            .icon(IconName::Logout)
            .disabled(!filed && !many)
            .on_click(with(&panel, move |this, _, cx| {
                this.store
                    .update(cx, |store, cx| store.move_to(&loose, "", cx))
            })),
    )
    .separator()
    .item(
        ContextMenuItem::new(if many {
            format!("Delete {} requests", ids.len())
        } else {
            "Delete".into()
        })
        .icon(IconName::Trash)
        .danger()
        .on_click(with(&panel, move |this, window, cx| {
            this.delete_requests(deleted.clone(), window, cx)
        })),
    )
}

fn create_menu(menu: ContextMenu, panel: &PanelRef, laravel: bool) -> ContextMenu {
    menu.entry(
        "New request",
        Some(IconName::Plus),
        with(panel, |this, window, cx| {
            this.new_in(String::new(), window, cx)
        }),
    )
    .entry(
        "New folder",
        Some(IconName::FolderPlus),
        with(panel, |this, window, cx| {
            this.ask_folder(
                "Name of the folder",
                String::new(),
                window,
                cx,
                |store, name, cx| store.add_folder(&name, cx),
            )
        }),
    )
    .separator()
    .entry(
        "Import cURL command…",
        Some(IconName::Terminal),
        |window, cx| {
            act(window, cx, |workspace, window, cx| {
                workspace.import_curl(window, cx)
            })
        },
    )
    .item(
        ContextMenuItem::new("Import Laravel routes")
            .icon(IconName::Download)
            .disabled(!laravel)
            .on_click(with(panel, |this, window, cx| {
                this.import_laravel(window, cx)
            })),
    )
    .entry(
        "Import OpenAPI, Swagger or Postman…",
        Some(IconName::Braces),
        with(panel, |this, window, cx| this.import_spec(window, cx)),
    )
}

fn organize_menu(menu: ContextMenu, panel: &PanelRef, cx: &App) -> ContextMenu {
    let current = settings::text("api_sort", cx);
    let store = panel.upgrade().map(|panel| panel.read(cx).store.clone());
    let (empty, undo) = store.map_or((true, false), |store| {
        let store = store.read(cx);
        (
            store.requests.is_empty() && store.folders.is_empty(),
            store.deleted.is_some(),
        )
    });
    let menu = SORTS
        .into_iter()
        .fold(menu.header("Sort by"), |menu, (key, name)| {
            menu.item(
                ContextMenuItem::new(name)
                    .checked(current == key)
                    .on_click(move |_, cx| settings::set("api_sort", json!(key), cx)),
            )
        });
    menu.separator()
        .entry(
            "Expand all",
            Some(IconName::Maximize2),
            with(panel, |this, _, cx| this.fold_all(false, cx)),
        )
        .entry(
            "Collapse all",
            Some(IconName::Minimize2),
            with(panel, |this, _, cx| this.fold_all(true, cx)),
        )
        .separator()
        .item(
            ContextMenuItem::new("Undo last delete")
                .icon(IconName::Undo)
                .disabled(!undo)
                .on_click(with(panel, |this, _, cx| this.restore(cx))),
        )
        .item(
            ContextMenuItem::new("Delete everything…")
                .icon(IconName::Trash)
                .danger()
                .disabled(empty)
                .on_click(with(panel, |this, window, cx| this.delete_all(window, cx))),
        )
}

impl Render for ApiPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let rows = self.rows(cx);
        let count = rows.len();
        let store = self.store.read(cx);
        let total = store.requests.len();
        let laravel = store
            .root
            .as_ref()
            .is_some_and(|root| root.join("artisan").is_file());
        let searching = !self.search.read(cx).is_empty();
        let weak = cx.entity().downgrade();
        let (create, organize, blank, dropped) =
            (weak.clone(), weak.clone(), weak.clone(), self.store.clone());
        let variables = self.variables.as_ref().map(|list| {
            v_flex()
                .flex_none()
                .mx_2()
                .mb_2()
                .p_2()
                .gap_1p5()
                .rounded_md()
                .border_1()
                .border_color(colors.border_variant)
                .child(
                    Label::new("Variables, used as {{name}}")
                        .size(LabelSize::XSmall)
                        .color(Color::Muted),
                )
                .child(list.render("variables", cx))
        });
        let many = self.selected.len();
        v_flex()
            .size_full()
            .key_context("ApiPanel")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &crate::editor::Find, window, cx| {
                this.search.read(cx).focus(window)
            }))
            .on_action(cx.listener(|this, _: &SelectNext, window, cx| {
                window.focus(&this.focus);
                this.step(1, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &Confirm, window, cx| this.enter(None, window, cx)))
            .on_action(
                cx.listener(|this, _: &crate::explorer::Expand, window, cx| {
                    this.enter(Some(true), window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::explorer::Collapse, window, cx| {
                    this.enter(Some(false), window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &DeleteRequests, window, cx| {
                this.delete_requests(this.selected.clone(), window, cx)
            }))
            .on_action(cx.listener(|this, _: &RenameRequest, window, cx| {
                if let [id] = this.selected[..] {
                    this.rename(id, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SelectRequests, _, cx| {
                this.selected.clear();
                this.pick_all(cx)
            }))
            .on_action(cx.listener(|this, _: &UndoDelete, _, cx| this.restore(cx)))
            .on_action(cx.listener(|this, _: &Cancel, _, cx| this.pick(false, cx)))
            .child(
                SectionHeader::new(if total > 0 {
                    format!("API CLIENT · {total}")
                } else {
                    "API CLIENT".into()
                })
                .action(
                    IconButton::new("api-variables", IconName::Braces)
                        .size(ButtonSize::Compact)
                        .selected(self.variables.is_some())
                        .tooltip("Variables")
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_variables(cx))),
                )
                .action(
                    IconButton::new("api-pick-mode", IconName::CheckCircle)
                        .size(ButtonSize::Compact)
                        .selected(self.picking)
                        .tooltip("Select several to move or delete")
                        .on_click(cx.listener(|this, _, _, cx| this.pick(!this.picking, cx))),
                )
                .action(
                    IconButton::new("api-organize", IconName::ListFilter)
                        .size(ButtonSize::Compact)
                        .tooltip("Sort, collapse and delete")
                        .on_click(move |event, window, cx| {
                            let weak = organize.clone();
                            deploy_context_menu(
                                event.position(),
                                window,
                                cx,
                                move |menu, _, cx| organize_menu(menu, &weak, cx),
                            );
                        }),
                )
                .action(
                    IconButton::new("api-new", IconName::Plus)
                        .size(ButtonSize::Compact)
                        .tooltip("New or import")
                        .on_click(move |event, window, cx| {
                            let weak = create.clone();
                            deploy_context_menu(event.position(), window, cx, move |menu, _, _| {
                                create_menu(menu, &weak, laravel)
                            });
                        }),
                ),
            )
            .child(div().flex_none().px_2().pb_2().child(self.search.clone()))
            .children(variables)
            .when(self.importing, |this| {
                this.child(
                    h_flex()
                        .px_3()
                        .pb_2()
                        .gap_2()
                        .child(Spinner::new().id("api-importing").size(IconSize::XSmall))
                        .child(
                            Label::new("Reading the routes…")
                                .size(LabelSize::Small)
                                .color(Color::Muted),
                        ),
                )
            })
            .child(if count == 0 && !searching {
                let first = weak.clone();
                EmptyState::new(
                    IconName::Send,
                    "No requests yet",
                    "Create one, paste a cURL command or import the ones you already have.",
                )
                .action(
                    v_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            Button::new("api-first", "New request")
                                .icon(IconName::Plus)
                                .style(ButtonStyle::Filled)
                                .size(ButtonSize::Compact)
                                .on_click(move |_, window, cx| {
                                    first
                                        .update(cx, |this, cx| {
                                            this.new_in(String::new(), window, cx)
                                        })
                                        .ok();
                                }),
                        )
                        .child(
                            Button::new("api-spec", "Import OpenAPI, Swagger or Postman")
                                .icon(IconName::Braces)
                                .size(ButtonSize::Compact)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.import_spec(window, cx)),
                                ),
                        )
                        .when(laravel, |this| {
                            this.child(
                                Button::new("api-routes", "Import Laravel routes")
                                    .icon(IconName::Download)
                                    .size(ButtonSize::Compact)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.import_laravel(window, cx)
                                    })),
                            )
                        }),
                )
                .into_any_element()
            } else if count == 0 {
                EmptyState::new(
                    IconName::Search,
                    "Nothing found",
                    "No request matches the filter.",
                )
                .into_any_element()
            } else {
                div()
                    .id("api-list")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .on_drop(move |dragged: &Dragged, _, cx| {
                        dropped.update(cx, |store, cx| store.move_to(&dragged.0, "", cx));
                    })
                    .context_menu(move |menu, _, cx| {
                        organize_menu(create_menu(menu, &blank, laravel).separator(), &blank, cx)
                    })
                    .child(
                        uniform_list(
                            "api-rows",
                            count,
                            cx.processor(move |this, range: Range<usize>, _, cx| {
                                this.render_rows(&rows, range, cx)
                            }),
                        )
                        .track_scroll(self.scroll.clone())
                        .size_full()
                        .px_1p5()
                        .pb_2(),
                    )
                    .into_any_element()
            })
            .when((many > 1 || self.picking) && total > 0, |this| {
                let all = many == total;
                this.child(
                    h_flex()
                        .flex_none()
                        .h(ui::panel_footer_height(cx))
                        .px_2()
                        .gap_1()
                        .border_t_1()
                        .border_color(colors.border_variant)
                        .child(
                            div().flex_1().min_w_0().child(
                                Label::new(format!("{many} selected"))
                                    .size(LabelSize::Small)
                                    .color(Color::Muted)
                                    .truncate(),
                            ),
                        )
                        .child(
                            Button::new("api-pick-all", if all { "None" } else { "All" })
                                .style(ButtonStyle::Ghost)
                                .size(ButtonSize::Compact)
                                .tooltip(if all {
                                    "Select none"
                                } else {
                                    "Select everything shown"
                                })
                                .on_click(cx.listener(|this, _, _, cx| this.pick_all(cx))),
                        )
                        .child(
                            IconButton::new("api-move-selected", IconName::Folder)
                                .size(ButtonSize::Compact)
                                .tooltip("Move to a folder")
                                .disabled(many == 0)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let ids = this.selected.clone();
                                    this.ask_folder(
                                        "Folder, use / for nested folders",
                                        String::new(),
                                        window,
                                        cx,
                                        move |store, name, cx| store.move_to(&ids, &name, cx),
                                    );
                                })),
                        )
                        .child(
                            Button::new("api-delete-selected", "Delete")
                                .icon(IconName::Trash)
                                .style(ButtonStyle::Ghost)
                                .size(ButtonSize::Compact)
                                .disabled(many == 0)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.delete_requests(this.selected.clone(), window, cx)
                                })),
                        )
                        .child(
                            IconButton::new("api-pick-done", IconName::Close)
                                .size(ButtonSize::Compact)
                                .tooltip("Stop selecting")
                                .on_click(cx.listener(|this, _, _, cx| this.pick(false, cx))),
                        ),
                )
            })
    }
}

fn status_color(status: u16) -> Color {
    match status {
        200..300 => Color::Success,
        300..400 => Color::Info,
        400..500 => Color::Warning,
        _ => Color::Danger,
    }
}

struct PairRow {
    on: bool,
    shown: bool,
    key: Entity<TextInput>,
    value: Entity<TextInput>,
    _subscriptions: [Subscription; 2],
}

type Rebuild = std::rc::Rc<dyn Fn(Pair, &mut App) -> PairRow>;
type Touch = std::rc::Rc<dyn Fn(Option<(usize, Edit)>, &mut App)>;

#[derive(Clone, Copy)]
enum Edit {
    Remove,
    Toggle,
    Reveal,
}

struct PairList {
    rows: Vec<PairRow>,
    open: bool,
    build: Rebuild,
    touch: Touch,
}

impl PairRow {
    fn is_covered(&self, cx: &App) -> bool {
        settings::flag("api_hide_secrets", cx)
            && is_sensitive(self.key.read(cx).text(), self.value.read(cx).text())
    }
}

pub fn is_sensitive(key: &str, value: &str) -> bool {
    let key = key.trim().to_uppercase().replace(['-', ' '], "_");
    let plain = ["_TYPE", "_COUNT", "_NAME", "_ID", "_URL", "_AT", "_IN"]
        .iter()
        .any(|end| key.ends_with(end));
    let named = crate::viewer::forms::is_secret(&key)
        || ["AUTHORIZATION", "COOKIE", "JWT", "APIKEY", "PASSWD"]
            .iter()
            .any(|word| key.contains(word))
        || ["PASS", "PWD", "OTP", "PIN", "CVV", "CVC"].contains(&key.as_str());
    named && !plain && !value.is_empty() && !(value.starts_with("{{") && value.ends_with("}}"))
}

fn eye(id: impl Into<ElementId>, shown: bool) -> IconButton {
    IconButton::new(
        id,
        if shown {
            IconName::EyeOff
        } else {
            IconName::Eye
        },
    )
    .size(ButtonSize::Compact)
    .icon_size(IconSize::XSmall)
    .tooltip(if shown { "Hide" } else { "Show" })
}

impl PairList {
    fn new<T: 'static>(
        pairs: &[Pair],
        key: &'static str,
        value: &'static str,
        cx: &mut Context<T>,
        changed: fn(&mut T, &mut Context<T>),
        list: fn(&mut T) -> Option<&mut PairList>,
    ) -> Self {
        let owner = cx.entity().downgrade();
        let touched = owner.clone();
        let touch: Touch = std::rc::Rc::new(move |edit, cx| {
            touched
                .update(cx, |this, cx| {
                    if let Some(list) = list(this) {
                        match edit {
                            Some((ix, Edit::Remove)) => {
                                list.rows.remove(ix);
                            }
                            Some((ix, Edit::Toggle)) => list.rows[ix].on = !list.rows[ix].on,
                            Some((ix, Edit::Reveal)) => list.rows[ix].shown = !list.rows[ix].shown,
                            None => {}
                        }
                        list.pad(cx);
                    }
                    changed(this, cx);
                    cx.notify();
                })
                .ok();
        });
        let notify = touch.clone();
        let build: Rebuild = std::rc::Rc::new(move |pair, cx| {
            let input = |text: String, hint: &'static str, cx: &mut App| {
                cx.new(|cx| {
                    TextInput::new(cx)
                        .compact()
                        .mono()
                        .placeholder(hint)
                        .with_text(text)
                })
            };
            let (key, value) = (input(pair.key, key, cx), input(pair.value, value, cx));
            let watch = |input: &Entity<TextInput>, cx: &mut App| {
                let notify = notify.clone();
                cx.subscribe(input, move |_, event: &TextInputEvent, cx| {
                    if *event == TextInputEvent::Changed {
                        let notify = notify.clone();
                        cx.defer(move |cx| notify(None, cx));
                    }
                })
            };
            let subscriptions = [watch(&key, cx), watch(&value, cx)];
            PairRow {
                on: pair.on,
                shown: false,
                key,
                value,
                _subscriptions: subscriptions,
            }
        });
        let mut this = Self {
            rows: Vec::new(),
            open: false,
            build,
            touch,
        };
        this.rows = pairs
            .iter()
            .cloned()
            .map(|pair| (this.build)(pair, cx))
            .collect();
        this.pad(cx);
        this
    }

    fn pad(&mut self, cx: &mut App) {
        let full = self
            .rows
            .last()
            .is_none_or(|row| !row.key.read(cx).is_empty() || !row.value.read(cx).is_empty());
        if full {
            let row = (self.build)(
                Pair {
                    on: true,
                    ..Default::default()
                },
                cx,
            );
            self.rows.push(row);
        }
        self.cover(cx);
    }

    fn cover(&self, cx: &mut App) {
        for row in &self.rows {
            let masked = !self.open && !row.shown && row.is_covered(cx);
            row.value
                .update(cx, |input, cx| input.set_masked(masked, cx));
        }
    }

    fn read(&self, cx: &App) -> Vec<Pair> {
        self.rows
            .iter()
            .map(|row| Pair {
                on: row.on,
                key: row.key.read(cx).text().into(),
                value: row.value.read(cx).text().into(),
            })
            .filter(|pair| !pair.key.is_empty() || !pair.value.is_empty())
            .collect()
    }

    fn render(&self, id: &'static str, cx: &App) -> Div {
        let last = self.rows.len() - 1;
        v_flex()
            .w_full()
            .gap_1()
            .children(self.rows.iter().enumerate().map(|(ix, row)| {
                let (toggled, removed) = (self.touch.clone(), self.touch.clone());
                let (switched, dropped) = (self.touch.clone(), self.touch.clone());
                let next = self.rows.get(ix + 1).map(|row| row.key.clone());
                h_flex()
                    .key_context("PairRow")
                    .on_action(move |_: &ToggleField, _, cx| switched(Some((ix, Edit::Toggle)), cx))
                    .on_action(move |_: &RemoveField, window, cx| {
                        if let Some(next) = &next {
                            next.read(cx).focus(window);
                            dropped(Some((ix, Edit::Remove)), cx);
                        }
                    })
                    .w_full()
                    .gap_1p5()
                    .when(!row.on, |this| this.opacity(0.5))
                    .child(
                        Switch::new((id, ix), row.on)
                            .skip_focus()
                            .on_click(move |_, _, cx| toggled(Some((ix, Edit::Toggle)), cx)),
                    )
                    .child(div().w(relative(0.36)).min_w_0().child(row.key.clone()))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .child(row.value.clone())
                            .when(!self.open && row.is_covered(cx), |this| {
                                let revealed = self.touch.clone();
                                this.child(h_flex().absolute().right_1().top_0().h_full().child(
                                    eye((id, 10_000 + ix), row.shown).skip_focus().on_click(
                                        move |_, _, cx| revealed(Some((ix, Edit::Reveal)), cx),
                                    ),
                                ))
                            }),
                    )
                    .child(
                        IconButton::new(
                            SharedString::from(format!("{id}-remove-{ix}")),
                            IconName::Close,
                        )
                        .size(ButtonSize::Compact)
                        .icon_size(IconSize::XSmall)
                        .disabled(ix == last)
                        .skip_focus()
                        .tooltip(if cfg!(target_os = "macos") {
                            "Remove (⌘⇧K)"
                        } else {
                            "Remove (Ctrl+Shift+K)"
                        })
                        .on_click(move |_, _, cx| removed(Some((ix, Edit::Remove)), cx)),
                    )
            }))
    }
}

struct Response {
    status: u16,
    time: f64,
    size: usize,
    headers: Vec<(String, String)>,
    image: Option<PathBuf>,
    note: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Params,
    Headers,
    Auth,
    Body,
}

pub struct RequestView {
    pub store: Entity<ApiStore>,
    request: Request,
    url: Entity<TextInput>,
    typed: usize,
    user: Entity<TextInput>,
    secret: Entity<TextInput>,
    params: Option<PairList>,
    headers: Option<PairList>,
    form: Option<PairList>,
    body: Entity<Editor>,
    tab: Tab,
    response: Option<Result<Response, String>>,
    output: Entity<Editor>,
    show_headers: bool,
    revealed: bool,
    open: (bool, bool),
    running: Option<Arc<Mutex<Option<Child>>>>,
    folder: PathBuf,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for RequestView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.url.focus_handle(cx)
    }
}

impl Drop for RequestView {
    fn drop(&mut self) {
        self.cancel();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn json_lang() -> &'static Lang {
    Lang::for_path("a.json".as_ref())
}

fn perform(
    config: String,
    body: String,
    folder: PathBuf,
    running: Arc<Mutex<Option<Child>>>,
) -> Result<(Response, String, &'static Lang), String> {
    let fail = |error: std::io::Error| error.to_string();
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).map_err(fail)?;
    crate::os::private(&folder);
    std::fs::write(folder.join("request"), body).map_err(fail)?;
    let (head, output) = (folder.join("headers"), folder.join("response"));
    let mut child = crate::os::command("curl")
        .args([
            "-q",
            "-sS",
            "-g",
            "--compressed",
            "--location",
            "--max-time",
            "120",
            "--proto",
            "=http,https",
            "--proto-redir",
            "=http,https",
        ])
        .args(["-w", "%{http_code} %{time_total}", "-K", "-", "-D"])
        .arg(&head)
        .arg("-o")
        .arg(&output)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("curl could not run: {error}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(config.as_bytes()).map_err(fail)?;
    }
    let lock = || {
        running
            .lock()
            .map_err(|_| "the request was interrupted".to_string())
    };
    *lock()? = Some(child);
    let child = loop {
        let mut guard = lock()?;
        let child = guard.as_mut().ok_or("Cancelled")?;
        if child.try_wait().map_err(fail)?.is_some() {
            break guard.take().ok_or("Cancelled")?;
        }
        drop(guard);
        std::thread::sleep(Duration::from_millis(8));
    };
    let finished = child.wait_with_output().map_err(fail)?;
    if !finished.status.success() {
        let error = String::from_utf8_lossy(&finished.stderr);
        return Err(error.trim().trim_start_matches("curl: ").to_string());
    }
    let summary = String::from_utf8_lossy(&finished.stdout).into_owned();
    let (status, time) = summary.split_once(' ').unwrap_or(("0", "0"));
    let head = std::fs::read(&head).unwrap_or_default();
    let head = String::from_utf8_lossy(&head).replace("\r\n", "\n");
    let block = head.trim_end().rsplit("\n\n").next().unwrap_or_default();
    let headers: Vec<(String, String)> = block
        .lines()
        .filter_map(|line| line.split_once(": "))
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect();
    let kind = headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
        .map(|(_, value)| value.to_lowercase())
        .unwrap_or_default();
    let bytes = std::fs::read(&output).unwrap_or_default();
    let mut response = Response {
        status: status.parse().unwrap_or(0),
        time: time.trim().parse().unwrap_or(0.),
        size: bytes.len(),
        headers,
        image: None,
        note: None,
    };
    if kind.starts_with("image/") && !kind.contains("svg") {
        response.image = Some(output);
        return Ok((response, String::new(), json_lang()));
    }
    if bytes[..bytes.len().min(8000)].contains(&0) {
        response.note = Some("The response is binary.".into());
        return Ok((response, String::new(), json_lang()));
    }
    if bytes.len() > MAX_BODY {
        response.note = Some("Only the first 8 MB are shown.".into());
    }
    let text = String::from_utf8_lossy(&bytes[..bytes.len().min(MAX_BODY)]).into_owned();
    let pretty = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|value| serde_json::to_string_pretty(&value).ok());
    let lang = match &pretty {
        Some(_) => json_lang(),
        None if kind.contains("html") || kind.contains("xml") => Lang::for_path("a.html".as_ref()),
        None => Lang::for_path("a.txt".as_ref()),
    };
    Ok((response, pretty.unwrap_or(text), lang))
}

impl RequestView {
    pub fn new(store: Entity<ApiStore>, id: u64, git: Entity<Git>, cx: &mut Context<Self>) -> Self {
        let request = store
            .read(cx)
            .requests
            .iter()
            .find(|request| request.id == id)
            .cloned()
            .unwrap_or_else(ApiStore::blank);
        let input = |text: &str, hint: &'static str, secret: bool, cx: &mut Context<Self>| {
            let text = text.to_string();
            cx.new(|cx| {
                let input = TextInput::new(cx).placeholder(hint).mono().with_text(text);
                if secret { input.masked() } else { input }
            })
        };
        let url = input(&request.url, "https://… or paste a cURL command", false, cx);
        let user = input(&request.secret.0, "User", false, cx);
        let secret = input(&request.secret.1, "Token or password", true, cx);
        let code = |text: &str, cx: &mut Context<Self>| {
            let text = text.to_string();
            let git = git.clone();
            cx.new(|cx| {
                let mut editor = Editor::new(None, &text, None, git, cx);
                editor.set_language(json_lang(), cx);
                editor.suggests = false;
                editor
            })
        };
        let body = code(&request.text, cx);
        let output = code("", cx);
        output.update(cx, |output, _| output.readonly = true);
        let mut subscriptions: Vec<_> = [&user, &secret]
            .into_iter()
            .map(|input| cx.subscribe(input, |this, _, _, cx| this.changed(cx)))
            .collect();
        subscriptions.push(cx.subscribe(&url, |this, url, event, cx| match event {
            TextInputEvent::Submitted => this.send(cx),
            TextInputEvent::Changed => {
                let text = url.read(cx).text().to_string();
                let pasted = text.len() > this.typed + 8;
                this.typed = text.len();
                if pasted && let Some(request) = from_curl(&text) {
                    this.adopt(request, cx);
                } else {
                    this.changed(cx);
                }
            }
        }));
        subscriptions.push(cx.subscribe(&body, |this, _, event, cx| {
            if matches!(event, EditorEvent::Changed) {
                this.changed(cx);
            }
        }));
        subscriptions.push(cx.observe(&store, |this, store, cx| {
            let found = store
                .read(cx)
                .requests
                .iter()
                .find(|request| request.id == this.request.id);
            if let Some(found) = found.filter(|found| **found != this.request).cloned() {
                this.request.name = found.name.clone();
                this.request.folder = found.folder.clone();
                if found != this.request {
                    this.adopt(found, cx);
                }
                cx.notify();
            }
        }));
        let folder = settings::cache_dir().join("api").join(format!(
            "{}-{}",
            std::process::id(),
            cx.entity_id().as_u64()
        ));
        let mut this = Self {
            store,
            tab: if request.body > 0 {
                Tab::Body
            } else {
                Tab::Params
            },
            typed: request.url.len(),
            request,
            url,
            user,
            secret,
            params: None,
            headers: None,
            form: None,
            body,
            response: None,
            output,
            show_headers: false,
            revealed: false,
            open: (false, false),
            running: None,
            folder,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        this.build_lists(cx);
        this._subscriptions
            .push(cx.observe_global::<settings::Settings>(|this, cx| this.cover(cx)));
        this.cover(cx);
        this
    }

    fn cover(&mut self, cx: &mut Context<Self>) {
        let hide = settings::flag("api_hide_secrets", cx);
        for list in [&mut self.params, &mut self.headers, &mut self.form]
            .into_iter()
            .flatten()
        {
            list.open = self.open.0;
            list.cover(cx);
        }
        for (editor, open) in [(&self.body, self.open.0), (&self.output, self.open.1)] {
            editor.update(cx, |editor, cx| {
                editor.covered = hide && !open;
                cx.notify();
            });
        }
        let masked = hide && !self.revealed && !self.open.0;
        self.secret
            .update(cx, |input, cx| input.set_masked(masked, cx));
        cx.notify();
    }

    fn build_lists(&mut self, cx: &mut Context<Self>) {
        self.params = Some(PairList::new(
            &self.request.params,
            "name",
            "value",
            cx,
            Self::changed,
            |this| this.params.as_mut(),
        ));
        self.headers = Some(PairList::new(
            &self.request.headers,
            "Header",
            "value",
            cx,
            Self::changed,
            |this| this.headers.as_mut(),
        ));
        self.form = Some(PairList::new(
            &self.request.form,
            "name",
            "value",
            cx,
            Self::changed,
            |this| this.form.as_mut(),
        ));
        self.cover(cx);
    }

    fn adopt(&mut self, request: Request, cx: &mut Context<Self>) {
        self.request = Request {
            id: self.request.id,
            name: self.request.name.clone(),
            folder: self.request.folder.clone(),
            ..request
        };
        let request = self.request.clone();
        self.url
            .update(cx, |input, cx| input.set_text(request.url.clone(), cx));
        self.user
            .update(cx, |input, cx| input.set_text(request.secret.0.clone(), cx));
        self.secret
            .update(cx, |input, cx| input.set_text(request.secret.1.clone(), cx));
        self.body.update(cx, |body, cx| {
            body.buffer.replace_all(&request.text);
            body.edited(cx);
        });
        self.typed = request.url.len();
        self.build_lists(cx);
        if request.body > 0 {
            self.tab = Tab::Body;
        }
        self.store.update(cx, |store, cx| store.put(request, cx));
        cx.notify();
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        let list =
            |list: &Option<PairList>| list.as_ref().map(|list| list.read(cx)).unwrap_or_default();
        let (params, headers, form) = (list(&self.params), list(&self.headers), list(&self.form));
        self.request.params = params;
        self.request.headers = headers;
        self.request.form = form;
        self.request.url = self.url.read(cx).text().trim().to_string();
        self.request.secret = (
            self.user.read(cx).text().to_string(),
            self.secret.read(cx).text().to_string(),
        );
        self.request.text = self.body.read(cx).buffer.rope.to_string();
        let request = self.request.clone();
        self.store.update(cx, |store, cx| store.put(request, cx));
        cx.notify();
    }

    pub fn title(&self) -> String {
        self.request.title()
    }

    pub fn method(&self) -> &str {
        &self.request.method
    }

    pub fn outcome(&self, cx: &App) -> Option<Result<String, String>> {
        if self.running.is_some() {
            return None;
        }
        Some(match self.response.as_ref()? {
            Ok(response) => {
                let headers: String = response
                    .headers
                    .iter()
                    .map(|(name, value)| format!("{name}: {value}\n"))
                    .collect();
                let body: String = self
                    .output
                    .read(cx)
                    .buffer
                    .rope
                    .chars()
                    .take(60_000)
                    .collect();
                Ok(format!(
                    "HTTP {} in {:.0} ms, {} bytes\n{headers}\n{body}{}",
                    response.status,
                    response.time * 1000.,
                    response.size,
                    response.note.clone().unwrap_or_default()
                ))
            }
            Err(error) => Err(error.clone()),
        })
    }

    pub fn request_id(&self) -> u64 {
        self.request.id
    }

    fn cancel(&mut self) {
        if let Some(running) = self.running.take()
            && let Ok(mut child) = running.lock()
            && let Some(mut child) = child.take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    pub fn send(&mut self, cx: &mut Context<Self>) {
        self.cancel();
        let command = from_curl(self.url.read(cx).text());
        if let Some(request) = command {
            self.adopt(request, cx);
        }
        self.changed(cx);
        let variables = self.store.read(cx).variables.clone();
        let filled = match self.request.filled(&variables) {
            Ok(filled) if !filled.url.is_empty() => filled,
            Ok(_) => return,
            Err(error) => {
                self.response = Some(Err(error));
                cx.notify();
                return;
            }
        };
        let folder = self.folder.clone();
        let config = filled.config(&folder.join("request"), settings::flag("api_insecure", cx));
        let running = Arc::new(Mutex::new(None));
        self.running = Some(running.clone());
        let mine = running.clone();
        let work = git::query(cx, move || perform(config, filled.text, folder, running));
        cx.spawn(async move |this, cx| {
            let outcome = work.await;
            this.update(cx, |this, cx| {
                if !this
                    .running
                    .as_ref()
                    .is_some_and(|running| Arc::ptr_eq(running, &mine))
                {
                    return;
                }
                this.running = None;
                if let Ok((response, ..)) = &outcome {
                    let (id, status) = (this.request.id, response.status);
                    this.store.update(cx, |store, cx| {
                        store.statuses.insert(id, status);
                        cx.notify();
                    });
                }
                this.response = Some(outcome.map(|(response, text, lang)| {
                    this.output.update(cx, |output, cx| {
                        output.buffer.replace_all(&text);
                        output.set_language(lang, cx);
                        output.edited(cx);
                        output.go_to(0..0, cx);
                    });
                    response
                }));
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn render_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let weak = cx.entity().downgrade();
        let busy = self.running.is_some();
        let methods =
            Select::new("api-method", self.request.method.clone()).options(METHODS.map(|method| {
                let weak = weak.clone();
                SelectOption::new(method)
                    .selected(method == self.request.method)
                    .on_select(move |_, cx| {
                        weak.update(cx, |this, cx| {
                            this.request.method = method.into();
                            this.changed(cx);
                        })
                        .ok();
                    })
            }));
        h_flex()
            .flex_none()
            .p_3()
            .gap_2()
            .child(div().flex_none().child(methods))
            .child(div().flex_1().min_w_0().child(self.url.clone()))
            .child(if busy {
                Button::new("api-cancel", "Cancel")
                    .icon(IconName::Stop)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cancel();
                        cx.notify();
                    }))
            } else {
                Button::new("api-send", "Send")
                    .icon(IconName::Send)
                    .style(ButtonStyle::Filled)
                    .key_hint(if cfg!(target_os = "macos") {
                        "⌘ Enter"
                    } else {
                        "Ctrl Enter"
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.send(cx)))
            })
    }

    fn tab(
        &self,
        tab: Tab,
        name: &'static str,
        count: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let colors = cx.theme().colors;
        let on = self.tab == tab;
        let weak = cx.entity().downgrade();
        let stop = on.then(|| {
            ui::FocusStop::new(&"api-tabs".into(), |_, _, _| {}, window, cx).on_key(
                move |key, _, cx| {
                    const TABS: [Tab; 4] = [Tab::Params, Tab::Headers, Tab::Auth, Tab::Body];
                    let at = TABS.iter().position(|one| *one == tab).unwrap_or(0);
                    let next = match key {
                        "right" => at + 1,
                        "left" => at + 3,
                        _ => return,
                    };
                    weak.update(cx, |this, cx| {
                        this.tab = TABS[next % 4];
                        cx.notify();
                    })
                    .ok();
                },
            )
        });
        h_flex()
            .id(name)
            .relative()
            .h_full()
            .px_3()
            .gap_1p5()
            .cursor_pointer()
            .child(Label::new(name).size(LabelSize::Small).color(if on {
                Color::Default
            } else {
                Color::Muted
            }))
            .when(count > 0, |this| {
                this.child(
                    Label::new(count.to_string())
                        .size(LabelSize::XSmall)
                        .color(Color::Accent),
                )
            })
            .when(on, |this| {
                this.child(
                    div()
                        .absolute()
                        .left_2()
                        .right_2()
                        .bottom_0()
                        .h(px(2.))
                        .bg(colors.accent),
                )
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.tab = tab;
                cx.notify();
            }))
            .when_some(stop, |this, stop| stop.attach(this, cx))
    }

    fn render_request(&self, cx: &mut Context<Self>) -> AnyElement {
        let choice = |id: &'static str,
                      options: &'static [&'static str],
                      selected: usize,
                      set: fn(&mut Request, usize),
                      cx: &mut Context<Self>| {
            let weak = cx.entity().downgrade();
            options
                .iter()
                .fold(
                    SegmentedControl::new(id).size(ButtonSize::Compact),
                    |control, option| control.option(*option, None),
                )
                .selected(selected)
                .on_select(move |ix, _, cx| {
                    weak.update(cx, |this, cx| {
                        set(&mut this.request, ix);
                        this.changed(cx);
                    })
                    .ok();
                })
        };
        let list = |list: &Option<PairList>, id: &'static str, cx: &App| {
            Faded::new(
                id,
                div()
                    .size_full()
                    .p_3()
                    .children(list.as_ref().map(|list| list.render(id, cx))),
            )
            .color(cx.theme().colors.editor)
            .size_full()
            .into_any_element()
        };
        match self.tab {
            Tab::Params => list(&self.params, "api-params", cx),
            Tab::Headers => list(&self.headers, "api-headers", cx),
            Tab::Auth => v_flex()
                .p_3()
                .gap_3()
                .max_w(rems_from_px(520.))
                .child(h_flex().child(choice(
                    "api-auth",
                    &AUTHS,
                    self.request.auth,
                    |request, ix| request.auth = ix,
                    cx,
                )))
                .when(self.request.auth == 2, |this| this.child(self.user.clone()))
                .when(self.request.auth > 0, |this| {
                    this.child(div().relative().child(self.secret.clone()).when(
                        settings::flag("api_hide_secrets", cx) && !self.open.0,
                        |this| {
                            this.child(h_flex().absolute().right_1().top_0().h_full().child(
                                eye("api-secret-eye", self.revealed).on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.revealed = !this.revealed;
                                        this.cover(cx);
                                    },
                                )),
                            ))
                        },
                    ))
                })
                .into_any_element(),
            Tab::Body => v_flex()
                .size_full()
                .child(h_flex().flex_none().p_3().child(choice(
                    "api-body",
                    &BODIES,
                    self.request.body,
                    |request, ix| request.body = ix,
                    cx,
                )))
                .child(match self.request.body {
                    0 => div()
                        .px_3()
                        .child(
                            Label::new("This request has no body.")
                                .size(LabelSize::Small)
                                .color(Color::Muted),
                        )
                        .into_any_element(),
                    2 | 3 => div()
                        .flex_1()
                        .min_h_0()
                        .child(list(&self.form, "api-form", cx))
                        .into_any_element(),
                    _ => div()
                        .flex_1()
                        .min_h_0()
                        .child(self.body.clone())
                        .into_any_element(),
                })
                .into_any_element(),
        }
    }

    fn render_response(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        if self.running.is_some() {
            return h_flex()
                .size_full()
                .justify_center()
                .gap_2()
                .child(Spinner::new().id("api-busy"))
                .child(Label::new("Waiting for the response…").color(Color::Muted))
                .into_any_element();
        }
        let response = match &self.response {
            None => {
                return EmptyState::new(
                    IconName::Send,
                    "No response yet",
                    "Press Send to see it here.",
                )
                .into_any_element();
            }
            Some(Err(error)) => {
                return EmptyState::new(IconName::AlertCircle, "The request failed", error.clone())
                    .into_any_element();
            }
            Some(Ok(response)) => response,
        };
        let color = status_color(response.status);
        let size = match response.size {
            0..1_000 => format!("{} B", response.size),
            1_000..1_000_000 => format!("{:.1} KB", response.size as f64 / 1e3),
            _ => format!("{:.1} MB", response.size as f64 / 1e6),
        };
        let time = if response.time < 1. {
            format!("{:.0} ms", response.time * 1e3)
        } else {
            format!("{:.2} s", response.time)
        };
        let body = match (&response.image, self.show_headers) {
            (_, true) => Faded::new(
                "api-response-headers",
                div()
                    .size_full()
                    .p_3()
                    .children(response.headers.iter().map(|(name, value)| {
                        h_flex()
                            .items_start()
                            .py_1()
                            .gap_3()
                            .border_b_1()
                            .border_color(colors.border_variant)
                            .child(
                                div().flex_none().w(rems_from_px(220.)).child(
                                    Label::new(name.clone())
                                        .size(LabelSize::Small)
                                        .color(Color::Accent)
                                        .mono(),
                                ),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .font_mono(cx)
                                    .text_size(LabelSize::Small.px())
                                    .child(
                                        if settings::flag("api_hide_secrets", cx)
                                            && !self.open.1
                                            && is_sensitive(name, value)
                                        {
                                            "•".repeat(12)
                                        } else {
                                            value.clone()
                                        },
                                    ),
                            )
                    })),
            )
            .color(colors.editor)
            .size_full()
            .into_any_element(),
            (Some(path), _) => div()
                .size_full()
                .p_4()
                .child(
                    img(path.clone())
                        .size_full()
                        .object_fit(gpui::ObjectFit::ScaleDown),
                )
                .into_any_element(),
            _ => self.output.clone().into_any_element(),
        };
        let output = self.output.clone();
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .flex_none()
                    .h(ui::fit(36., 29.))
                    .px_3()
                    .gap_3()
                    .border_b_1()
                    .border_color(colors.border_variant)
                    .child(
                        Label::new(format!("{} {}", response.status, reason(response.status)))
                            .size(LabelSize::Small)
                            .semibold()
                            .color(color),
                    )
                    .child(Label::new(time).size(LabelSize::Small).color(Color::Muted))
                    .child(Label::new(size).size(LabelSize::Small).color(Color::Muted))
                    .children(response.note.clone().map(|note| {
                        Label::new(note)
                            .size(LabelSize::XSmall)
                            .color(Color::Warning)
                    }))
                    .child(div().flex_1())
                    .child(
                        SegmentedControl::new("api-response-tab")
                            .option("Body", None)
                            .option(format!("Headers {}", response.headers.len()), None)
                            .selected(self.show_headers as usize)
                            .size(ButtonSize::Compact)
                            .on_select({
                                let weak = cx.entity().downgrade();
                                move |ix, _, cx| {
                                    weak.update(cx, |this, cx| {
                                        this.show_headers = ix == 1;
                                        cx.notify();
                                    })
                                    .ok();
                                }
                            }),
                    )
                    .when(settings::flag("api_hide_secrets", cx), |this| {
                        let open = self.open.1;
                        this.child(
                            IconButton::new(
                                "api-response-secrets",
                                if open {
                                    IconName::Eye
                                } else {
                                    IconName::EyeOff
                                },
                            )
                            .size(ButtonSize::Compact)
                            .selected(open)
                            .tooltip(if open {
                                "Hide the tokens of the response"
                            } else {
                                "Show the tokens of the response"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open.1 = !this.open.1;
                                this.cover(cx)
                            })),
                        )
                    })
                    .child(
                        IconButton::new("api-copy", IconName::Copy)
                            .size(ButtonSize::Compact)
                            .tooltip("Copy the body")
                            .on_click(move |_, _, cx| {
                                let text = output.read(cx).buffer.rope.to_string();
                                cx.write_to_clipboard(ClipboardItem::new_string(text));
                            }),
                    ),
            )
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        419 => "Page Expired",
        422 => "Unprocessable Content",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "",
    }
}

impl Render for RequestView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let active = |pairs: &[Pair]| {
            pairs
                .iter()
                .filter(|pair| pair.on && !pair.key.is_empty())
                .count()
        };
        let (params, headers) = (active(&self.request.params), active(&self.request.headers));
        let tabs = h_flex()
            .flex_none()
            .h(ui::fit(34., 28.))
            .px_1()
            .border_b_1()
            .border_color(colors.border_variant)
            .child(self.tab(Tab::Params, "Params", params, window, cx))
            .child(self.tab(Tab::Headers, "Headers", headers, window, cx))
            .child(self.tab(
                Tab::Auth,
                "Auth",
                (self.request.auth > 0) as usize,
                window,
                cx,
            ))
            .child(self.tab(
                Tab::Body,
                "Body",
                (self.request.body > 0) as usize,
                window,
                cx,
            ))
            .child(div().flex_1())
            .when(settings::flag("api_hide_secrets", cx), |this| {
                this.child({
                    let open = self.open.0;
                    IconButton::new(
                        "api-secrets",
                        if open {
                            IconName::Eye
                        } else {
                            IconName::EyeOff
                        },
                    )
                    .size(ButtonSize::Compact)
                    .selected(open)
                    .tooltip(if open {
                        "Hide the passwords and tokens of the request"
                    } else {
                        "Show the passwords and tokens of the request"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open.0 = !this.open.0;
                        this.cover(cx)
                    }))
                })
            })
            .child(div().w_1());
        v_flex()
            .key_context("ApiRequest")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &SendRequest, _, cx| this.send(cx)))
            .size_full()
            .bg(colors.editor)
            .child(self.render_bar(cx))
            .child(tabs)
            .child(
                div()
                    .flex_none()
                    .h(relative(0.34))
                    .w_full()
                    .overflow_hidden()
                    .child(self.render_request(cx)),
            )
            .child(div().flex_none().h(px(1.)).w_full().bg(colors.border))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(self.render_response(cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(key: &str, value: &str) -> Pair {
        Pair {
            on: true,
            key: key.into(),
            value: value.into(),
        }
    }

    #[test]
    fn sensitive_names() {
        let hidden = |key: &str| is_sensitive(key, "x");
        assert!(
            [
                "password",
                "X-Api-Key",
                "Authorization",
                "access_token",
                "clientSecret",
                "Set-Cookie",
                "otp"
            ]
            .into_iter()
            .all(hidden)
        );
        assert!(
            ![
                "email",
                "token_type",
                "expires_in",
                "name",
                "passenger",
                "Content-Type",
                "key_id"
            ]
            .into_iter()
            .any(hidden)
        );
        assert!(!is_sensitive("token", "{{token}}") && !is_sensitive("password", ""));
    }

    #[test]
    fn folders() {
        assert!(inside("api/users", "api") && inside("api", "api") && !inside("apis", "api"));
        assert_eq!(tidy(" a / /b/"), "a/b");
    }

    #[test]
    fn variables_and_urls() {
        let request = Request {
            url: "{{base_url}}/users/{id}".into(),
            params: vec![
                pair("q", "a b&c"),
                Pair {
                    on: false,
                    ..pair("no", "x")
                },
            ],
            ..ApiStore::blank()
        };
        let filled = request
            .filled(&[pair("base_url", "http://x.test")])
            .unwrap();
        assert_eq!(filled.full_url(), "http://x.test/users/{id}?q=a%20b%26c");
        assert!(request.filled(&[]).unwrap_err().contains("{{base_url}}"));
        assert_eq!(Request::load(&request.json()), request);
    }

    #[test]
    fn config_cannot_be_broken_out_of() {
        let request = Request {
            method: "POST".into(),
            url: "http://x".into(),
            headers: vec![pair("A", "b\"\noutput = \"/tmp/x")],
            ..Default::default()
        };
        let config = request.config("/tmp/body".as_ref(), false);
        assert_eq!(config.lines().count(), 3, "{config}");
        assert!(config.contains(r#"header = "A: b\" output = \"/tmp/x""#));
    }

    #[test]
    fn curl_round_trip() {
        let text = "curl -X POST 'http://x/api' \\\n  -H 'Accept: application/json' -H \"Authorization: Bearer abc\" --data-raw '{\"it\":\"'\\''s\"}'";
        let request = from_curl(text).unwrap();
        assert_eq!(
            (
                request.method.as_str(),
                request.url.as_str(),
                request.auth,
                request.body
            ),
            ("POST", "http://x/api", 1, 1)
        );
        assert_eq!(request.secret.1, "abc");
        let again = from_curl(&request.curl()).unwrap();
        assert_eq!((again.text, again.secret), (request.text, request.secret));
        assert_eq!(
            from_curl("curl -d a=1 -d b=2 http://x").unwrap().form.len(),
            2
        );
        assert!(from_curl("wget http://x").is_none());
    }

    #[test]
    fn reads_http_files() {
        let found = from_http(
            "@host = http://x.test\n\n### List users\nGET {{host}}/users\nAccept: application/json\n\n###\n# @name create\nPOST {{host}}/users HTTP/1.1\nContent-Type: application/json\n\n{\"a\": 1}\n",
        );
        assert_eq!(found.len(), 2);
        assert_eq!(
            (
                found[0].0.as_str(),
                found[0].1.url.as_str(),
                found[0].1.headers.len()
            ),
            ("List users", "http://x.test/users", 1)
        );
        assert_eq!(
            (
                found[1].0.as_str(),
                found[1].1.method.as_str(),
                found[1].1.text.as_str(),
                found[1].1.body
            ),
            ("create", "POST", "{\"a\": 1}", 1)
        );
        assert_eq!(from_http("GET https://a.b/c").len(), 1);
    }

    #[test]
    fn sends_a_real_request() {
        use std::io::{Read, Write};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        let thread = std::thread::spawn(move || {
            let (mut stream, _) = server.accept().unwrap();
            let mut seen = Vec::new();
            let mut chunk = [0; 4096];
            while !seen.ends_with(b"{\"a\":1}") {
                let count = stream.read(&mut chunk).unwrap();
                seen.extend_from_slice(&chunk[..count]);
            }
            stream.write_all(b"HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nContent-Length: 8\r\nConnection: close\r\n\r\n{\"ok\":1}").unwrap();
            String::from_utf8(seen).unwrap()
        });
        let request = Request {
            method: "POST".into(),
            url: format!("127.0.0.1:{port}/x"),
            body: 1,
            text: "{\"a\":1}".into(),
            ..Default::default()
        };
        let folder = std::env::temp_dir().join(format!("editar-api-test-{}", std::process::id()));
        let config = request.config(&folder.join("request"), false);
        let (response, text, _) =
            perform(config, request.text.clone(), folder.clone(), Arc::default()).unwrap();
        std::fs::remove_dir_all(folder).unwrap();
        assert_eq!((response.status, text.as_str()), (201, "{\n  \"ok\": 1\n}"));
        assert!(
            thread
                .join()
                .unwrap()
                .contains("Content-Type: application/json")
        );
    }
}
