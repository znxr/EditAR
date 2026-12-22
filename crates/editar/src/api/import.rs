use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use regex::Regex;
use serde_json::{Map, Value, json};
use tree_sitter::Node;

use super::{METHODS, Pair, Request};

const MAX_DEPTH: usize = 100;

#[derive(Default)]
pub struct Import {
    pub requests: Vec<Request>,
    pub variables: Vec<String>,
    pub server: Option<String>,
}

fn yaml(
    node: Node,
    text: &str,
    anchors: &mut HashMap<String, Value>,
    depth: usize,
) -> Option<Value> {
    if depth > MAX_DEPTH {
        return None;
    }
    let raw = &text[node.byte_range()];
    let children: Vec<Node> = node
        .named_children(&mut node.walk())
        .filter(|child| child.kind() != "comment")
        .collect();
    let mut inner = |node: Node| yaml(node, text, anchors, depth + 1);
    Some(match node.kind() {
        "block_mapping" | "flow_mapping" => {
            let mut map = Map::new();
            for pair in children {
                let key = match inner(pair.child_by_field_name("key").unwrap_or(pair)) {
                    Some(Value::String(key)) => key,
                    Some(key) => key.to_string(),
                    None => continue,
                };
                let value = pair
                    .child_by_field_name("value")
                    .and_then(&mut inner)
                    .unwrap_or(Value::Null);
                match value {
                    Value::Object(other) if key == "<<" => {
                        other.into_iter().for_each(|(key, value)| {
                            map.entry(key).or_insert(value);
                        })
                    }
                    value => {
                        map.insert(key, value);
                    }
                }
            }
            Value::Object(map)
        }
        "block_sequence" | "flow_sequence" => Value::Array(
            children
                .into_iter()
                .map(|child| inner(child).unwrap_or(Value::Null))
                .collect(),
        ),
        "flow_pair" => {
            let key = node
                .child_by_field_name("key")
                .map(|key| text[key.byte_range()].to_string())
                .unwrap_or_default();
            json!({ key: node.child_by_field_name("value").and_then(inner) })
        }
        "double_quote_scalar" => {
            let joined = folded(raw).replace("\\/", "/");
            serde_json::from_str(&joined).unwrap_or_else(|_| json!(joined.trim_matches('"')))
        }
        "single_quote_scalar" => {
            json!(folded(raw[1..raw.len() - 1].trim_matches('\n')).replace("''", "'"))
        }
        "block_scalar" => {
            let (head, body) = raw.split_once('\n').unwrap_or((raw, ""));
            let indent = body
                .lines()
                .filter(|line| !line.trim().is_empty())
                .map(|line| line.len() - line.trim_start().len())
                .min()
                .unwrap_or(0);
            let lines: Vec<&str> = body
                .lines()
                .map(|line| line.get(indent..).unwrap_or(""))
                .collect();
            json!(
                lines
                    .join(if head.starts_with('>') { " " } else { "\n" })
                    .trim_end()
            )
        }
        "integer_scalar" | "float_scalar" => {
            serde_json::from_str(raw).unwrap_or_else(|_| json!(raw))
        }
        "boolean_scalar" => json!(raw.eq_ignore_ascii_case("true")),
        "null_scalar" => Value::Null,
        "string_scalar" => json!(folded(raw)),
        "alias" => anchors
            .get(raw.trim_start_matches('*'))
            .cloned()
            .unwrap_or(Value::Null),
        _ => {
            let anchor = children
                .iter()
                .find(|child| child.kind() == "anchor")
                .map(|child| text[child.byte_range()].trim_start_matches('&').to_string());
            let value = children
                .into_iter()
                .rfind(|child| !["anchor", "tag"].contains(&child.kind()))
                .and_then(inner)?;
            if let Some(anchor) = anchor {
                anchors.insert(anchor, value.clone());
            }
            value
        }
    })
}

fn folded(text: &str) -> String {
    if text.contains('\n') {
        text.lines().map(str::trim).collect::<Vec<_>>().join(" ")
    } else {
        text.into()
    }
}

fn parse(text: &str) -> Result<Value, String> {
    let text = text.trim_start_matches('\u{feff}');
    if text.trim_start().starts_with('{') {
        return serde_json::from_str(text)
            .map_err(|error| format!("the JSON is not valid: {error}"));
    }
    if text.trim_start().starts_with('<') {
        return Err("that is a web page. Use the address of the JSON or YAML file it shows".into());
    }
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&tree_sitter_yaml::LANGUAGE.into())
        .map_err(|error| error.to_string())?;
    let tree = parser
        .parse(text, None)
        .ok_or("the YAML could not be read")?;
    let root = tree.root_node();
    if root.has_error() {
        return Err("the YAML has errors".into());
    }
    let document = root
        .named_children(&mut root.walk())
        .find(|node| node.kind() == "document");
    document
        .and_then(|node| yaml(node, text, &mut HashMap::new(), 0))
        .ok_or("the file is empty".into())
}

struct Spec {
    top: Option<PathBuf>,
    files: HashMap<PathBuf, Value>,
}

type Place = (Value, PathBuf);

impl Spec {
    fn resolve(&mut self, value: &Value, here: &Path, seen: &mut Vec<String>) -> Place {
        let (mut value, mut here) = (value.clone(), here.to_path_buf());
        while let Some(target) = value["$ref"].as_str().map(str::to_string) {
            let mark = format!("{}|{target}", here.display());
            if seen.contains(&mark) {
                return (Value::Null, here);
            }
            seen.push(mark);
            let (file, pointer) = target.split_once('#').unwrap_or((&target, ""));
            if !file.is_empty() {
                let Some(path) = self.open(&here, file) else {
                    return (Value::Null, here);
                };
                here = path;
            }
            let pointer = pointer
                .replace("%7B", "{")
                .replace("%7D", "}")
                .replace("%7b", "{")
                .replace("%7d", "}");
            value = self
                .files
                .get(&here)
                .and_then(|file| file.pointer(&pointer))
                .cloned()
                .unwrap_or(Value::Null);
        }
        (value, here)
    }

    fn open(&mut self, here: &Path, file: &str) -> Option<PathBuf> {
        let top = self.top.clone()?;
        let path = here.parent()?.join(file).canonicalize().ok()?;
        let known = path
            .extension()
            .is_some_and(|end| ["json", "yaml", "yml"].iter().any(|known| end == *known));
        if !known || !path.starts_with(top) {
            return None;
        }
        if !self.files.contains_key(&path) {
            let value = parse(&std::fs::read_to_string(&path).ok()?).ok()?;
            self.files.insert(path.clone(), value);
        }
        Some(path)
    }

    fn sample(&mut self, schema: &Value, here: &Path, seen: &[String]) -> Value {
        let mut seen = seen.to_vec();
        let (schema, here) = self.resolve(schema, here, &mut seen);
        if seen.len() > 24 {
            return Value::Null;
        }
        let given = [
            &schema["example"],
            &schema["examples"][0],
            &schema["default"],
            &schema["const"],
            &schema["enum"][0],
        ]
        .into_iter()
        .find(|value| !value.is_null());
        if let Some(value) = given {
            return value.clone();
        }
        let mut map = Map::new();
        for part in schema["allOf"].as_array().into_iter().flatten() {
            if let Value::Object(part) = self.sample(part, &here, &seen) {
                map.extend(part);
            }
        }
        for (name, property) in schema["properties"].as_object().into_iter().flatten() {
            if property["readOnly"] != json!(true) {
                map.insert(name.clone(), self.sample(property, &here, &seen));
            }
        }
        if !map.is_empty() {
            return Value::Object(map);
        }
        if let Some(choice) = schema["oneOf"]
            .as_array()
            .or(schema["anyOf"].as_array())
            .and_then(|all| all.iter().find(|one| one["type"] != "null"))
        {
            return self.sample(choice, &here, &seen);
        }
        let kinds = schema["type"]
            .as_array()
            .and_then(|kinds| kinds.iter().find(|kind| *kind != "null"))
            .unwrap_or(&schema["type"]);
        match kinds.as_str() {
            Some("array") => json!([self.sample(&schema["items"], &here, &seen)]),
            None if !schema["items"].is_null() => {
                json!([self.sample(&schema["items"], &here, &seen)])
            }
            Some("integer" | "number") => schema["minimum"].as_i64().unwrap_or(0).into(),
            Some("boolean") => json!(false),
            Some("object") => json!({}),
            Some("string") => json!(format_sample(schema["format"].as_str().unwrap_or_default())),
            _ => Value::Null,
        }
    }

    fn media(&mut self, media: &Value, here: &Path) -> Value {
        if !media["example"].is_null() {
            return media["example"].clone();
        }
        if let Some(example) = media["examples"]
            .as_object()
            .and_then(|all| all.values().next())
            .cloned()
        {
            let (example, _) = self.resolve(&example, here, &mut Vec::new());
            if !example["value"].is_null() {
                return example["value"].clone();
            }
        }
        self.sample(&media["schema"], here, &[])
    }
}

fn format_sample(format: &str) -> &'static str {
    match format {
        "email" => "user@example.com",
        "date" => "2026-01-31",
        "date-time" => "2026-01-31T12:00:00Z",
        "time" => "12:00:00",
        "uuid" => "00000000-0000-0000-0000-000000000000",
        "uri" | "url" => "https://example.com",
        "ipv4" | "ip" => "127.0.0.1",
        _ => "",
    }
}

fn plain(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        Value::Array(all) if all.iter().all(|one| !one.is_object() && !one.is_array()) => {
            all.iter().map(plain).collect::<Vec<_>>().join(",")
        }
        value => value.to_string(),
    }
}

pub fn pairs_of(value: &Value) -> Vec<Pair> {
    value
        .as_object()
        .into_iter()
        .flatten()
        .map(|(key, value)| Pair {
            on: true,
            key: key.clone(),
            value: plain(value),
        })
        .collect()
}

fn set_body(request: &mut Request, value: &Value, kind: usize) {
    request.body = kind;
    request.form = pairs_of(value);
    request.text = if value.is_null() {
        String::new()
    } else if kind == 4 {
        plain(value)
    } else {
        serde_json::to_string_pretty(value).unwrap_or_default()
    };
}

fn openapi(root: Value, here: PathBuf, top: Option<PathBuf>) -> Import {
    let mut spec = Spec {
        top,
        files: HashMap::from([(here.clone(), root.clone())]),
    };
    let mut out = Import::default();
    let server = match root["servers"][0]["url"].as_str() {
        Some(url) => root["servers"][0]["variables"]
            .as_object()
            .into_iter()
            .flatten()
            .fold(url.to_string(), |url, (name, variable)| {
                url.replace(&format!("{{{name}}}"), &plain(&variable["default"]))
            }),
        None => match root["host"].as_str() {
            Some(host) => format!(
                "{}://{host}{}",
                root["schemes"][0].as_str().unwrap_or("https"),
                root["basePath"].as_str().unwrap_or_default()
            ),
            None => root["basePath"].as_str().unwrap_or_default().to_string(),
        },
    };
    let (origin, prefix) = split_origin(&server);
    let prefix = prefix.trim_end_matches('/').to_string();
    out.server = origin;
    for (path, item) in root["paths"].as_object().into_iter().flatten() {
        let (item, at) = spec.resolve(item, &here, &mut Vec::new());
        for (method, operation) in item.as_object().into_iter().flatten() {
            let method = method.to_uppercase();
            if !METHODS.contains(&method.as_str()) {
                continue;
            }
            let path = format!("{prefix}/{}", path.trim_start_matches('/'));
            let mut request = Request {
                method,
                url: format!("{{{{base_url}}}}{path}"),
                folder: operation["tags"][0]
                    .as_str()
                    .map_or_else(|| super::folder_of(&path), super::tidy),
                ..super::ApiStore::blank()
            };
            let mut fields = Map::new();
            let mut form = false;
            let mut named: Vec<String> = Vec::new();
            let own = operation["parameters"].as_array().into_iter().flatten();
            for parameter in own.chain(item["parameters"].as_array().into_iter().flatten()) {
                let (parameter, at) = spec.resolve(parameter, &at, &mut Vec::new());
                let (Some(name), Some(place)) =
                    (parameter["name"].as_str(), parameter["in"].as_str())
                else {
                    continue;
                };
                let mark = format!("{place} {name}");
                if named.contains(&mark) {
                    continue;
                }
                named.push(mark);
                let schema = if parameter["schema"].is_null() {
                    parameter.clone()
                } else {
                    parameter["schema"].clone()
                };
                let value = if !parameter["example"].is_null() || parameter["examples"].is_object()
                {
                    spec.media(&parameter, &at)
                } else {
                    spec.sample(&schema, &at, &[])
                };
                let pair = Pair {
                    on: parameter["required"] == json!(true),
                    key: name.into(),
                    value: plain(&value),
                };
                match place {
                    "query" => request.params.push(pair),
                    "header"
                        if !["accept", "content-type", "authorization"]
                            .contains(&name.to_lowercase().as_str()) =>
                    {
                        request.headers.push(pair)
                    }
                    "body" => set_body(&mut request, &value, 1),
                    "formData" => {
                        form = true;
                        fields.insert(name.into(), value);
                    }
                    _ => {}
                }
            }
            if form {
                let consumes = operation["consumes"][0]
                    .as_str()
                    .or(root["consumes"][0].as_str())
                    .unwrap_or_default();
                set_body(
                    &mut request,
                    &Value::Object(fields),
                    if consumes.contains("multipart") { 2 } else { 3 },
                );
            }
            let (body, at) = spec.resolve(&operation["requestBody"], &at, &mut Vec::new());
            let content = body["content"].as_object().cloned().unwrap_or_default();
            let kind = |name: &str| match name {
                name if name.contains("json") => 1,
                name if name.contains("multipart") => 2,
                name if name.contains("urlencoded") => 3,
                _ => 4,
            };
            if let Some((name, media)) = content.iter().min_by_key(|(name, _)| kind(name)) {
                let value = spec.media(media, &at);
                set_body(&mut request, &value, kind(name));
                if kind(name) == 4 || name.contains("+json") {
                    request.headers.push(Pair {
                        on: true,
                        key: "Content-Type".into(),
                        value: name.clone(),
                    });
                }
            }
            let security = if operation["security"].is_null() {
                &root["security"]
            } else {
                &operation["security"]
            };
            for name in security[0]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(name, _)| name)
            {
                let schemes = if root["securityDefinitions"].is_null() {
                    &root["components"]["securitySchemes"]
                } else {
                    &root["securityDefinitions"]
                };
                let (scheme, _) = spec.resolve(&schemes[name], &here, &mut Vec::new());
                let mut variable = |name: &str| {
                    if !out.variables.iter().any(|known| known == name) {
                        out.variables.push(name.into());
                    }
                    format!("{{{{{name}}}}}")
                };
                match (
                    scheme["type"].as_str().unwrap_or_default(),
                    scheme["scheme"]
                        .as_str()
                        .unwrap_or_default()
                        .to_lowercase()
                        .as_str(),
                ) {
                    ("basic", _) | ("http", "basic") => {
                        request.auth = 2;
                        request.secret = (variable("user"), variable("password"));
                    }
                    ("http" | "oauth2" | "openIdConnect", _) => {
                        request.auth = 1;
                        request.secret.1 = variable("token");
                    }
                    ("apiKey", _) => {
                        let pair = Pair {
                            on: true,
                            key: plain(&scheme["name"]),
                            value: variable("api_key"),
                        };
                        match scheme["in"].as_str() {
                            Some("header") if pair.key.eq_ignore_ascii_case("authorization") => {
                                request.auth = 1;
                                request.secret.1 = variable("token");
                            }
                            Some("header") => request.headers.push(pair),
                            Some("query") => request.params.push(pair),
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
            out.requests.push(request);
        }
    }
    out
}

pub fn split_origin(url: &str) -> (Option<String>, String) {
    match url.split_once("://") {
        Some((scheme, rest)) => {
            let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
            (Some(format!("{scheme}://{host}")), format!("/{path}"))
        }
        None => (None, url.into()),
    }
}

fn postman(items: &Value, folder: &str, auth: &Value, out: &mut Import, depth: usize) {
    for item in items
        .as_array()
        .into_iter()
        .flatten()
        .filter(|_| depth < MAX_DEPTH)
    {
        let auth = if item["auth"].is_null() {
            auth
        } else {
            &item["auth"]
        };
        if !item["item"].is_null() {
            postman(
                &item["item"],
                &super::tidy(&format!("{folder}/{}", plain(&item["name"]))),
                auth,
                out,
                depth + 1,
            );
            continue;
        }
        let source = &item["request"];
        let auth = if source["auth"].is_null() {
            auth
        } else {
            &source["auth"]
        };
        let raw = source["url"]["raw"]
            .as_str()
            .or(source["url"].as_str())
            .or(source.as_str())
            .unwrap_or_default();
        let list = |value: &Value| -> Vec<Pair> {
            value
                .as_array()
                .into_iter()
                .flatten()
                .map(|one| Pair {
                    on: one["disabled"] != json!(true),
                    key: plain(&one["key"]),
                    value: plain(&one["value"]),
                })
                .filter(|one| !one.key.is_empty())
                .collect()
        };
        let (origin, path) = split_origin(raw.split('?').next().unwrap_or_default());
        let path = path
            .split('/')
            .map(|part| {
                part.strip_prefix(':')
                    .map_or(part.into(), |name| format!("{{{name}}}"))
            })
            .collect::<Vec<_>>()
            .join("/");
        let host = path
            .strip_prefix("{{")
            .and_then(|rest| rest.split_once("}}"))
            .map(|(name, _)| name.to_string());
        if path.is_empty() {
            continue;
        }
        out.server = out
            .server
            .take()
            .or(origin.filter(|origin| !origin.contains("{{")));
        let mut request = Request {
            method: source["method"].as_str().unwrap_or("GET").to_uppercase(),
            url: if host.is_some() {
                path
            } else {
                format!("{{{{base_url}}}}/{}", path.trim_start_matches('/'))
            },
            folder: folder.into(),
            ..super::ApiStore::blank()
        };
        out.variables
            .extend(host.filter(|host| host != "base_url" && !out.variables.contains(host)));
        for header in list(&source["header"]) {
            request
                .headers
                .retain(|known| !known.key.eq_ignore_ascii_case(&header.key));
            request.headers.push(header);
        }
        request.params = match source["url"]["query"].as_array() {
            Some(_) => list(&source["url"]["query"]),
            None => raw
                .split_once('?')
                .into_iter()
                .flat_map(|(_, query)| query.split('&'))
                .map(|pair| pair.split_once('=').unwrap_or((pair, "")))
                .map(|(key, value)| Pair {
                    on: true,
                    key: key.into(),
                    value: value.into(),
                })
                .collect(),
        };
        let body = &source["body"];
        match body["mode"].as_str() {
            Some("raw") => {
                let text = plain(&body["raw"]);
                let value = serde_json::from_str::<Value>(&text).ok();
                request.body = if value.is_some() || body["options"]["raw"]["language"] == "json" {
                    1
                } else {
                    4
                };
                request.form = value.as_ref().map(pairs_of).unwrap_or_default();
                request.text = text;
            }
            Some(mode @ ("formdata" | "urlencoded")) => {
                request.body = if mode == "formdata" { 2 } else { 3 };
                request.form = list(&body[mode]);
            }
            _ => {}
        }
        let secret = |kind: &str, key: &str| {
            auth[kind]
                .as_array()
                .into_iter()
                .flatten()
                .find(|one| one["key"] == key)
                .map(|one| plain(&one["value"]))
                .filter(|value| !value.is_empty())
        };
        match auth["type"].as_str() {
            Some("bearer") => {
                request.auth = 1;
                request.secret.1 = secret("bearer", "token").unwrap_or("{{token}}".into());
            }
            Some("basic") => {
                request.auth = 2;
                request.secret = (
                    secret("basic", "username").unwrap_or("{{user}}".into()),
                    secret("basic", "password").unwrap_or("{{password}}".into()),
                );
            }
            _ => {}
        }
        out.requests.push(request);
    }
}

pub fn read(source: &str, root: &Path) -> Result<Import, String> {
    let remote = source.contains("://");
    let (text, here) = if remote {
        let output = crate::os::command("curl")
            .args([
                "-q",
                "-sSfL",
                "--compressed",
                "--max-time",
                "30",
                "--max-filesize",
                "50000000",
                "--proto",
                "=http,https",
                "--proto-redir",
                "=http,https",
                "--",
            ])
            .arg(source)
            .output()
            .map_err(|error| format!("curl could not run: {error}"))?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr)
                .trim()
                .trim_start_matches("curl: ")
                .to_string());
        }
        (
            String::from_utf8_lossy(&output.stdout).into_owned(),
            PathBuf::from(source),
        )
    } else {
        let path = root
            .join(source)
            .canonicalize()
            .map_err(|error| format!("{source}: {error}"))?;
        (
            std::fs::read_to_string(&path).map_err(|error| format!("{source}: {error}"))?,
            path,
        )
    };
    let value = parse(&text)?;
    let mut out = if value["info"]["schema"]
        .as_str()
        .is_some_and(|schema| schema.contains("getpostman"))
        || value["item"].is_array()
    {
        let mut out = Import::default();
        postman(&value["item"], "", &value["auth"], &mut out, 0);
        out
    } else if value["openapi"].is_null() && value["swagger"].is_null() {
        return Err("it is not an OpenAPI, Swagger or Postman file".into());
    } else {
        let top = crate::os::real(root)
            .ok()
            .filter(|root| here.starts_with(root))
            .or(here.parent().map(Path::to_path_buf))
            .filter(|_| !remote);
        openapi(value, here, top)
    };
    let used: String = out
        .requests
        .iter()
        .map(|request| request.json().to_string())
        .collect();
    for name in ["token", "user", "password"] {
        if used.contains(&format!("{{{{{name}}}}}"))
            && !out.variables.iter().any(|known| known == name)
        {
            out.variables.push(name.into());
        }
    }
    if remote && out.server.is_none() {
        out.server = split_origin(source).0;
    }
    Ok(out)
}

pub fn find(root: &Path) -> Vec<String> {
    let name =
        Regex::new(r"(?i)(openapi|swagger|api[-_]?docs?|postman).*\.(json|ya?ml)$").expect("valid");
    let mark =
        Regex::new(r#"(?m)^\s*["']?(openapi|swagger)["']?\s*:|getpostman\.com"#).expect("valid");
    let mut walker = ignore::WalkBuilder::new(root);
    let files = walker
        .hidden(true)
        .git_ignore(false)
        .filter_entry(|entry| {
            !["node_modules", "vendor", "target", "dist"]
                .iter()
                .any(|skip| entry.file_name() == *skip)
        })
        .build()
        .flatten();
    let mut out: Vec<String> = files
        .filter(|entry| {
            entry.file_type().is_some_and(|kind| kind.is_file())
                && name.is_match(&entry.file_name().to_string_lossy())
        })
        .filter(|entry| {
            use std::io::Read;
            let mut head = Vec::new();
            let read = std::fs::File::open(entry.path())
                .and_then(|file| file.take(4_000).read_to_end(&mut head));
            let head = String::from_utf8_lossy(&head).into_owned();
            read.is_ok()
                && (mark.is_match(&head)
                    || head.contains("\"openapi\"")
                    || head.contains("\"swagger\""))
        })
        .filter_map(|entry| Some(crate::os::slashed(entry.path().strip_prefix(root).ok()?)))
        .take(20)
        .collect();
    out.sort_by_key(|path| (path.to_lowercase().contains("postman"), path.len()));
    out
}

fn balanced(text: &str) -> &str {
    let (mut depth, mut quote, mut escaped) = (0, None, false);
    for (at, c) in text.char_indices() {
        match (quote, c) {
            _ if escaped => escaped = false,
            (Some(_), '\\') => escaped = true,
            (Some(open), c) if c == open => quote = None,
            (Some(_), _) => {}
            (None, '\'' | '"') => quote = Some(c),
            (None, '[' | '(' | '{') => depth += 1,
            (None, ']' | ')' | '}') => {
                depth -= 1;
                if depth == 0 {
                    return &text[..at + 1];
                }
            }
            _ => {}
        }
    }
    text
}

fn rules(text: &str) -> Vec<(String, String)> {
    let start = Regex::new(r#"^\s*["']([\w.*-]+)["']\s*=>\s*"#).expect("valid");
    let body = balanced(text);
    let mut rest = body.strip_prefix('[').unwrap_or_default();
    let mut out = Vec::new();
    while !rest.is_empty() {
        let (mut end, mut skip) = (rest.len(), 0);
        for (at, c) in rest.char_indices() {
            if at < skip {
                continue;
            }
            match c {
                '[' | '(' | '{' => skip = at + balanced(&rest[at..]).len(),
                '\'' | '"' => {
                    skip = rest[at + 1..]
                        .find(c)
                        .map_or(rest.len(), |close| at + close + 2)
                }
                ',' | ']' => {
                    end = at;
                    break;
                }
                _ => {}
            }
        }
        if let Some(found) = start.captures(&rest[..end]) {
            out.push((found[1].to_string(), rest[found[0].len()..end].to_string()));
        }
        rest = rest.get(end + 1..).unwrap_or_default();
    }
    out
}

fn place(into: &mut Value, path: &[&str], value: Value) {
    let Some((first, rest)) = path.split_first() else {
        if !(into.is_object() || into.is_array())
            || into.as_array().is_some_and(Vec::is_empty) && !value.is_null()
        {
            *into = value;
        }
        return;
    };
    if *first == "*" {
        if !into.is_array() || into.as_array().is_some_and(Vec::is_empty) {
            *into = json!([null]);
        }
        place(&mut into[0], rest, value);
    } else {
        if !into.is_object() {
            *into = json!({});
        }
        place(&mut into[*first], rest, value);
    }
}

fn rule_sample(rule: &str) -> Value {
    let words: Vec<&str> = rule
        .split(|c: char| !(c.is_alphanumeric() || "_:,.-".contains(c)))
        .filter(|word| !word.is_empty())
        .collect();
    let has = |names: &[&str]| {
        words
            .iter()
            .any(|word| names.contains(&word.split(':').next().unwrap_or_default()))
    };
    if let Some(first) = words
        .iter()
        .find_map(|word| word.strip_prefix("in:"))
        .and_then(|all| all.split(',').next())
    {
        return json!(first);
    }
    match () {
        _ if has(&["array", "list"]) => json!([]),
        _ if has(&["integer", "int", "numeric", "decimal", "digits"]) => json!(0),
        _ if has(&["boolean", "bool"]) => json!(false),
        _ => json!(
            ["email", "date", "uuid", "url", "ip"]
                .into_iter()
                .find(|name| has(&[name]))
                .map(format_sample)
                .unwrap_or_default()
        ),
    }
}

fn locate(root: &Path, class: &str) -> Option<PathBuf> {
    Some(
        root.join("app")
            .join(
                class
                    .trim_start_matches('\\')
                    .strip_prefix("App\\")?
                    .replace('\\', "/"),
            )
            .with_extension("php"),
    )
}

fn full_name(code: &str, class: &str, name: &str) -> Option<String> {
    if ["self", "static"].contains(&name) {
        return Some(class.into());
    }
    let import = Regex::new(&format!(
        r"(?m)^use\s+([\\\w]+\\{0}|[\\\w]+\s+as\s+{0});",
        regex::escape(name)
    ))
    .ok()?;
    Some(match import.captures(code) {
        Some(found) => found[1].split_whitespace().next()?.to_string(),
        None if name.contains('\\') => name.to_string(),
        None => format!("{}\\{name}", class.rsplit_once('\\')?.0),
    })
}

fn reads(
    root: &Path,
    class: &str,
    method: &str,
    depth: usize,
    out: &mut Vec<(String, String)>,
) -> Option<()> {
    let code = std::fs::read_to_string(locate(root, class)?).ok()?;
    let rest = &code[code.find(&format!("function {method}("))?..];
    let body = balanced(&rest[rest.find('{')?..]);
    let single = Regex::new(r#"request(?:\(\))?->(?:input|post|get|query|string|integer|boolean|date|file)\(\s*['"]([\w.]+)['"]|\$request\[['"](\w+)['"]\]|\brequest\(\s*['"]([\w.]+)['"]|\$request->(\w+)\b\s*(?:[^\w\s(]|$)"#).expect("valid");
    let several = Regex::new(r"request[^;]*->only\(([^)]*)\)").expect("valid");
    let word = Regex::new(r#"['"]([\w.]+)['"]"#).expect("valid");
    let mut found: Vec<(usize, String)> = single
        .captures_iter(body)
        .filter_map(|found| {
            Some((
                found.get(0)?.start(),
                (1..5).find_map(|at| found.get(at))?.as_str().to_string(),
            ))
        })
        .collect();
    found.extend(several.captures_iter(body).flat_map(|found| {
        word.captures_iter(found.get(1).map_or("", |list| list.as_str()))
            .map(move |one| {
                (
                    found.get(0).map_or(0, |all| all.start()),
                    one[1].to_string(),
                )
            })
            .collect::<Vec<_>>()
    }));
    found.sort_by_key(|(at, _)| *at);
    for (_, name) in found {
        if !out.iter().any(|(known, _)| *known == name)
            && ![
                "headers",
                "attributes",
                "query",
                "request",
                "server",
                "files",
                "cookies",
            ]
            .contains(&name.as_str())
        {
            let rule = if name.ends_with("email") { "email" } else { "" };
            out.push((name, rule.into()));
        }
    }
    let calls =
        Regex::new(r"([\\\w]+)::(\w+)\(\$request\b|\$this->(\w+)\(\$request\b").expect("valid");
    for call in calls.captures_iter(body).filter(|_| depth < 3) {
        let (name, method) = match call.get(3) {
            Some(own) => ("self", own.as_str()),
            None => (call.get(1)?.as_str(), call.get(2)?.as_str()),
        };
        if let Some(class) = full_name(&code, class, name) {
            reads(root, &class, method, depth + 1, out);
        }
    }
    Some(())
}

pub fn laravel_fields(root: &Path, action: &str) -> Option<(Value, bool, Vec<String>)> {
    let (class, method) = action.split_once('@').unwrap_or((action, "__invoke"));
    let code = std::fs::read_to_string(locate(root, class)?).ok()?;
    let start = code.find(&format!("function {method}("))?;
    let rest = &code[start..];
    let signature = balanced(&rest[rest.find('(')?..]);
    let typed = Regex::new(r"([\\\w]+)\s+\$\w+").expect("valid");
    let form = typed.captures_iter(signature).find_map(|found| {
        let text =
            std::fs::read_to_string(locate(root, &full_name(&code, class, &found[1])?)?).ok()?;
        let at = text.find("function rules(")?;
        let body = &text[at..];
        Some(body[body.find("return")? + 6..].trim_start().to_string())
    });
    let text = form.or_else(|| {
        let body = &rest[rest.find('{')?..];
        let body = balanced(body);
        let at = body.find("->validate(").or(body.find("Validator::make("))?;
        Some(body[at + body[at..].find('[')?..].to_string())
    });
    let mut found = text.map(|text| rules(&text)).unwrap_or_default();
    if found.is_empty() {
        reads(root, class, method, 0, &mut found);
    }
    let mut value = json!({});
    for (name, rule) in &found {
        place(
            &mut value,
            &name.split('.').collect::<Vec<_>>(),
            rule_sample(rule),
        );
    }
    let files = found.iter().any(|(_, rule)| {
        ["file", "image", "mimes", "mimetypes"].iter().any(|kind| {
            rule.split(|c: char| !c.is_alphanumeric())
                .any(|word| word == *kind)
        })
    });
    let required = found
        .iter()
        .filter(|(_, rule)| {
            rule.split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .any(|word| word == "required")
        })
        .map(|(name, _)| name.clone())
        .collect();
    (!found.is_empty()).then_some((value, files, required))
}

pub fn laravel(root: &Path, routes: &Value) -> Import {
    let mut requests = Vec::new();
    for route in routes.as_array().into_iter().flatten() {
        let (Some(method), Some(uri)) = (route["method"].as_str(), route["uri"].as_str()) else {
            continue;
        };
        let method = method.split('|').next().unwrap_or("GET").to_string();
        let uri = uri.trim_matches('/');
        if uri.starts_with('_') {
            continue;
        }
        let mut request = Request {
            method,
            url: format!("{{{{base_url}}}}/{uri}"),
            folder: super::folder_of(uri),
            ..super::ApiStore::blank()
        };
        let fields = route["action"]
            .as_str()
            .and_then(|action| laravel_fields(root, action));
        if matches!(request.method.as_str(), "POST" | "PUT" | "PATCH") {
            match fields {
                Some((value, files, _)) => {
                    set_body(&mut request, &value, if files { 2 } else { 1 })
                }
                None => (request.body, request.text) = (1, "{\n  \n}".into()),
            }
        } else if let Some((value, _, required)) = fields {
            request.params = pairs_of(&value)
                .into_iter()
                .map(|pair| Pair {
                    on: required.contains(&pair.key),
                    ..pair
                })
                .collect();
        }
        requests.push(request);
    }
    Import {
        requests,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("editar-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn write(root: &Path, name: &str, text: &str) {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn reads_yaml() {
        let text = "a: 1\nb: 'it''s'\n\"c\": \"x\\ny\"\nd: [1, two, {e: true}]\nf:\n  - g: ~\n    h: 2.5\n  - plain text\ni: |\n  one\n  two\nj: >-\n  one\n  two\nk: &base {x: 1}\nl:\n  <<: *base\n  y: 2 # note\n200:\n  m: '{{v}}'\nn:\n";
        assert_eq!(
            parse(text).unwrap(),
            json!({ "a": 1, "b": "it's", "c": "x\ny", "d": [1, "two", { "e": true }], "f": [{ "g": null, "h": 2.5 }, "plain text"], "i": "one\ntwo", "j": "one two", "k": { "x": 1 }, "l": { "x": 1, "y": 2 }, "200": { "m": "{{v}}" }, "n": null })
        );
        assert!(parse("<html>").is_err() && parse("a: [1").is_err());
    }

    #[test]
    fn openapi_three() {
        let root = folder("openapi");
        write(
            &root,
            "docs/openapi.yaml",
            "openapi: 3.0.0\nservers:\n  - url: 'https://x.test/{v}'\n    variables: {v: {default: v1}}\nsecurity:\n  - Key: []\n    Jwt: []\ncomponents:\n  securitySchemes:\n    Key: {type: apiKey, in: header, name: X-Key}\n    Jwt: {type: http, scheme: bearer}\n  schemas:\n    Node:\n      type: object\n      properties:\n        id: {type: integer, readOnly: true}\n        name: {type: string, example: Ana}\n        child: {$ref: '#/components/schemas/Node'}\npaths:\n  /login:\n    $ref: './login.yaml'\n  /nodes/{id}:\n    parameters:\n      - {name: id, in: path, required: true, schema: {type: integer}}\n    put:\n      security: []\n      parameters:\n        - {name: page, in: query, schema: {type: integer, default: 2}}\n      requestBody:\n        content:\n          application/json:\n            schema: {$ref: '#/components/schemas/Node'}\n  /secret:\n    $ref: '../../outside.yaml'\n",
        );
        write(
            &root,
            "docs/login.yaml",
            "post:\n  tags: [Auth]\n  requestBody:\n    content:\n      application/json:\n        schema:\n          type: object\n          properties:\n            email: {type: string, format: email}\n            password: {type: string}\n            remember: {type: [boolean, 'null']}\n",
        );
        let found = read("docs/openapi.yaml", &root).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(found.requests.len(), 2);
        let login = &found.requests[0];
        assert_eq!(
            (
                login.method.as_str(),
                login.url.as_str(),
                login.folder.as_str(),
                login.body,
                login.auth
            ),
            ("POST", "{{base_url}}/v1/login", "Auth", 1, 1)
        );
        assert_eq!(
            serde_json::from_str::<Value>(&login.text).unwrap(),
            json!({ "email": "user@example.com", "password": "", "remember": false })
        );
        assert_eq!(
            login
                .form
                .iter()
                .map(|pair| pair.key.as_str())
                .collect::<Vec<_>>(),
            ["email", "password", "remember"]
        );
        assert!(
            login
                .headers
                .iter()
                .any(|pair| pair.key == "X-Key" && pair.value == "{{api_key}}")
        );
        let put = &found.requests[1];
        assert_eq!(
            (put.auth, put.params[0].value.as_str(), put.params[0].on),
            (0, "2", false)
        );
        assert_eq!(
            serde_json::from_str::<Value>(&put.text).unwrap(),
            json!({ "name": "Ana", "child": null })
        );
        assert_eq!(
            (found.server.as_deref(), found.variables),
            (
                Some("https://x.test"),
                vec!["api_key".to_string(), "token".into()]
            )
        );
    }

    #[test]
    fn swagger_two_and_postman() {
        let root = folder("swagger");
        write(
            &root,
            "swagger.json",
            r##"{"swagger":"2.0","basePath":"/api","paths":{"/a":{"post":{"consumes":["application/x-www-form-urlencoded"],"parameters":[{"name":"q","in":"formData","type":"string","default":"x"}]}},"/b":{"post":{"parameters":[{"name":"body","in":"body","schema":{"$ref":"#/definitions/B"}}]}}},"definitions":{"B":{"type":"object","properties":{"n":{"type":"integer"}}}}}"##,
        );
        write(
            &root,
            "my.postman_collection.json",
            r#"{"info":{"schema":"https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},"auth":{"type":"bearer"},"item":[{"name":"Auth","item":[{"name":"Login","request":{"method":"POST","auth":{"type":"noauth"},"header":[],"body":{"mode":"raw","raw":"{\"email\":\"a@b.c\"}"},"url":{"raw":"https://x.test/users/:id?page=1"}}}]},{"name":"Me","request":{"method":"GET","url":"{{host}}/me"}}]}"#,
        );
        write(&root, "package.json", "{}");
        assert_eq!(find(&root), ["swagger.json", "my.postman_collection.json"]);
        let found = read("swagger.json", &root).unwrap().requests;
        assert_eq!(
            (
                found[0].url.as_str(),
                found[0].body,
                found[0].form[0].value.as_str()
            ),
            ("{{base_url}}/api/a", 3, "x")
        );
        assert_eq!(found[1].text, "{\n  \"n\": 0\n}");
        let found = read("my.postman_collection.json", &root).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        let login = &found.requests[0];
        assert_eq!(
            (
                login.url.as_str(),
                login.folder.as_str(),
                login.auth,
                login.body,
                login.params.len(),
                login.form[0].value.as_str()
            ),
            ("{{base_url}}/users/{id}", "Auth", 0, 1, 1, "a@b.c")
        );
        assert_eq!(
            (
                found.requests[1].url.as_str(),
                found.requests[1].auth,
                found.variables
            ),
            ("{{host}}/me", 1, vec!["host".to_string(), "token".into()])
        );
    }

    #[test]
    fn laravel_rules() {
        let root = folder("rules");
        write(
            &root,
            "app/Http/Controllers/AuthController.php",
            "<?php\nnamespace App\\Http\\Controllers;\nuse App\\Http\\Requests\\LoginRequest;\nclass AuthController {\n  public function login(LoginRequest $request, Other $o) {}\n  public function store(Request $request) {\n    $data = $request->validate([\n      'name' => ['required', 'string', Rule::unique('users')->ignore(1)],\n      'items' => 'array',\n      'items.*.id' => 'required|integer',\n      'kind' => 'in:big,small',\n      'photo' => 'nullable|image',\n    ]);\n  }\n  public function none() {}\n  public function loose(Request $request) { $a = $request->input('email'); return Auth::login($request); }\n}\n",
        );
        write(
            &root,
            "app/Http/Controllers/Auth.php",
            "<?php\nclass Auth { static function login($request) { $c = collect($request->post())->only('email', 'password'); $x = $request->remember; $request->user(); } }",
        );
        write(
            &root,
            "app/Http/Requests/LoginRequest.php",
            "<?php\nclass LoginRequest {\n  public function rules()\n  {\n    return [\n      'email' => 'bail|required|email',\n      'password' => 'bail|required|string|max:191',\n    ];\n  }\n}\n",
        );
        let routes = json!([
            { "method": "POST", "uri": "api/auth/login", "action": "App\\Http\\Controllers\\AuthController@login" },
            { "method": "POST", "uri": "api/things", "action": "App\\Http\\Controllers\\AuthController@store" },
            { "method": "POST", "uri": "api/loose", "action": "App\\Http\\Controllers\\AuthController@loose" },
            { "method": "GET|HEAD", "uri": "api/none/{id}", "action": "App\\Http\\Controllers\\AuthController@none" }
        ]);
        let found = laravel(&root, &routes).requests;
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&found[0].text).unwrap(),
            json!({ "email": "user@example.com", "password": "" })
        );
        assert_eq!(
            (
                serde_json::from_str::<Value>(&found[1].text).unwrap(),
                found[1].body
            ),
            (
                json!({ "name": "", "items": [{ "id": 0 }], "kind": "big", "photo": "" }),
                2
            )
        );
        assert_eq!(
            serde_json::from_str::<Value>(&found[2].text).unwrap(),
            json!({ "email": "user@example.com", "password": "", "remember": "" })
        );
        assert_eq!(
            (
                found[3].body,
                found[3].method.as_str(),
                found[3].folder.as_str()
            ),
            (0, "GET", "api/none")
        );
    }
}
