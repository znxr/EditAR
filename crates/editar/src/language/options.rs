use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use ui::{Switch, prelude::*};

use crate::{git, language::lsp::Lsp, language::store, language::tools, settings, workspace::act};

const SHOWN: usize = 60;
const FILES: [(&str, &str, &str); 5] = [
    (
        "codebook",
        "codebook.toml",
        "dictionaries = [\"en_us\"]\nwords = []\nignore_paths = []\n",
    ),
    ("clangd", ".clangd", "CompileFlags:\n  Add: []\n"),
    (
        "bash-language-server",
        ".shellcheckrc",
        "# disable=SC2034\n",
    ),
    (
        "phpstan",
        "phpstan.neon",
        "parameters:\n    level: 5\n    paths:\n        - app\n",
    ),
    (
        "phpcs",
        "phpcs.xml",
        "<?xml version=\"1.0\"?>\n<ruleset name=\"Project\">\n    <rule ref=\"PSR12\"/>\n    <file>app</file>\n</ruleset>\n",
    ),
];
const OWN: &[(&str, &str, &str, &str)] = &[
    (
        "codebook",
        "diagnosticSeverity",
        "information|hint|warning|error",
        "How visible each spelling mistake is.",
    ),
    (
        "codebook",
        "checkWhileTyping",
        "true",
        "When off, it checks when you save.",
    ),
    (
        "gopls",
        "staticcheck",
        "false",
        "Adds the checks of staticcheck.io.",
    ),
    (
        "gopls",
        "gofumpt",
        "false",
        "Formats with gofumpt, a stricter gofmt.",
    ),
    (
        "gopls",
        "usePlaceholders",
        "false",
        "Fills in the parameters when it completes a function.",
    ),
];

#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    path: Vec<String>,
    about: String,
    kind: Kind,
    default: Value,
}

#[derive(Clone, Debug, PartialEq)]
enum Kind {
    Flag,
    Number,
    Text,
    Choice(Vec<Value>),
    List,
    Raw,
}

fn plain(text: &str) -> String {
    let first = text
        .split("\n\n")
        .next()
        .unwrap_or_default()
        .replace(['`', '#'], "");
    let words = first.split_whitespace().collect::<Vec<_>>().join(" ");
    if words.chars().count() > 260 {
        words.chars().take(257).collect::<String>() + "…"
    } else {
        words
    }
}

fn fields(server: &str, schema: &Value, names: &Value) -> Vec<Field> {
    let parts = &schema["contributes"]["configuration"];
    let groups: Vec<&Value> = match parts {
        Value::Array(all) => all.iter().collect(),
        Value::Null => vec![schema],
        one => vec![one],
    };
    let named = |text: &str| {
        text.strip_prefix('%')
            .and_then(|text| text.strip_suffix('%'))
            .and_then(|key| names[key].as_str().or(names[key]["message"].as_str()))
            .unwrap_or(text)
            .to_string()
    };
    let wanted = |key: &str| {
        let useless = [
            ".trace",
            "server.path",
            "serverPath",
            "executablePath",
            ".runtime",
            "enableTelemetry",
            "experimental.serverPath",
        ]
        .iter()
        .any(|part| key.contains(part));
        let inner = key.strip_prefix("rust-analyzer.").unwrap_or_default();
        let only_code = [
            "restartServer",
            "show",
            "testExplorer",
            "initializeStopped",
            "projectCreation.",
            "runnables.",
            "debug.",
            "server.",
            "statusBar.",
            "cargoRunner",
            "typing.continueComments",
            "diagnostics.previewRustc",
            "diagnostics.useRustc",
        ];
        !useless
            && !only_code.iter().any(|start| inner.starts_with(start))
            && (server != "typescript-language-server"
                || key.contains(".format.")
                || key.contains(".inlayHints."))
    };
    let mut out = Vec::new();
    for (key, item) in groups
        .iter()
        .filter_map(|group| group["properties"].as_object())
        .flatten()
    {
        if !wanted(key)
            || !item["deprecationMessage"].is_null()
            || !item["markdownDeprecationMessage"].is_null()
            || item["deprecated"] == true
        {
            continue;
        }
        let kinds: Vec<&str> = item["type"].as_array().map_or_else(
            || item["type"].as_str().into_iter().collect(),
            |all| all.iter().filter_map(Value::as_str).collect(),
        );
        let has = |name: &str| kinds.contains(&name);
        let kind = if let Some(options) = item["enum"].as_array() {
            Kind::Choice(options.clone())
        } else if has("boolean") && kinds.iter().all(|kind| ["boolean", "null"].contains(kind)) {
            Kind::Flag
        } else if has("string") && !has("array") && !has("object") {
            Kind::Text
        } else if (has("number") || has("integer")) && !has("object") {
            Kind::Number
        } else if has("array")
            && ["string", ""].contains(&item["items"]["type"].as_str().unwrap_or_default())
            && item["items"]["anyOf"].is_null()
            && !has("object")
        {
            Kind::List
        } else {
            Kind::Raw
        };
        let about = ["markdownDescription", "description"]
            .into_iter()
            .find_map(|name| item[name].as_str())
            .map(named)
            .unwrap_or_default();
        let path = if key.contains('.') {
            key.split('.').map(str::to_string).collect()
        } else {
            vec![server.to_string(), key.clone()]
        };
        out.push(Field {
            path,
            about: plain(&about),
            kind,
            default: item["default"].clone(),
        });
    }
    out
}

fn load(server: &str) -> Result<Vec<Field>, String> {
    let own: Vec<_> = OWN
        .iter()
        .filter(|(name, ..)| *name == server)
        .map(|(name, key, kind, about)| {
            let choices: Vec<Value> = kind.split('|').map(|one| json!(one)).collect();
            let flag = kind.parse::<bool>().ok();
            Field {
                path: vec![name.to_string(), key.to_string()],
                about: about.to_string(),
                default: flag.map_or(choices[0].clone(), |flag| json!(flag)),
                kind: if flag.is_some() {
                    Kind::Flag
                } else {
                    Kind::Choice(choices)
                },
            }
        })
        .collect();
    if !own.is_empty() {
        return Ok(own);
    }
    if let Some(tool) = tools::named(server) {
        return Ok(tool
            .flags
            .iter()
            .map(|(key, flag)| Field {
                path: vec![server.into(), key.to_string()],
                about: format!("Passed as {flag}"),
                kind: Kind::Text,
                default: Value::Null,
            })
            .collect());
    }
    let Some(url) = store::schema_of(server).filter(|_| server != "clangd") else {
        return Ok(Vec::new());
    };
    let folder = settings::cache_dir().join("schemas");
    std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    let get = |url: &str, name: String| -> Result<Value, String> {
        let file = folder.join(name);
        let recent = std::fs::metadata(&file)
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|time| time.elapsed().ok())
            .is_some_and(|age| age.as_secs() < 7 * 86_400);
        let read = || {
            std::fs::read_to_string(&file)
                .ok()
                .and_then(|text| settings::parse(&text).ok())
        };
        if recent && let Some(value) = read() {
            return Ok(value);
        }
        let part = file.with_extension(format!("{}.part", std::process::id()));
        let outcome = store::download(url, &part)
            .and_then(|_| std::fs::rename(&part, &file).map_err(|error| error.to_string()));
        read().ok_or(
            outcome
                .err()
                .unwrap_or("The list of options could not be read".into()),
        )
    };
    let safe = server.replace('/', "-");
    let schema = get(&url, format!("{safe}.json"))?;
    let names = if schema.to_string().contains("\"%") {
        get(
            &url.replace("package.json", "package.nls.json"),
            format!("{safe}.nls.json"),
        )
        .unwrap_or_default()
    } else {
        Value::Null
    };
    Ok(fields(server, &schema, &names))
}

pub fn schema() -> Value {
    let installed = crate::language::lsp::SERVERS
        .iter()
        .filter(|def| def.is_installed())
        .map(|def| def.registry.to_string());
    let names = installed
        .chain(store::extras().into_iter().map(|(name, _)| name))
        .chain(
            tools::TOOLS
                .iter()
                .filter(|tool| !tool.flags.is_empty())
                .map(|tool| tool.name.to_string()),
        );
    let mut all = json!({ "type": "object", "properties": {} });
    for field in names.flat_map(|name| load(&name).unwrap_or_default()) {
        let mut one = json!({ "description": field.about, "default": field.default });
        match &field.kind {
            Kind::Flag => one["type"] = json!("boolean"),
            Kind::Number => one["type"] = json!(["number", "null"]),
            Kind::Choice(values) => one["enum"] = json!(values),
            Kind::List => {
                (one["type"], one["items"]) = (json!("array"), json!({ "type": "string" }))
            }
            _ if field.default.is_array() => one["type"] = json!("array"),
            _ if field.default.is_object() => one["type"] = json!("object"),
            _ => {}
        }
        let mut now = &mut all;
        for (ix, part) in field.path.iter().enumerate() {
            let next = &mut now["properties"][part.as_str()];
            if ix + 1 == field.path.len() {
                if !next.is_object() {
                    *next = one.take();
                }
            } else if !next["properties"].is_object() {
                *next = json!({ "type": "object", "properties": {} });
            }
            now = next;
        }
    }
    all
}

fn place<'a>(value: &'a Value, path: &[String]) -> &'a Value {
    path.iter().fold(value, |value, key| &value[key.as_str()])
}

fn put(value: &mut Value, path: &[String], next: Option<Value>) {
    let Some((first, rest)) = path.split_first() else {
        return;
    };
    if !value.is_object() {
        *value = json!({});
    }
    if rest.is_empty() {
        match next {
            Some(next) => value[first.as_str()] = next,
            None => drop(
                value
                    .as_object_mut()
                    .and_then(|all| all.shift_remove(first)),
            ),
        }
        return;
    }
    put(&mut value[first.as_str()], rest, next);
    if value[first.as_str()]
        .as_object()
        .is_some_and(|inner| inner.is_empty())
    {
        value
            .as_object_mut()
            .and_then(|all| all.shift_remove(first));
    }
}

fn title(path: &[String]) -> String {
    let words = path[1..].iter().map(|part| {
        part.chars().fold(String::new(), |mut out, c| {
            if c == '_' || c == '-' {
                out.push(' ');
            } else if c.is_uppercase() && out.ends_with(|last: char| last.is_lowercase()) {
                out.push(' ');
                out.extend(c.to_lowercase());
            } else {
                out.push(c);
            }
            out
        })
    });
    let text = words.collect::<Vec<_>>().join(" › ");
    text.chars()
        .take(1)
        .flat_map(char::to_uppercase)
        .chain(text.chars().skip(1))
        .collect()
}

pub struct OptionsView {
    server: String,
    name: SharedString,
    lsp: Option<Entity<Lsp>>,
    root: Option<PathBuf>,
    here: bool,
    shown: usize,
    fields: Option<Result<Vec<Field>, SharedString>>,
    search: Entity<TextInput>,
    _subscriptions: [gpui::Subscription; 2],
}

impl OptionsView {
    pub fn new(
        server: String,
        name: SharedString,
        lsp: Option<Entity<Lsp>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("Search options")
                .icon(IconName::Search)
                .compact()
        });
        let subscriptions = [
            cx.subscribe(&search, |this: &mut Self, _, _, cx| {
                this.shown = SHOWN;
                cx.notify()
            }),
            cx.observe_global::<settings::Settings>(|_, cx| cx.notify()),
        ];
        let root = lsp.as_ref().map(|lsp| lsp.read(cx).root.to_path_buf());
        let wanted = server.clone();
        let work = git::query(cx, move || load(&wanted));
        cx.spawn(async move |this, cx| {
            let found = work.await;
            this.update(cx, |this: &mut Self, cx| {
                this.fields = Some(found.map_err(Into::into));
                cx.notify();
            })
            .ok();
        })
        .detach();
        Self {
            server,
            name,
            lsp,
            root,
            here: false,
            shown: SHOWN,
            fields: None,
            search,
            _subscriptions: subscriptions,
        }
    }

    fn mine(&self, cx: &App) -> Value {
        let user = settings::user(cx);
        match self.root.as_ref().filter(|_| self.here) {
            Some(root) => {
                user["projects"][root.to_string_lossy().as_ref()]["server_settings"].clone()
            }
            None => user["server_settings"].clone(),
        }
    }

    fn set(&self, path: &[String], next: Option<Value>, cx: &mut App) {
        let mut all = self.mine(cx);
        put(&mut all, path, next);
        let empty = all.as_object().is_none_or(|all| all.is_empty());
        let project = self
            .root
            .as_ref()
            .filter(|_| self.here)
            .map(|root| root.to_string_lossy().into_owned());
        settings::store(
            project.as_deref(),
            "server_settings",
            (!empty).then_some(all),
            cx,
        );
        if let Some(lsp) = &self.lsp {
            lsp.update(cx, |lsp, cx| lsp.restart(cx));
        }
    }

    fn ask(&self, field: Field, now: Value, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity();
        let text = match &now {
            Value::Null => String::new(),
            Value::String(text) => text.clone(),
            Value::Array(items) if field.kind == Kind::List => items
                .iter()
                .map(|item| item.as_str().map_or(item.to_string(), str::to_string))
                .collect::<Vec<_>>()
                .join(", "),
            other => other.to_string(),
        };
        let label = match field.kind {
            Kind::List => format!("{}: separate with commas", title(&field.path)),
            Kind::Raw => format!("{}: JSON", title(&field.path)),
            _ => title(&field.path),
        };
        act(window, cx, move |workspace, window, cx| {
            workspace.ask(&label, &text, window, cx, move |text, workspace, _, cx| {
                let next = match field.kind {
                    Kind::Number => text
                        .parse::<i64>()
                        .map(|number| json!(number))
                        .or_else(|_| text.parse::<f64>().map(|number| json!(number)))
                        .map_err(|_| "Write a number".to_string()),
                    Kind::List => Ok(json!(
                        text.split(',')
                            .map(str::trim)
                            .filter(|one| !one.is_empty())
                            .collect::<Vec<_>>()
                    )),
                    Kind::Raw => settings::parse(&text).map_err(|error| error.to_string()),
                    _ => Ok(json!(text)),
                };
                match next {
                    Ok(next) => this.update(cx, |this, cx| this.set(&field.path, Some(next), cx)),
                    Err(error) => workspace.toast(error, true, cx),
                }
            })
        });
    }

    fn render_field(
        &self,
        ix: usize,
        field: &Field,
        all: &Value,
        mine: &Value,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors;
        let set = !place(mine, &field.path).is_null();
        let chosen = place(all, &field.path);
        let now = if chosen.is_null() {
            field.default.clone()
        } else {
            chosen.clone()
        };
        let path = field.path.clone();
        let weak = cx.entity().downgrade();
        let control = match &field.kind {
            Kind::Flag => {
                let on = now == true;
                Switch::new(("option", ix), on)
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.set(&path, Some(json!(!on)), cx)),
                    )
                    .into_any_element()
            }
            Kind::Choice(options) => {
                let shown = |value: &Value| {
                    value.as_str().map_or_else(
                        || value.to_string(),
                        |text| {
                            if text.is_empty() {
                                "None".into()
                            } else {
                                text.to_string()
                            }
                        },
                    )
                };
                Select::new(("option", ix), shown(&now))
                    .size(ButtonSize::Compact)
                    .options(options.iter().map(|value| {
                        let (weak, path, next) = (weak.clone(), path.clone(), value.clone());
                        SelectOption::new(shown(value))
                            .selected(*value == now)
                            .on_select(move |_, cx| {
                                weak.update(cx, |this, cx| this.set(&path, Some(next.clone()), cx))
                                    .ok();
                            })
                    }))
                    .into_any_element()
            }
            kind => {
                let text = match (&now, kind) {
                    (Value::Null, _) => "Not set".to_string(),
                    (Value::String(text), _) if text.is_empty() => "Empty".into(),
                    (Value::String(text), _) => text.clone(),
                    (Value::Array(items), _) => format!(
                        "{} {}",
                        items.len(),
                        if items.len() == 1 { "item" } else { "items" }
                    ),
                    (Value::Object(all), _) => format!(
                        "{} {}",
                        all.len(),
                        if all.len() == 1 { "entry" } else { "entries" }
                    ),
                    (other, _) => other.to_string(),
                };
                let text = if text.chars().count() > 28 {
                    text.chars().take(27).collect::<String>() + "…"
                } else {
                    text
                };
                let (field, now) = (field.clone(), now.clone());
                Button::new(("option", ix), text)
                    .icon(IconName::Pencil)
                    .size(ButtonSize::Compact)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.ask(field.clone(), now.clone(), window, cx)
                    }))
                    .into_any_element()
            }
        };
        let cleared = field.path.clone();
        h_flex()
            .w_full()
            .py(ui::fit(10., 6.))
            .gap_4()
            .border_b_1()
            .border_color(colors.border_variant)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        h_flex()
                            .gap_1p5()
                            .child(Label::new(title(&field.path)).medium())
                            .when(set, |this| {
                                this.child(
                                    IconButton::new(("option-reset", ix), IconName::RotateCcw)
                                        .size(ButtonSize::Compact)
                                        .icon_size(IconSize::XSmall)
                                        .tooltip("Back to its default")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.set(&cleared, None, cx)
                                        })),
                                )
                            }),
                    )
                    .when(!field.about.is_empty(), |this| {
                        this.child(
                            div()
                                .text_size(LabelSize::Small.px())
                                .line_height(rems_from_px(16.))
                                .text_color(colors.text_muted)
                                .child(field.about.clone()),
                        )
                    })
                    .child(
                        Label::new(field.path.join("."))
                            .size(LabelSize::XSmall)
                            .color(Color::Placeholder)
                            .mono(),
                    ),
            )
            .child(div().flex_none().child(control))
            .into_any_element()
    }
}

fn open_file(root: &Path, file: &str, start: &'static str, window: &mut Window, cx: &mut App) {
    let path = root.join(file);
    act(window, cx, move |workspace, window, cx| {
        if !path.exists()
            && let Err(error) = std::fs::write(&path, start)
        {
            return workspace.toast(format!("{}: {error}", path.display()), true, cx);
        }
        workspace.refresh_files(cx);
        workspace.open(path, None, window, cx);
    });
}

impl Render for OptionsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let query = self.search.read(cx).text().trim().to_lowercase();
        let mine = self.mine(cx);
        let all = self.root.as_ref().map_or_else(
            || settings::get("server_settings", cx),
            |root| settings::of(root, "server_settings", cx),
        );
        let project = self
            .root
            .as_ref()
            .and_then(|root| Some(root.file_name()?.to_string_lossy().into_owned()));
        let config = self.root.clone().and_then(|root| {
            let (_, file, start) = FILES.iter().find(|(name, ..)| *name == self.server)?;
            let found = tools::named(&self.server)
                .and_then(|tool| tool.config(&root))
                .unwrap_or(file);
            Some((root.clone(), found, *start, root.join(found).exists()))
        });
        let body = match &self.fields {
            None => h_flex().py_6().gap_2().child(Spinner::new().id("options-loading").size(IconSize::Small)).child(Label::new("Reading its options…").color(Color::Muted)).into_any_element(),
            Some(Err(error)) => Label::new(format!("Its options could not be read: {error}")).color(Color::Danger).into_any_element(),
            Some(Ok(fields)) if fields.is_empty() => Label::new(if config.is_some() { "It is configured with its own file." } else { "It does not publish options to change from here. You can still write them in settings.json, under “server_settings”." }).color(Color::Muted).into_any_element(),
            Some(Ok(fields)) => {
                let fields = fields.clone();
                let mut found: Vec<&Field> = fields.iter().filter(|field| { let text = format!("{} {} {}", field.path.join("."), title(&field.path), field.about).to_lowercase(); query.split_whitespace().all(|word| text.contains(word)) }).collect();
                found.sort_by_key(|field| place(&mine, &field.path).is_null());
                let total = found.len();
                let rows: Vec<_> = found.into_iter().take(self.shown).enumerate().map(|(ix, field)| self.render_field(ix, field, &all, &mine, cx)).collect();
                v_flex()
                    .w_full()
                    .children(rows)
                    .when(total == 0, |this| this.child(Label::new("No option matches.").color(Color::Muted)))
                    .when(total > self.shown, |this| {
                        this.child(h_flex().pt_3().child(Button::new("options-more", format!("Show {} more", (total - self.shown).min(SHOWN))).size(ButtonSize::Compact).on_click(cx.listener(|this, _, _, cx| {
                            this.shown += SHOWN;
                            cx.notify();
                        }))))
                    })
                    .into_any_element()
            }
        };
        let many = matches!(&self.fields, Some(Ok(fields)) if fields.len() > 8);
        let any = matches!(&self.fields, Some(Ok(fields)) if !fields.is_empty());
        v_flex()
            .w_full()
            .gap_4()
            .child(Label::new(self.name.clone()).size(LabelSize::Title).semibold())
            .children(config.map(|(root, file, start, exists)| {
                h_flex()
                    .w_full()
                    .p_3()
                    .gap_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(colors.border_variant)
                    .bg(colors.surface)
                    .child(Icon::new(IconName::FileText).size(IconSize::Small).color(Color::Accent))
                    .child(div().flex_1().min_w_0().child(Label::new(if exists { format!("This project uses {file}. What it says wins.") } else { format!("A {file} in the project keeps its configuration for the whole team.") }).size(LabelSize::Small)))
                    .child(Button::new("options-file", if exists { "Open" } else { "Create" }).size(ButtonSize::Compact).on_click(move |_, window, cx| open_file(&root, file, start, window, cx)))
            }))
            .when(any, |this| {
                this.child(
                    h_flex()
                        .w_full()
                        .gap_3()
                        .when(many, |this| this.child(div().w(rems_from_px(260.)).child(self.search.clone())))
                        .child(div().flex_1())
                        .children(project.map(|project| {
                            h_flex().gap_2().child(Label::new(format!("Only for {project}")).size(LabelSize::Small).color(Color::Muted)).child(Switch::new("options-here", self.here).on_click(cx.listener(|this, _, _, cx| {
                                this.here = !this.here;
                                cx.notify();
                            })))
                        })),
                )
            })
            .child(body)
    }
}

pub fn languages(ids: &[impl AsRef<str>]) -> String {
    let mut names: Vec<String> = Vec::new();
    for id in ids {
        let name = match id.as_ref() {
            "javascriptreact" | "typescriptreact" | "postcss" => continue,
            id => crate::editor::syntax::name_of(id).map_or_else(
                || {
                    id.chars()
                        .take(1)
                        .flat_map(char::to_uppercase)
                        .chain(id.chars().skip(1))
                        .collect()
                },
                str::to_string,
            ),
        };
        if !names.contains(&name) {
            names.push(name);
        }
    }
    if names.len() > 5 {
        format!("{} and {} more", names[..4].join(", "), names.len() - 4)
    } else {
        names.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_schemas() {
        let schema = json!({ "contributes": { "configuration": [{ "properties": {
            "x.trace.server": { "type": "string" }, "x.a.onSave": { "type": "boolean", "default": true, "description": "%d%" }, "x.mode": { "enum": ["a", "b"], "default": "a" },
            "x.list": { "type": "array", "items": { "type": "string" } }, "x.map": { "type": "object" }, "x.old": { "type": "string", "deprecationMessage": "no" }, "x.size": { "type": ["integer", "null"] },
        } }] } });
        let found = fields("x", &schema, &json!({ "d": "Saves `it`" }));
        let kinds: Vec<_> = found
            .iter()
            .map(|field| (title(&field.path), field.kind.clone()))
            .collect();
        assert_eq!(
            kinds,
            [
                ("A › on save".into(), Kind::Flag),
                ("Mode".into(), Kind::Choice(vec![json!("a"), json!("b")])),
                ("List".into(), Kind::List),
                ("Map".into(), Kind::Raw),
                ("Size".into(), Kind::Number)
            ]
        );
        assert_eq!(found[0].about, "Saves it");
        let path = found[0].path.clone();
        let mut all = json!({ "x": { "mode": "b" } });
        put(&mut all, &path, Some(json!(false)));
        assert_eq!(place(&all, &path), &json!(false));
        put(&mut all, &path, None);
        assert_eq!(all, json!({ "x": { "mode": "b" } }));
        assert_eq!(
            crate::language::lsp::strings(&json!(["a"])),
            Some(vec!["a".to_string()])
        );
    }
}
