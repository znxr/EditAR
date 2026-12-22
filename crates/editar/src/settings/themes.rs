use std::{
    collections::HashMap,
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
};

use gpui::{
    FocusHandle, Focusable, PathPromptOptions, PromptLevel, StyledText, Subscription,
    UniformListScrollHandle, rgb, uniform_list,
};
use serde_json::{Value, json};
use theme::Scheme;
use ui::{EmptyState, Switch, prelude::*};

use crate::{
    editor::color_picker::{ColorPicker, from_hex, to_hex},
    editor::syntax::{Lang, Syntax},
    git,
    language::store,
    settings,
    workspace::act,
};

const ROLES: [(&str, &str); 16] = [
    ("Background", "Editor and panels"),
    ("Lighter background", "Reserved for bars"),
    ("Selection", "Selected text in other apps"),
    ("Comments", "Comments and line numbers"),
    ("Muted text", "Secondary text in other apps"),
    ("Text", "Code and interface"),
    ("Light text", "Rarely used"),
    ("Lightest text", "Rarely used"),
    ("Red", "Constants, errors, deletions"),
    ("Orange", "Numbers"),
    ("Yellow", "Types, warnings, changes"),
    ("Green", "Strings, additions"),
    ("Cyan", "Operators"),
    ("Blue", "Functions, links"),
    ("Magenta", "Keywords"),
    ("Brown", "Rarely used"),
];

const CATALOG: &str =
    "https://codeload.github.com/tinted-theming/schemes/tar.gz/refs/heads/spec-0.11";

pub fn folder() -> PathBuf {
    settings::settings_path().with_file_name("themes")
}

fn encode(scheme: &Scheme) -> Value {
    json!({
        "name": scheme.name.as_ref(),
        "author": scheme.author.as_ref(),
        "variant": if scheme.dark { "dark" } else { "light" },
        "accent": scheme.accent.map(to_hex),
        "palette": scheme.colors.iter().enumerate().map(|(ix, color)| (format!("base{ix:02X}"), json!(to_hex(*color)))).collect::<serde_json::Map<_, _>>(),
    })
}

fn is_dark(color: u32) -> bool {
    let (r, g, b) = crate::editor::color_picker::channels(color);
    0.299 * r as f32 + 0.587 * g as f32 + 0.114 * (b as f32) < 128.
}

fn decode(value: &Value) -> Option<Scheme> {
    let palette = &value["palette"];
    let mut colors = [0; 16];
    for (ix, color) in colors.iter_mut().enumerate() {
        *color = from_hex(palette[format!("base{ix:02X}")].as_str()?)?;
    }
    Some(Scheme {
        name: value["name"].as_str()?.to_string().into(),
        author: value["author"]
            .as_str()
            .unwrap_or_default()
            .to_string()
            .into(),
        dark: value["variant"]
            .as_str()
            .map_or(is_dark(colors[0]), |variant| variant != "light"),
        colors,
        accent: value["accent"].as_str().and_then(from_hex),
    })
}

fn read_yaml(text: &str) -> Option<Scheme> {
    let field = |key: &str| {
        text.lines().find_map(|line| {
            let rest = line
                .trim()
                .strip_prefix(key)?
                .trim_start()
                .strip_prefix(':')?
                .trim();
            let quote = rest.chars().next().filter(|c| "\"'".contains(*c));
            Some(match quote {
                Some(quote) => rest[1..]
                    .split(quote)
                    .next()
                    .unwrap_or_default()
                    .to_string(),
                None => rest
                    .split(" #")
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_string(),
            })
        })
    };
    let palette = (0..16)
        .map(|ix| {
            Some((
                format!("base{ix:02X}"),
                json!(field(&format!("base{ix:02X}"))?),
            ))
        })
        .collect::<Option<serde_json::Map<_, _>>>()?;
    decode(
        &json!({ "name": field("name").or(field("scheme"))?, "author": field("author"), "variant": field("variant"), "palette": palette }),
    )
}

pub fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        match c {
            '\\' if quoted => {
                out.push(c);
                out.extend(chars.next());
            }
            '"' => {
                quoted = !quoted;
                out.push(c);
            }
            '/' if !quoted && chars.peek() == Some(&'/') => {
                while chars.peek().is_some_and(|c| *c != '\n') {
                    chars.next();
                }
            }
            '/' if !quoted && chars.peek() == Some(&'*') => {
                let mut last = ' ';
                chars.next();
                for c in chars.by_ref() {
                    if last == '*' && c == '/' {
                        break;
                    }
                    last = c;
                }
            }
            '}' | ']' if !quoted => {
                let kept = out.trim_end().trim_end_matches(',').len();
                out.truncate(kept);
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

fn with_parent(path: &Path, depth: usize) -> Option<Value> {
    let mut value = settings::parse(&std::fs::read_to_string(path).ok()?).ok()?;
    let parent = value["include"]
        .as_str()
        .filter(|_| depth < 4)
        .and_then(|file| with_parent(&path.parent()?.join(file), depth + 1));
    if let Some(mut whole) = parent {
        let mut rules = whole["tokenColors"].as_array().cloned().unwrap_or_default();
        rules.extend(value["tokenColors"].as_array().cloned().unwrap_or_default());
        settings::merge(&mut whole, &value);
        whole["tokenColors"] = json!(rules);
        value = whole;
    }
    Some(value)
}

fn plain(name: &str) -> Vec<String> {
    let flat: String = name
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'é' | 'è' => 'e',
            'á' | 'à' => 'a',
            'ó' => 'o',
            c if c.is_alphanumeric() => c,
            '\'' => '\u{0}',
            _ => ' ',
        })
        .filter(|c| *c != '\u{0}')
        .collect();
    let mut words: Vec<_> = flat
        .split_whitespace()
        .filter(|word| !["theme", "color", "default", "pro", "vscode"].contains(word))
        .map(str::to_string)
        .collect();
    words.sort();
    words
}

const ALIASES: [(&str, &str); 14] = [
    ("One Dark Pro", "OneDark"),
    ("Atom One Dark", "OneDark"),
    ("One Dark Modern", "OneDark"),
    ("Atom One Light", "One Light"),
    ("Dark+", "Dark Plus"),
    ("Default Dark Modern", "Dark Plus"),
    ("Dark Modern", "Dark Plus"),
    ("Visual Studio Dark", "Dark Plus"),
    ("Default Light Modern", "Default Light"),
    ("Default Light+", "Default Light"),
    ("Tokyo Night", "Tokyo Night Dark"),
    ("Everforest Dark", "Everforest Dark Medium"),
    ("Everforest Light", "Everforest Light (Medium)"),
    ("Night Owl", "Night Owlish Light"),
];

fn closest<'a>(wanted: &str, all: &'a [Scheme]) -> Option<(&'a Scheme, bool)> {
    let alias = ALIASES
        .iter()
        .find(|(from, _)| from.eq_ignore_ascii_case(wanted))
        .map(|(_, to)| *to)
        .filter(|to| *to != "Night Owlish Light");
    if let Some(found) = all
        .iter()
        .find(|scheme| scheme.name.eq_ignore_ascii_case(alias.unwrap_or(wanted)))
    {
        return Some((found, alias.is_none()));
    }
    let words = plain(wanted);
    if let Some(found) = all.iter().find(|scheme| plain(&scheme.name) == words) {
        return Some((found, true));
    }
    let shared = |scheme: &&Scheme| {
        let own = plain(&scheme.name);
        let tone = |words: &[String]| words.iter().any(|word| word == "light");
        let fits = !own.is_empty()
            && own.iter().all(|word| words.contains(word))
            && own
                .iter()
                .any(|word| !["dark", "light", "black", "night"].contains(&word.as_str()))
            && tone(&own) == tone(&words);
        if fits { own.len() } else { 0 }
    };
    all.iter()
        .max_by_key(shared)
        .filter(|scheme| shared(scheme) > 0)
        .map(|scheme| (scheme, false))
}

pub struct Match {
    pub name: SharedString,
    pub scheme: Option<Scheme>,
    pub origin: SharedString,
}

pub fn find(wanted: &str, extensions: Option<&Path>) -> Result<Match, String> {
    for entry in extensions
        .and_then(|folder| std::fs::read_dir(folder).ok())
        .into_iter()
        .flatten()
        .flatten()
    {
        let manifest = std::fs::read_to_string(entry.path().join("package.json"))
            .ok()
            .and_then(|text| settings::parse(&text).ok())
            .unwrap_or_default();
        let theme = manifest["contributes"]["themes"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|theme| theme["id"] == wanted || theme["label"] == wanted);
        let read = theme.and_then(|theme| {
            from_vscode(
                &with_parent(&entry.path().join(theme["path"].as_str()?), 0)?,
                wanted,
            )
        });
        if let Some(mut scheme) = read {
            let taken = ["Midnight", "Obsidian", "Daylight"].contains(&wanted);
            scheme.name = if taken {
                format!("{wanted} (VS Code)")
            } else {
                wanted.to_string()
            }
            .into();
            return Ok(Match {
                name: scheme.name.clone(),
                scheme: Some(scheme),
                origin: "Copied from your VS Code".into(),
            });
        }
    }
    if let Some(own) = saved().into_iter().find(|scheme| scheme.name == wanted) {
        return Ok(Match {
            name: own.name,
            scheme: None,
            origin: "You already had it".into(),
        });
    }
    let all = match kept_catalog() {
        kept if kept.is_empty() => download()?,
        kept => kept,
    };
    let (scheme, exact) = closest(wanted, &all).ok_or("It is not in the catalog, so your current theme stays. You can import its .vsix in Themes.")?;
    let origin = if exact {
        "From the theme catalog".into()
    } else {
        format!("Closest in the catalog: {}", scheme.name)
    };
    Ok(Match {
        name: scheme.name.clone(),
        scheme: Some(scheme.clone()),
        origin: origin.into(),
    })
}

fn kept_catalog() -> Vec<Scheme> {
    let text = std::fs::read_to_string(catalog_file()).unwrap_or_default();
    serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|value| Some(value.as_array()?.iter().filter_map(decode).collect()))
        .unwrap_or_default()
}

fn read_vscode(text: &str, name: &str) -> Option<Scheme> {
    from_vscode(&settings::parse(text).ok()?, name)
}

fn from_vscode(value: &Value, name: &str) -> Option<Scheme> {
    let colors = &value["colors"];
    let back = from_hex(colors["editor.background"].as_str()?)?;
    let over = |text: &str| {
        let color = from_hex(text)?;
        let alpha = (text.len() == 9)
            .then(|| u8::from_str_radix(&text[7..], 16).ok())
            .flatten()
            .map_or(1., |alpha| alpha as f32 / 255.);
        let blend = |shift: u32| {
            ((((color >> shift) & 255) as f32 * alpha
                + ((back >> shift) & 255) as f32 * (1. - alpha))
                .round() as u32)
                << shift
        };
        Some(blend(16) | blend(8) | blend(0))
    };
    let pick = |keys: &[&str]| keys.iter().find_map(|key| over(colors[*key].as_str()?));
    let token = |scopes: &[&str]| {
        scopes.iter().find_map(|wanted| {
            value["tokenColors"]
                .as_array()?
                .iter()
                .rev()
                .find_map(|rule| {
                    let listed = match &rule["scope"] {
                        Value::String(text) => text
                            .split(',')
                            .map(|scope| scope.trim().to_string())
                            .collect(),
                        Value::Array(items) => items
                            .iter()
                            .filter_map(|item| item.as_str().map(str::to_string))
                            .collect(),
                        _ => Vec::new(),
                    };
                    listed
                        .iter()
                        .any(|scope| scope == wanted)
                        .then(|| over(rule["settings"]["foreground"].as_str()?))
                        .flatten()
                })
        })
    };
    let dark = value["type"]
        .as_str()
        .map_or(is_dark(back), |kind| !kind.contains("light"));
    let text = pick(&["editor.foreground", "foreground"]).unwrap_or(if dark {
        0xd4d4d4
    } else {
        0x24292e
    });
    let or = |found: Option<u32>, keys: &[&str], fallback: u32| {
        found.or_else(|| pick(keys)).unwrap_or(fallback)
    };
    Some(Scheme {
        name: value["name"].as_str().unwrap_or(name).to_string().into(),
        author: "VS Code theme".into(),
        dark,
        colors: [
            back,
            or(
                None,
                &["sideBar.background", "editorGroupHeader.tabsBackground"],
                back,
            ),
            or(None, &["editor.selectionBackground"], back),
            or(
                token(&["comment", "punctuation.definition.comment"]),
                &["editorLineNumber.foreground"],
                0x808080,
            ),
            or(None, &["descriptionForeground"], text),
            text,
            text,
            text,
            or(
                token(&[
                    "constant.language",
                    "variable.language",
                    "variable",
                    "entity.name.tag",
                ]),
                &["terminal.ansiRed", "errorForeground"],
                0xe06c75,
            ),
            or(
                token(&["constant.numeric", "constant"]),
                &["terminal.ansiYellow"],
                0xd19a66,
            ),
            or(
                token(&[
                    "entity.name.type",
                    "support.class",
                    "entity.name.class",
                    "support.type",
                    "storage.type",
                ]),
                &["terminal.ansiYellow"],
                0xe5c07b,
            ),
            or(
                token(&["string", "string.quoted"]),
                &["terminal.ansiGreen"],
                0x98c379,
            ),
            or(
                token(&[
                    "keyword.operator",
                    "support.type.property-name",
                    "support.constant",
                ]),
                &["terminal.ansiCyan"],
                0x56b6c2,
            ),
            or(
                token(&[
                    "entity.name.function",
                    "support.function",
                    "meta.function-call",
                ]),
                &["terminal.ansiBlue"],
                0x61afef,
            ),
            or(
                token(&["keyword", "keyword.control", "storage", "storage.type"]),
                &["terminal.ansiMagenta"],
                0xc678dd,
            ),
            or(None, &["terminal.ansiBrightRed"], 0xbe5046),
        ],
        accent: pick(&[
            "activityBarBadge.background",
            "button.background",
            "focusBorder",
            "textLink.foreground",
        ])
        .filter(|color| *color != back),
    })
}

fn read(path: &Path) -> Vec<Scheme> {
    let name = path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let extension = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    if extension == "vsix" {
        let unpack = |entry: &str| {
            if cfg!(windows) {
                crate::os::command("tar")
                    .arg("-xOf")
                    .arg(path)
                    .arg(entry)
                    .output()
            } else {
                crate::os::command("unzip")
                    .arg("-p")
                    .arg(path)
                    .arg(entry)
                    .output()
            }
            .ok()
            .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
        };
        let manifest: Value = unpack("extension/package.json")
            .and_then(|text| serde_json::from_str(&strip_comments(&text)).ok())
            .unwrap_or_default();
        let themes = manifest["contributes"]["themes"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        return themes
            .iter()
            .filter_map(|theme| {
                let file = theme["path"].as_str()?.trim_start_matches("./");
                let label = theme["label"].as_str().unwrap_or(&name);
                let mut scheme = read_vscode(&unpack(&format!("extension/{file}"))?, label)?;
                scheme.name = label.to_string().into();
                Some(scheme)
            })
            .collect();
    }
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let own = || decode(&serde_json::from_str(&text).ok()?);
    own()
        .or_else(|| read_yaml(&text))
        .or_else(|| read_vscode(&text, &name))
        .into_iter()
        .collect()
}

pub fn saved() -> Vec<Scheme> {
    let mut files: Vec<_> = std::fs::read_dir(folder())
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    files.sort();
    files.iter().flat_map(|path| read(path)).collect()
}

pub fn load(cx: &mut App) {
    theme::set_custom(&saved(), cx);
}

fn file_for(name: &str) -> PathBuf {
    let slug: String = name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect();
    folder().join(format!("{slug}.json"))
}

pub fn save(scheme: &Scheme, cx: &mut App) -> Result<(), String> {
    settings::write_json(&file_for(&scheme.name), &encode(scheme))
        .map_err(|error| error.to_string())?;
    load(cx);
    Ok(())
}

fn apply(name: &str, cx: &mut App) {
    settings::set("theme", json!(name), cx);
    cx.refresh_windows();
}

fn catalog_file() -> PathBuf {
    settings::cache_dir().join("schemes.json")
}

fn download() -> Result<Vec<Scheme>, String> {
    let work = settings::cache_dir().join(format!("schemes-{}", std::process::id()));
    std::fs::create_dir_all(&work).map_err(|error| error.to_string())?;
    let outcome = (|| {
        let archive = work.join("schemes.tar.gz");
        store::download(CATALOG, &archive)?;
        store::unpack(&archive, &work)?;
        let mut found: Vec<Scheme> = Vec::new();
        for entry in ignore::WalkBuilder::new(&work)
            .standard_filters(false)
            .build()
            .flatten()
        {
            let path = entry.path();
            let system = path
                .parent()
                .and_then(Path::file_name)
                .unwrap_or_default()
                .to_string_lossy();
            if path
                .extension()
                .is_some_and(|extension| extension == "yaml")
                && (system == "base16" || system == "base24")
            {
                found.extend(
                    std::fs::read_to_string(path)
                        .ok()
                        .and_then(|text| read_yaml(&text)),
                );
            }
        }
        found.sort_by_key(|scheme| scheme.name.to_lowercase());
        found.dedup_by(|a, b| a.name == b.name);
        if found.is_empty() {
            return Err("The catalog had no schemes".into());
        }
        let _ = settings::write_json(
            &catalog_file(),
            &json!(found.iter().map(encode).collect::<Vec<_>>()),
        );
        Ok(found)
    })();
    let _ = std::fs::remove_dir_all(&work);
    outcome
}

#[derive(Clone, Copy, PartialEq)]
enum Show {
    Mine,
    Catalog,
}

struct Editing {
    scheme: Scheme,
    was: Option<SharedString>,
    before: String,
    slot: usize,
    name: Entity<TextInput>,
    picker: Entity<ColorPicker>,
    _subscriptions: [Subscription; 2],
}

pub struct ThemesView {
    root: Option<PathBuf>,
    show: Show,
    dark: Option<bool>,
    source: usize,
    stars: HashMap<String, u64>,
    search: Entity<TextInput>,
    catalog: Rc<Vec<Scheme>>,
    status: Option<Result<(), SharedString>>,
    editing: Option<Editing>,
    sample: Rc<(
        SharedString,
        Vec<(Range<usize>, crate::editor::syntax::Kind)>,
    )>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for ThemesView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.search.focus_handle(cx)
    }
}

const SAMPLE: &str = "// Total of a cart\nfunction total(items: Item[]) {\n  const tax = 0.21;\n  return items.length ? \"ok\" : null;\n}";

const KNOWN: [(&str, &str); 18] = [
    ("ayu ", "ayu-theme/ayu-colors"),
    ("catppuccin ", "catppuccin/catppuccin"),
    ("dracula", "dracula/dracula-theme"),
    ("everforest", "sainnhe/everforest"),
    ("flexoki ", "kepano/flexoki"),
    ("github", "primer/github-vscode-theme"),
    ("gruvbox material ", "sainnhe/gruvbox-material"),
    ("gruvbox ", "morhetz/gruvbox"),
    ("kanagawa", "rebelot/kanagawa.nvim"),
    ("nord", "nordtheme/nord"),
    ("onedark", "joshdick/onedark.vim"),
    ("oxocarbon ", "nyoom-engineering/oxocarbon.nvim"),
    ("rosé pine", "rose-pine/rose-pine-theme"),
    ("rose pine", "rose-pine/rose-pine-theme"),
    ("solarized ", "altercation/solarized"),
    ("tokyo night ", "tokyo-night/tokyo-night-vscode-theme"),
    ("tokyodark", "tiagovla/tokyodark.nvim"),
    ("zenburn", "jnurmine/Zenburn"),
];

fn links(scheme: &Scheme) -> Vec<String> {
    let found = scheme.author.split("github.com/").skip(1).map(|rest| {
        rest.chars()
            .take_while(|c| c.is_ascii_alphanumeric() || "-_./".contains(*c))
            .collect::<String>()
            .trim_matches(['/', '.'])
            .to_string()
    });
    found.filter(|link| !link.is_empty()).collect()
}

fn repo_of(scheme: &Scheme) -> Option<(String, bool)> {
    let name = scheme.name.to_lowercase();
    let known = KNOWN.iter().find(|(start, _)| {
        if *start == "nord" {
            name == *start
        } else {
            name.starts_with(start)
        }
    });
    if let Some((_, repo)) = known {
        return Some((repo.to_string(), true));
    }
    links(scheme)
        .into_iter()
        .find(|link| link.split('/').count() == 2)
        .map(|repo| (repo, false))
}

fn page_of(scheme: &Scheme) -> Option<String> {
    let link = repo_of(scheme)
        .map(|(repo, _)| repo)
        .or_else(|| links(scheme).into_iter().next())?;
    Some(format!("https://github.com/{link}"))
}

impl ThemesView {
    pub fn new(root: Option<PathBuf>, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("Search themes")
                .icon(IconName::Search)
                .compact()
        });
        let rope = ropey::Rope::from_str(SAMPLE);
        let kinds = Syntax::parse(&rope, Lang::for_path("a.ts".as_ref()), None)
            .highlight(&rope, 0..rope.len_bytes());
        let kept = kept_catalog();
        let subscriptions = vec![
            cx.subscribe(&search, |_, _, _, cx| cx.notify()),
            cx.observe_global::<theme::Themes>(|_, cx| cx.notify()),
        ];
        let mut this = Self {
            root,
            show: Show::Mine,
            dark: None,
            source: 0,
            stars: HashMap::new(),
            search,
            catalog: Rc::new(kept),
            status: None,
            editing: None,
            sample: Rc::new((SAMPLE.into(), crate::viewer::markdown::runs(&kinds))),
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        cx.on_release(|this, cx| {
            if let Some(editing) = this.editing.take() {
                load(cx);
                apply(&editing.before, cx);
            }
        })
        .detach();
        if !this.catalog.is_empty() {
            this.status = Some(Ok(()));
        }
        this
    }

    pub fn browse(&mut self, cx: &mut Context<Self>) {
        self.show = Show::Catalog;
        if self.catalog.is_empty() {
            self.refresh(cx);
        } else if self.stars.is_empty() {
            self.count_stars(cx);
        }
        cx.notify();
    }

    fn count_stars(&mut self, cx: &mut Context<Self>) {
        let mut repos: Vec<_> = self
            .catalog
            .iter()
            .filter_map(|scheme| repo_of(scheme).map(|(repo, _)| repo))
            .collect();
        repos.sort();
        repos.dedup();
        let work = git::query(cx, move || {
            crate::language::store::load_stars(&repos, false)
        });
        cx.spawn(async move |this, cx| {
            let stars = work.await;
            this.update(cx, |this, cx| {
                this.stars = stars;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn stars_of(&self, scheme: &Scheme) -> u64 {
        repo_of(scheme)
            .and_then(|(repo, _)| self.stars.get(&repo.to_lowercase()).copied())
            .unwrap_or(0)
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.status = None;
        cx.notify();
        let work = git::query(cx, download);
        cx.spawn(async move |this, cx| {
            let outcome = work.await;
            this.update(cx, |this, cx| {
                this.status = Some(match outcome {
                    Ok(found) => {
                        this.catalog = Rc::new(found);
                        this.count_stars(cx);
                        Ok(())
                    }
                    Err(error) => Err(error.into()),
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                let found: Vec<_> = paths.iter().flat_map(|path| read(path)).collect();
                let count = found.len();
                let mut issue = None;
                for scheme in &found {
                    issue = save(scheme, cx).err().or(issue);
                }
                if let Some(first) = found.first() {
                    apply(&first.name, cx);
                    this.show = Show::Mine;
                }
                let text = match (issue, count) {
                    (Some(issue), _) => issue,
                    (_, 0) => "No theme found there. Use base16 or base24 YAML, a VS Code theme .json or a .vsix.".into(),
                    (_, 1) => "Theme imported".into(),
                    _ => format!("{count} themes imported"),
                };
                act(window, cx, move |workspace, _, cx| workspace.toast(text, count == 0, cx));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn edit(&mut self, scheme: Scheme, was: Option<SharedString>, cx: &mut Context<Self>) {
        let name = cx.new(|cx| {
            TextInput::new(cx)
                .with_text(scheme.name.to_string())
                .placeholder("Name of the theme")
                .compact()
        });
        let picker = cx.new(|cx| ColorPicker::new(scheme.colors[0], cx));
        let subscriptions = [
            cx.subscribe(&name, |this, input, _, cx| {
                let text = input.read(cx).text().trim().to_string();
                if let Some(editing) = &mut this.editing {
                    editing.scheme.name = text.into();
                }
                cx.notify();
            }),
            cx.subscribe(&picker, |this, _, color, cx| {
                if let Some(editing) = &mut this.editing {
                    match editing.slot {
                        16 => editing.scheme.accent = Some(*color),
                        slot => editing.scheme.colors[slot] = *color,
                    }
                }
                this.try_on(cx);
            }),
        ];
        self.editing = Some(Editing {
            scheme,
            was,
            before: settings::text("theme", cx),
            slot: 0,
            name,
            picker,
            _subscriptions: subscriptions,
        });
        self.try_on(cx);
    }

    fn try_on(&mut self, cx: &mut Context<Self>) {
        if let Some(editing) = &self.editing {
            let mut all = saved();
            all.push(Scheme {
                name: "\u{200b}draft".into(),
                ..editing.scheme.clone()
            });
            theme::set_custom(&all, cx);
            theme::refresh_theme("\u{200b}draft", cx);
            cx.refresh_windows();
        }
        cx.notify();
    }

    fn finish(&mut self, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = self.editing.take() else {
            return;
        };
        if !keep {
            load(cx);
            apply(&editing.before, cx);
            cx.notify();
            return;
        }
        let taken = ["Midnight", "Obsidian", "Daylight"].contains(&editing.scheme.name.as_ref());
        if editing.scheme.name.is_empty() || taken {
            let text = if taken {
                "That name belongs to a built-in theme"
            } else {
                "Give the theme a name first"
            };
            act(window, cx, move |workspace, _, cx| {
                workspace.toast(text, true, cx)
            });
            self.editing = Some(editing);
            return;
        }
        if let Some(was) = editing
            .was
            .as_ref()
            .filter(|was| **was != editing.scheme.name)
        {
            let _ = std::fs::remove_file(file_for(was));
        }
        if let Err(error) = save(&editing.scheme, cx) {
            act(window, cx, move |workspace, _, cx| {
                workspace.toast(error, true, cx)
            });
            self.editing = Some(editing);
            return;
        }
        apply(&editing.scheme.name, cx);
        self.show = Show::Mine;
        cx.notify();
    }

    fn fresh(&mut self, cx: &mut Context<Self>) {
        let now = theme::ActiveTheme::theme(&**cx).clone();
        let byte = |color: Hsla| {
            let color = color.to_rgb();
            ((color.r * 255.).round() as u32) << 16
                | ((color.g * 255.).round() as u32) << 8
                | (color.b * 255.).round() as u32
        };
        let (colors, code) = (now.colors, now.syntax);
        let current = saved().into_iter().find(|scheme| scheme.name == now.name);
        let scheme = current.unwrap_or(Scheme {
            name: "".into(),
            author: "".into(),
            dark: now.appearance == theme::Appearance::Dark,
            colors: [
                colors.editor.alpha(1.),
                colors.surface.alpha(1.),
                colors.border,
                code.comment,
                colors.text_muted,
                colors.text,
                colors.text,
                colors.text,
                code.constant,
                code.number,
                code.type_name,
                code.string,
                code.operator,
                code.function,
                code.keyword,
                colors.danger,
            ]
            .map(byte),
            accent: Some(byte(colors.accent)),
        });
        self.edit(
            Scheme {
                name: format!("My {}", now.name).into(),
                author: "".into(),
                ..scheme
            },
            None,
            cx,
        );
    }

    fn remove(&mut self, scheme: Scheme, window: &mut Window, cx: &mut Context<Self>) {
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("Delete the theme “{}”?", scheme.name),
            None,
            &["Delete", "Cancel"],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if answer.await == Ok(0) {
                this.update(cx, |_, cx| {
                    for entry in std::fs::read_dir(folder()).into_iter().flatten().flatten() {
                        if read(&entry.path())
                            .iter()
                            .any(|other| other.name == scheme.name)
                        {
                            let _ = std::fs::remove_file(entry.path());
                        }
                    }
                    load(cx);
                    if settings::text("theme", cx) == scheme.name.as_ref() {
                        apply(theme::DEFAULT_THEME, cx);
                    }
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn listed(&self, cx: &App) -> Vec<(Scheme, bool)> {
        let query = self.search.read(cx).text().trim().to_lowercase();
        let own = saved();
        let base: Vec<(Scheme, bool)> = match self.show {
            Show::Mine => own.into_iter().map(|scheme| (scheme, true)).collect(),
            Show::Catalog => self
                .catalog
                .iter()
                .map(|scheme| {
                    (
                        scheme.clone(),
                        own.iter().any(|other| other.name == scheme.name),
                    )
                })
                .collect(),
        };
        let source = if self.show == Show::Catalog {
            self.source
        } else {
            0
        };
        let mut found: Vec<_> = base
            .into_iter()
            .filter(|(scheme, _)| match source {
                1 => page_of(scheme).is_some(),
                2 => repo_of(scheme).is_some_and(|(_, known)| known),
                3 => self.stars_of(scheme) > 0,
                _ => true,
            })
            .filter(|(scheme, _)| self.dark.is_none_or(|dark| dark == scheme.dark))
            .filter(|(scheme, _)| {
                query.split_whitespace().all(|word| {
                    scheme.name.to_lowercase().contains(word)
                        || scheme.author.to_lowercase().contains(word)
                })
            })
            .collect();
        if source == 3 {
            found.sort_by_cached_key(|(scheme, _)| {
                (
                    std::cmp::Reverse(self.stars_of(scheme)),
                    scheme.name.to_lowercase(),
                )
            });
        }
        found
    }

    fn render_sample(&self, scheme: &Scheme) -> Div {
        let made = scheme.theme();
        let (text, runs) = self.sample.as_ref();
        v_flex()
            .w_full()
            .h(rems_from_px(118.))
            .overflow_hidden()
            .rounded_t_md()
            .bg(made.colors.editor)
            .child(
                h_flex()
                    .flex_none()
                    .w_full()
                    .h(rems_from_px(20.))
                    .px_2()
                    .gap_1()
                    .bg(made.colors.background)
                    .children([8, 10, 11, 13, 14].map(|slot| {
                        div()
                            .size(rems_from_px(7.))
                            .rounded_full()
                            .bg(rgb(scheme.colors[slot]))
                    })),
            )
            .child(
                div()
                    .px_2()
                    .py_1p5()
                    .font_family("Geist Mono")
                    .text_size(rems_from_px(10.))
                    .line_height(rems_from_px(16.))
                    .whitespace_nowrap()
                    .text_color(made.colors.text)
                    .child(
                        StyledText::new(text.clone()).with_highlights(
                            runs.iter().map(|(range, kind)| {
                                (range.clone(), kind.color(&made.syntax).into())
                            }),
                        ),
                    ),
            )
    }

    fn render_card(
        &self,
        ix: usize,
        scheme: Scheme,
        own: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors;
        let current = cx.theme().name == scheme.name;
        let (picked, menu_of, edited) = (scheme.clone(), scheme.clone(), scheme.clone());
        let weak = cx.entity().downgrade();
        let group = SharedString::from(format!("theme-{ix}"));
        let (repo, page, stars) = (repo_of(&scheme), page_of(&scheme), self.stars_of(&scheme));
        v_flex()
            .id(("theme", ix))
            .group(group.clone())
            .flex_1()
            .min_w_0()
            .rounded_lg()
            .border_2()
            .border_color(if current { colors.accent } else { colors.border_variant })
            .bg(colors.surface)
            .cursor_pointer()
            .hover(|style| style.border_color(if current { colors.accent } else { colors.border }))
            .child(self.render_sample(&scheme))
            .child(
                h_flex()
                    .w_full()
                    .px_2p5()
                    .py_2()
                    .gap_2()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap_1p5()
                                    .child(div().min_w_0().child(Label::new(scheme.name.clone()).medium().truncate()))
                                    .children(repo.as_ref().filter(|(_, known)| *known).map(|(repo, _)| {
                                        div().id(("theme-known", ix)).flex_none().child(Icon::new(IconName::Shield).size(IconSize::XSmall).color(Color::Info)).tooltip(Tooltip::text(format!("Known project: colors of {repo}")))
                                    }))
                                    .when(stars > 0, |this| {
                                        this.child(
                                            h_flex()
                                                .flex_none()
                                                .gap_0p5()
                                                .child(Icon::new(IconName::Star).size(IconSize::XSmall).color(Color::Warning))
                                                .child(Label::new(crate::language::store::short_count(stars)).size(LabelSize::XSmall).color(Color::Muted)),
                                        )
                                    }),
                            )
                            .child(Label::new(if scheme.author.is_empty() { "Yours".into() } else { scheme.author.clone() }).size(LabelSize::XSmall).color(Color::Placeholder).truncate()),
                    )
                    .children(page.clone().map(|page| {
                        div().invisible().group_hover(group.clone(), |style| style.visible()).child(IconButton::new(("theme-page", ix), IconName::ExternalLink).size(ButtonSize::Compact).tooltip(page.trim_start_matches("https://").to_string()).on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            crate::os::browse(&page, cx);
                        }))
                    }))
                    .child(div().invisible().group_hover(group, |style| style.visible()).child(
                        IconButton::new(("theme-edit", ix), IconName::Pencil).size(ButtonSize::Compact).tooltip(if own { "Edit" } else { "Edit a copy" }).on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.edit(edited.clone(), own.then(|| edited.name.clone()), cx)
                        })),
                    ))
                    .when(current, |this| this.child(Icon::new(IconName::CheckCircle).size(IconSize::Small).color(Color::Accent))),
            )
            .on_click(cx.listener(move |_, _, window, cx| {
                if !own && let Err(error) = save(&picked, cx) {
                    act(window, cx, move |workspace, _, cx| workspace.toast(error, true, cx));
                    return;
                }
                apply(&picked.name, cx);
                cx.notify();
            }))
            .context_menu(move |menu, _, _| {
                let (edit, delete, copied) = (menu_of.clone(), menu_of.clone(), menu_of.clone());
                let (for_edit, for_delete) = (weak.clone(), weak.clone());
                let menu = menu
                    .entry(if own { "Edit" } else { "Edit a copy" }, Some(IconName::Pencil), move |_, cx| {
                        let scheme = edit.clone();
                        for_edit.update(cx, |this, cx| this.edit(scheme.clone(), own.then(|| scheme.name.clone()), cx)).ok();
                    })
                    .entry("Copy as base16 YAML", Some(IconName::Copy), move |_, cx| {
                        let lines: String = copied.colors.iter().enumerate().map(|(ix, color)| format!("  base{ix:02X}: \"{}\"\n", to_hex(*color))).collect();
                        let text = format!("system: \"base16\"\nname: \"{}\"\nauthor: \"{}\"\nvariant: \"{}\"\npalette:\n{lines}", copied.name, copied.author, if copied.dark { "dark" } else { "light" });
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                    });
                if !own {
                    return menu;
                }
                menu.separator().item(ContextMenuItem::new("Delete").icon(IconName::Trash).danger().on_click(move |window, cx| {
                    let scheme = delete.clone();
                    for_delete.update(cx, |this, cx| this.remove(scheme, window, cx)).ok();
                }))
            })
            .into_any_element()
    }

    fn render_built_in(&self, cx: &mut Context<Self>) -> Div {
        let colors = cx.theme().colors;
        let current = cx.theme().name.clone();
        h_flex().flex_wrap().gap_2().children(
            theme::themes(cx)
                .into_iter()
                .filter(|meta| !meta.custom)
                .enumerate()
                .map(|(ix, meta)| {
                    let name = meta.name.clone();
                    let selected = meta.name == current;
                    h_flex()
                        .id(("built-in", ix))
                        .h(rems_from_px(34.))
                        .px_3()
                        .gap_2()
                        .rounded_md()
                        .border_1()
                        .border_color(if selected {
                            colors.accent
                        } else {
                            colors.border
                        })
                        .cursor_pointer()
                        .hover(|style| style.bg(colors.element_hover))
                        .child(
                            div()
                                .size(rems_from_px(14.))
                                .rounded_full()
                                .border_1()
                                .border_color(meta.preview.border)
                                .bg(meta.preview.background),
                        )
                        .child(Label::new(meta.name.clone()))
                        .on_click(move |_, _, cx| apply(&name, cx))
                }),
        )
    }

    fn render_editor(&self, editing: &Editing, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        let scheme = &editing.scheme;
        let swatch = |slot: usize,
                      name: &'static str,
                      detail: &'static str,
                      color: u32,
                      cx: &mut Context<Self>| {
            let on = editing.slot == slot;
            h_flex()
                .id(("slot", slot))
                .w_full()
                .h(rems_from_px(40.))
                .px_2()
                .gap_3()
                .rounded_md()
                .border_1()
                .border_color(if on {
                    colors.accent
                } else {
                    gpui::transparent_black()
                })
                .when(on, |this| this.bg(colors.element_selected))
                .cursor_pointer()
                .hover(|style| style.bg(colors.element_hover))
                .child(
                    div()
                        .flex_none()
                        .size(rems_from_px(24.))
                        .rounded_md()
                        .border_1()
                        .border_color(colors.border)
                        .bg(rgb(color)),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(Label::new(name).size(LabelSize::Small).medium())
                        .child(
                            Label::new(detail)
                                .size(LabelSize::XSmall)
                                .color(Color::Placeholder)
                                .truncate(),
                        ),
                )
                .child(
                    Label::new(to_hex(color))
                        .size(LabelSize::XSmall)
                        .color(Color::Muted)
                        .mono(),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(editing) = &mut this.editing {
                        editing.slot = slot;
                        editing
                            .picker
                            .update(cx, |picker, cx| picker.set(color, cx));
                    }
                    cx.notify();
                }))
        };
        let used = [0, 5, 3, 14, 13, 10, 11, 9, 12, 8, 1, 2, 4, 6, 7, 15];
        let mut slots = vec![
            swatch(
                16,
                "Accent",
                "Buttons, focus and the cursor",
                scheme.accent_color(),
                cx,
            )
            .into_any_element(),
        ];
        slots.extend(used.into_iter().map(|slot| {
            swatch(slot, ROLES[slot].0, ROLES[slot].1, scheme.colors[slot], cx).into_any_element()
        }));
        h_flex()
            .size_full()
            .items_start()
            .child(
                ui::Faded::new("theme-slots", v_flex()
                    .size_full()
                    .p_3()
                    .border_r_1()
                    .border_color(colors.border_variant)
                    .children(slots)).color(colors.editor).flex_none().w(rems_from_px(340.)).h_full(),
            )
            .child(
                v_flex()
                    .id("theme-work")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .p_6()
                    .gap_5()
                    .child(
                        h_flex()
                            .w_full()
                            .flex_wrap()
                            .gap_3()
                            .child(div().w(rems_from_px(260.)).child(editing.name.clone()))
                            .child(h_flex().gap_2().child(Label::new("Dark").size(LabelSize::Small)).child(Switch::new("theme-dark", scheme.dark).on_click(cx.listener(|this, _, _, cx| {
                                if let Some(editing) = &mut this.editing {
                                    editing.scheme.dark = !editing.scheme.dark;
                                }
                                this.try_on(cx);
                            }))))
                            .child(div().flex_1())
                            .child(Button::new("theme-cancel", "Cancel").on_click(cx.listener(|this, _, window, cx| this.finish(false, window, cx))))
                            .child(Button::new("theme-save", "Save theme").style(ButtonStyle::Filled).icon(IconName::Check).on_click(cx.listener(|this, _, window, cx| this.finish(true, window, cx)))),
                    )
                    .child(Label::new("Pick a color on the left and change it here. EditAR wears the theme while you edit it.").size(LabelSize::Small).color(Color::Muted))
                    .child(
                        h_flex()
                            .w_full()
                            .flex_wrap()
                            .items_start()
                            .gap_8()
                            .child(editing.picker.clone())
                            .child(div().w(rems_from_px(380.)).max_w_full().rounded_lg().border_1().border_color(colors.border).child(self.render_sample(scheme).h(rems_from_px(150.)))),
                    ),
            )
            .into_any_element()
    }
}

impl Render for ThemesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        if let Some(editing) = &self.editing {
            return div()
                .track_focus(&self.focus)
                .size_full()
                .bg(colors.editor)
                .child(self.render_editor(editing, cx));
        }
        let found = Rc::new(self.listed(cx));
        let width = window.viewport_size().width / window.rem_size() * 16.;
        let columns = (((width - 420.) / 250.) as usize).clamp(1, 5);
        let lines = found.len().div_ceil(columns);
        let show = self.show;
        let empty = match (&self.status, show) {
            (_, Show::Mine) if saved().is_empty() => Some((
                "No themes of your own yet",
                "Create one, import a file or pick one from the catalog.".to_string(),
            )),
            (None, Show::Catalog) => Some((
                "Downloading the catalog…",
                "More than 400 color schemes from tinted-theming.".into(),
            )),
            (Some(Err(error)), Show::Catalog) if self.catalog.is_empty() => {
                Some(("The catalog could not be downloaded", error.to_string()))
            }
            (_, Show::Catalog) if self.source == 3 && self.stars.is_empty() => Some((
                "Counting stars…",
                "They come from GitHub, so this needs a connection.".into(),
            )),
            _ if found.is_empty() => {
                Some(("No matching themes", "Try another name or filter.".into()))
            }
            _ => None,
        };
        let count = match show {
            Show::Mine => String::new(),
            Show::Catalog => format!(
                "{} · only colors, a theme cannot run code",
                if found.len() == 1 {
                    "1 theme".into()
                } else {
                    format!("{} themes", found.len())
                }
            ),
        };
        let listed = found.clone();
        div().track_focus(&self.focus).size_full().bg(colors.editor).child(
            v_flex()
                .size_full()
                .child(
                    v_flex()
                        .flex_none()
                        .w_full()
                        .px_6()
                        .pt_5()
                        .pb_3()
                        .gap_4()
                        .child(
                            h_flex()
                                .w_full()
                                .gap_2()
                                .child(Icon::new(IconName::Palette).color(Color::Accent))
                                .child(Label::new("Themes").size(LabelSize::Title).semibold())
                                .child(div().flex_1())
                                .child(Button::new("theme-import", "Import…").icon(IconName::Upload).tooltip("base16 or base24 YAML, VS Code theme .json or .vsix").on_click(cx.listener(|this, _, window, cx| this.import(window, cx))))
                                .child(Button::new("theme-new", "New theme").icon(IconName::Plus).style(ButtonStyle::Filled).on_click(cx.listener(|this, _, _, cx| this.fresh(cx)))),
                        )
                        .children(self.root.as_ref().map(|root| only_here(root, cx)))
                        .child(self.render_built_in(cx))
                        .child(
                            h_flex()
                                .w_full()
                                .flex_wrap()
                                .gap_2()
                                .child(
                                    SegmentedControl::new("themes-show")
                                        .option("Yours", None)
                                        .option("Catalog", None)
                                        .selected((show == Show::Catalog) as usize)
                                        .size(ButtonSize::Compact)
                                        .on_select(cx.processor(|this, ix: usize, _, cx| if ix == 1 { this.browse(cx) } else {
                                            this.show = Show::Mine;
                                            cx.notify()
                                        })),
                                )
                                .child(
                                    SegmentedControl::new("themes-tone")
                                        .option("All", None)
                                        .option("Dark", Some(IconName::Moon))
                                        .option("Light", Some(IconName::Sun))
                                        .selected(match self.dark {
                                            None => 0,
                                            Some(true) => 1,
                                            Some(false) => 2,
                                        })
                                        .size(ButtonSize::Compact)
                                        .on_select(cx.processor(|this, ix: usize, _, cx| {
                                            this.dark = [None, Some(true), Some(false)][ix];
                                            cx.notify()
                                        })),
                                )
                                .when(show == Show::Catalog, |this| {
                                    this.child(
                                        SegmentedControl::new("themes-source")
                                            .option("Any origin", None)
                                            .option("GitHub", Some(IconName::GitBranch))
                                            .option("Known", Some(IconName::Shield))
                                            .option("Stars", Some(IconName::Star))
                                            .selected(self.source)
                                            .size(ButtonSize::Compact)
                                            .on_select(cx.processor(|this, ix: usize, _, cx| {
                                                this.source = ix;
                                                cx.notify()
                                            })),
                                    )
                                })
                                .child(div().w(rems_from_px(240.)).child(self.search.clone()))
                                .child(Label::new(count).size(LabelSize::XSmall).color(Color::Placeholder))
                                .when(show == Show::Catalog, |this| {
                                    this.child(IconButton::new("themes-refresh", IconName::Refresh).size(ButtonSize::Compact).tooltip("Download the catalog again").on_click(cx.listener(|this, _, _, cx| this.refresh(cx))))
                                }),
                        ),
                )
                .child(match empty {
                    Some((title, detail)) => div().flex_1().child(EmptyState::new(IconName::Palette, title, detail)).into_any_element(),
                    None => div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .child(
                            uniform_list(
                                "theme-cards",
                                lines,
                                cx.processor(move |this, range: Range<usize>, _, cx| {
                                    range
                                        .map(|line| {
                                            let cards = (0..columns).map(|column| {
                                                let ix = line * columns + column;
                                                match listed.get(ix) {
                                                    Some((scheme, own)) => this.render_card(ix, scheme.clone(), *own, cx),
                                                    None => div().flex_1().into_any_element(),
                                                }
                                            });
                                            h_flex().w_full().px_6().pb_4().gap_4().items_start().children(cards.collect::<Vec<_>>())
                                        })
                                        .collect::<Vec<_>>()
                                }),
                            )
                            .track_scroll(self.scroll.clone())
                            .size_full(),
                        )
                        .child(Scrollbar::new("themes-scroll", self.scroll.0.borrow().base_handle.clone()))
                        .into_any_element(),
                }),
        )
    }
}

pub fn only_here(root: &Path, cx: &App) -> AnyElement {
    let on = settings::in_project(root, "theme", cx);
    let name = root
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let path = root.to_string_lossy().into_owned();
    let detail = if on {
        "Other projects keep the general theme."
    } else {
        "Off: what you pick is for every project."
    };
    h_flex()
        .gap_3()
        .child(
            Switch::new("theme-only-here", on).on_click(move |_, _, cx| {
                let now = (!on).then(|| settings::get("theme", cx));
                settings::store(Some(&path), "theme", now, cx);
            }),
        )
        .child(
            Label::new(format!("Only for {name}"))
                .size(LabelSize::Small)
                .medium(),
        )
        .child(
            Label::new(detail)
                .size(LabelSize::Small)
                .color(Color::Muted),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_names() {
        let all: Vec<_> = [
            "OneDark",
            "Gruvbox dark, medium",
            "Rosé Pine",
            "Catppuccin Mocha",
            "Github Light",
            "Github Dark",
            "Dracula",
            "Tokyo Night Dark",
            "Tokyo Night Storm",
            "Default Dark",
        ]
        .map(|name| Scheme {
            name: name.into(),
            author: "".into(),
            dark: true,
            colors: [0; 16],
            accent: None,
        })
        .into();
        let found = |name: &str| {
            closest(name, &all).map(|(scheme, exact)| (scheme.name.to_string(), exact))
        };
        assert_eq!(found("One Dark Pro"), Some(("OneDark".into(), false)));
        assert_eq!(
            found("Gruvbox Dark Medium"),
            Some(("Gruvbox dark, medium".into(), true))
        );
        assert_eq!(
            found("Rosé Pine (no italics)"),
            Some(("Rosé Pine".into(), false))
        );
        assert_eq!(
            found("GitHub Light High Contrast"),
            Some(("Github Light".into(), false))
        );
        assert_eq!(found("Dracula Theme"), Some(("Dracula".into(), true)));
        assert_eq!(
            found("Tokyo Night"),
            Some(("Tokyo Night Dark".into(), false))
        );
        assert_eq!(
            (found("SynthWave '84"), found("Ship at Sea Dark")),
            (None, None)
        );
    }

    #[test]
    fn reads_schemes() {
        let lines: String = (0..16)
            .map(|ix| format!("  base{ix:02X}: \"#0000{ix:02x}\" # note\n"))
            .collect();
        let scheme = read_yaml(&format!("system: \"base16\"\nname: \"Night\"\nauthor: \"Me\"\nvariant: \"dark\"\npalette:\n{lines}")).unwrap();
        assert_eq!(
            (scheme.name.as_ref(), scheme.colors[15], scheme.dark),
            ("Night", 15, true)
        );
        assert_eq!(decode(&encode(&scheme)).unwrap(), scheme);

        let old: String = (0..16)
            .map(|ix| format!("base{ix:02X}: \"ffff{ix:02x}\"\n"))
            .collect();
        assert!(
            !read_yaml(&format!("scheme: \"Old\"\nauthor: \"Me\"\n{old}"))
                .unwrap()
                .dark
        );

        let code = r##"{ // theme
            "name": "Code", "colors": { "editor.background": "#101010", "editor.foreground": "#eeeeee", "button.background": "#ff000080", },
            "tokenColors": [ { "scope": ["comment", "x"], "settings": { "foreground": "#777777" } }, { "scope": "string, y", "settings": { "foreground": "#00ff00" } }, ],
        }"##;
        let scheme = read_vscode(code, "x").unwrap();
        assert_eq!(
            (scheme.colors[3], scheme.colors[11], scheme.accent),
            (0x777777, 0x00ff00, Some(0x880808))
        );
    }
}
