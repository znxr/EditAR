pub mod icons;
pub mod icons_view;
pub mod keymap;
pub mod keymaps;
pub mod languages;
pub mod schema;
pub mod themes;
pub mod view;
pub mod vscode;

use std::{
    cell::Cell,
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{LazyLock, RwLock, atomic::Ordering::Relaxed},
};

use gpui::{App, Global, px};
use serde_json::{Value, json};
use theme::{Accent, Density};

pub struct Settings {
    user: Value,
    base: Value,
    projects: Vec<(String, Value)>,
    shown: Cell<Option<usize>>,
}

impl Global for Settings {}

static ADOPTED: LazyLock<RwLock<HashMap<PathBuf, PathBuf>>> = LazyLock::new(Default::default);

pub fn lend(inner: &Path, outer: &Path) {
    if let Ok(mut all) = ADOPTED.write() {
        all.insert(inner.into(), outer.into());
    }
}

impl Settings {
    fn new(user: Value) -> Self {
        let mut base = defaults();
        for (key, entry) in user.as_object().into_iter().flatten() {
            base[key] = entry.clone();
        }
        let overrides = user["projects"].as_object().into_iter().flatten();
        let projects = overrides
            .filter(|(_, own)| own.as_object().is_some_and(|own| !own.is_empty()))
            .map(|(path, own)| {
                let mut all = base.clone();
                merge(&mut all, own);
                (path.clone(), all)
            })
            .collect();
        Self {
            user,
            base,
            projects,
            shown: Cell::new(None),
        }
    }

    fn of(&self, root: Option<&Path>) -> Option<usize> {
        let named = |root: &Path| {
            self.projects
                .iter()
                .position(|(path, _)| Path::new(path) == root)
        };
        let root = root.filter(|_| !self.projects.is_empty())?;
        named(root).or_else(|| named(ADOPTED.read().ok()?.get(root)?))
    }

    fn current(&self) -> &Value {
        self.shown
            .get()
            .and_then(|ix| self.projects.get(ix))
            .map_or(&self.base, |(_, all)| all)
    }

    fn owner(&self, key: &str) -> Option<String> {
        let (path, _) = self.projects.get(self.shown.get()?)?;
        self.user["projects"][path].get(key).map(|_| path.clone())
    }
}

pub fn merge(into: &mut Value, from: &Value) {
    match (into, from) {
        (Value::Object(into), Value::Object(from)) => {
            for (key, entry) in from {
                merge(into.entry(key).or_insert(Value::Null), entry);
            }
        }
        (into, from) => *into = from.clone(),
    }
}

pub fn enter(root: Option<&Path>, cx: &App) {
    let settings = cx.global::<Settings>();
    let found = settings.of(root);
    settings.shown.set(found);
    cx.global::<theme::Themes>().show(found);
}

fn home(variable: &str, fallback: &str) -> PathBuf {
    if cfg!(windows) && std::env::var_os(variable).is_none() {
        let (base, inside) = if fallback == ".config" {
            ("APPDATA", "")
        } else {
            (
                "LOCALAPPDATA",
                fallback.rsplit('/').next().unwrap_or_default(),
            )
        };
        return PathBuf::from(std::env::var_os(base).unwrap_or_default())
            .join(ui::NAME)
            .join(inside.trim_start_matches('.'));
    }
    std::env::var_os(variable)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| crate::os::home().join(fallback))
        .join(ui::NAME.to_lowercase())
}

pub fn settings_path() -> PathBuf {
    home("XDG_CONFIG_HOME", ".config").join("settings.json")
}

pub fn cache_dir() -> PathBuf {
    home("XDG_CACHE_HOME", ".cache")
}

pub fn data_dir() -> PathBuf {
    home("XDG_DATA_HOME", ".local/share")
}

fn state_path() -> PathBuf {
    home("XDG_STATE_HOME", ".local/state").join("state.json")
}

pub fn write_json(path: &PathBuf, value: &Value) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    fs::write(
        &temporary,
        serde_json::to_string_pretty(value).unwrap_or_default(),
    )?;
    fs::rename(temporary, path)
}

pub fn state() -> Value {
    fs::read_to_string(state_path())
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}

pub fn update_state(change: impl FnOnce(&mut Value)) {
    let mut value = state();
    change(&mut value);
    let _ = write_json(&state_path(), &value);
}

pub fn defaults() -> Value {
    json!({
        "theme": "Midnight",
        "accent": "Violet",
        "density": "Comfortable",
        "glass": false,
        "glass_opacity": 0.82,
        "ui_font_size": null,
        "font_size": null,
        "zoom": 0,
        "form_view": true,
        "log_view": true,
        "api_client": true,
        "api_insecure": false,
        "api_sort": "Name",
        "font_family": theme::DEFAULT_MONO_FONT,
        "line_height": "Comfortable",
        "sidebar_side": "Left",
        "sidebar_open": true,
        "sidebar_panel": "Explorer",
        "sidebar_width": 280,
        "agent_side": "Right",
        "agent_open": false,
        "agent_width": 400,
        "activity_bar": true,
        "terminal_side": "Bottom",
        "terminal_open": false,
        "terminal_height": 300,
        "terminal_width": 520,
        "git_details": "Below",
        "graph_widths": {},
        "sticky_scroll": true,
        "inlay_hints": true,
        "code_lens": true,
        "linked_tags": true,
        "highlight_word": true,
        "ai_completion": "Off",
        "inline_values": true,
        "semantic_colors": true,
        "sticky_lines": 5,
        "breadcrumbs": true,
        "package_manager": "Automatic",
        "api_hide_secrets": true,
        "image_background": "Squares",
        "vim": false,
        "vim_ctrl_keys": true,
        "vim_clipboard": "Yank",
        "vim_smartcase": true,
        "vim_hints": true,
        "vim_leader": "space",
        "vim_menu": true,
        "vim_keys": [],
        "line_numbers": "On",
        "cursor_style": "Bar",
        "cursor_blink": true,
        "active_line": true,
        "match_brackets": true,
        "smooth_scroll": true,
        "high_contrast": false,
        "reduce_motion": false,
        "autocomplete": true,
        "hover_info": true,
        "indent": "4 spaces",
        "auto_save": "Off",
        "trim_on_save": false,
        "final_newline": false,
        "editorconfig": true,
        "agent_tools": true,
        "proactive": "On",
        "proactive_ideas": true,
        "proactive_limit": 12,
        "custom_commands": [],
        "restore_tabs": true,
        "keep_unsaved": true,
        "updates": true,
        "crash_reports": true,
        "open_project": "This window",
        "explorer_reveal": true,
        "status_bar": true,
        "minimap": false,
        "rainbow_brackets": true,
        "smart_comments": true,
        "markdown_preview": true,
        "hide_secrets": false,
        "terminal_shell": "",
        "terminal_font": "",
        "terminal_scrollback": 10000,
        "terminal_copy_on_select": false,
        "docker": "Auto",
        "ai": true,
        "frame_meter": false,
        "inline_blame": true,
        "format_on_save": false,
        "auto_close": true,
        "indent_guides": true,
        "git_avatars": true,
        "git_dates": "Relative",
        "git_auto_fetch": 15,
        "git_fetch_all": true,
        "git_fetch_prune": true,
        "git_tree": false,
        "inner_repos": 2,
        "commit_style": "Like this repository",
        "commit_details": false,
        "commit_language": "Automatic",
        "commit_notes": "",
        "commit_model": "",
        "git_graph_limit": 20000,
        "git_graph_branches": "All",
        "git_graph_remotes": true,
        "git_graph_tags": true,
        "git_graph_author": true,
        "git_graph_date": true,
        "git_graph_hash": true,
        "agent": "Claude Code",
        "agent_connect": true,
        "agent_share_file": true,
        "agent_thoughts": false,
        "agent_notify": true,
        "agent_tests": true,
        "agent_summary": true,
        "agent_defaults": {},
        "agents": {},
        "mcp": {},
        "tickets": [],
        "own_languages": {},
        "icon_pack": "",
        "own_icons": {},
        "work_summary": { "days": [], "time": "09:00", "period": 0, "agent": false },
        "servers": {},
        "keymap": [],
        "keymap_base": "EditAR",
        "idle_servers": 10,
        "live_projects": 3,
        "idle_background": false,
        "projects": {},
        "languages": {},
        "associations": {},
        "exclude": [],
        "tools": {},
        "server_settings": {}
    })
}

pub const LAYOUT: [&str; 15] = [
    "terminal_side",
    "terminal_open",
    "terminal_height",
    "terminal_width",
    "sidebar_side",
    "sidebar_open",
    "sidebar_panel",
    "sidebar_width",
    "agent_side",
    "agent_open",
    "agent_width",
    "activity_bar",
    "status_bar",
    "git_details",
    "graph_widths",
];

pub fn default(key: &str) -> Value {
    defaults()[key].clone()
}

pub fn is_default(key: &str, cx: &App) -> bool {
    let (current, standard) = (get(key, cx), default(key));
    current == standard
        || standard
            .as_f64()
            .is_some_and(|standard| current.as_f64() == Some(standard))
}

pub fn text(key: &str, cx: &App) -> String {
    cx.global::<Settings>().current()[key]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

pub fn toggle(key: &str, cx: &mut App) {
    set(key, json!(!flag(key, cx)), cx);
}

pub fn get(key: &str, cx: &App) -> Value {
    cx.global::<Settings>().current()[key].clone()
}

pub fn flag(key: &str, cx: &App) -> bool {
    cx.global::<Settings>().current()[key]
        .as_bool()
        .unwrap_or(false)
}

pub fn of(root: &Path, key: &str, cx: &App) -> Value {
    let settings = cx.global::<Settings>();
    settings
        .of(Some(root))
        .map_or(&settings.base, |ix| &settings.projects[ix].1)[key]
        .clone()
}

pub fn for_lang(key: &str, lang: &str, cx: &App) -> Value {
    let all = cx.global::<Settings>().current();
    all["languages"][lang].get(key).unwrap_or(&all[key]).clone()
}

pub fn user(cx: &App) -> Value {
    cx.global::<Settings>().user.clone()
}

pub fn in_project(root: &Path, key: &str, cx: &App) -> bool {
    cx.global::<Settings>().user["projects"][root.to_string_lossy().as_ref()]
        .get(key)
        .is_some()
}

struct Held(Option<(String, Value)>);

impl Global for Held {}

pub fn hold(key: &str, value: Value, cx: &mut App) {
    let settings = cx.global_mut::<Settings>();
    let shown = settings
        .shown
        .get()
        .filter(|ix| *ix < settings.projects.len());
    shown.map_or(&mut settings.base, |ix| &mut settings.projects[ix].1)[key] = value.clone();
    cx.set_global(Held(Some((key.into(), value))));
    cx.refresh_windows();
}

pub fn release(cx: &mut App) {
    let held = cx
        .has_global::<Held>()
        .then(|| cx.global_mut::<Held>().0.take())
        .flatten();
    if let Some((key, value)) = held {
        set(&key, value, cx);
    }
}

pub fn reset_all(cx: &mut App) {
    let path = settings_path();
    if path.exists()
        && let Err(error) = fs::copy(&path, path.with_extension("backup.json"))
            .and_then(|_| write_json(&path, &json!({})))
    {
        eprintln!("editar: could not reset the settings: {error}");
        return;
    }
    load(cx);
}

pub fn parse(text: &str) -> Result<Value, serde_json::Error> {
    if text.trim().is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_str(text)
        .or_else(|_| serde_json::from_str(&crate::settings::themes::strip_comments(text)))
}

pub fn set(key: &str, value: Value, cx: &mut App) {
    let project = cx.global::<Settings>().owner(key);
    store(project.as_deref(), key, Some(value), cx);
}

pub fn store(project: Option<&str>, key: &str, value: Option<Value>, cx: &mut App) {
    let change = |user: &mut Value| {
        let place = match project {
            Some(path) => {
                if !user["projects"].is_object() {
                    user["projects"] = json!({});
                }
                &mut user["projects"][path]
            }
            None => user,
        };
        match &value {
            Some(value) => place[key] = value.clone(),
            None => drop(place.as_object_mut().and_then(|place| place.remove(key))),
        }
        if let (Some(path), Some(all)) = (
            project,
            user.get_mut("projects").and_then(Value::as_object_mut),
        ) && all[path].as_object().is_none_or(|own| own.is_empty())
        {
            all.remove(path);
        }
    };
    let path = settings_path();
    let stored = fs::read_to_string(&path).unwrap_or_default();
    if let Some(mut user) = parse(&stored).ok().filter(Value::is_object) {
        change(&mut user);
        if let Err(error) = write_json(&path, &user) {
            eprintln!("editar: could not save the settings: {error}");
        }
    }
    let mut user = user(cx);
    change(&mut user);
    adopt(user, cx);
}

pub fn replace(user: Value, cx: &mut App) -> std::io::Result<()> {
    let path = settings_path();
    write_json(&path.with_extension("backup.json"), &self::user(cx))?;
    write_json(&path, &user)?;
    adopt(user, cx);
    Ok(())
}

fn adopt(user: Value, cx: &mut App) {
    let next = Settings::new(user);
    if cx.has_global::<Settings>() {
        let before = cx.global::<Settings>();
        let shown = before.shown.get().and_then(|ix| before.projects.get(ix));
        next.shown
            .set(next.of(shown.map(|(path, _)| Path::new(path))));
    }
    cx.set_global(next);
    apply(cx);
}

fn drop_old_zoom() {
    let path = settings_path();
    let Some(mut user) = fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
    else {
        return;
    };
    if user.get("zoom").is_none()
        && user["font_size"].is_number()
        && user["font_size"] == user["ui_font_size"]
    {
        if let Some(user) = user.as_object_mut() {
            user.remove("font_size");
            user.remove("ui_font_size");
            user.insert("zoom".into(), json!(0));
        }
        let _ = write_json(&path, &user);
    }
}

fn adopt_layout() {
    let moved = [
        ("left_width", "sidebar_width"),
        ("right_width", "agent_width"),
        ("agent_open", "agent_open"),
        ("graph_widths", "graph_widths"),
    ];
    let state = state();
    if moved.iter().all(|(old, _)| state[old].is_null()) {
        return;
    }
    let path = settings_path();
    let stored = fs::read_to_string(&path).unwrap_or("{}".into());
    let Some(mut user) = serde_json::from_str::<Value>(&stored)
        .ok()
        .filter(Value::is_object)
    else {
        return;
    };
    for (old, new) in moved {
        if user[new].is_null() && !state[old].is_null() {
            user[new] = state[old].clone();
        }
    }
    if write_json(&path, &user).is_ok() {
        update_state(|state| {
            if let Some(state) = state.as_object_mut() {
                moved.iter().for_each(|(old, _)| drop(state.remove(*old)));
            }
        });
    }
}

pub fn font_size(key: &str, cx: &App) -> f64 {
    let value = &cx.global::<Settings>().base;
    value[key]
        .as_f64()
        .unwrap_or(if value["density"] == "Compact" {
            13.
        } else {
            14.
        })
}

pub fn zoom(cx: &App) -> i64 {
    cx.global::<Settings>().base["zoom"].as_i64().unwrap_or(0)
}

pub fn load(cx: &mut App) -> Option<String> {
    drop_old_zoom();
    adopt_layout();
    let read = parse(&fs::read_to_string(settings_path()).unwrap_or_default());
    let issue = read
        .as_ref()
        .err()
        .map(|error| format!("settings.json: {error}"));
    adopt(
        read.ok()
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({})),
        cx,
    );
    issue
}

fn apply(cx: &mut App) {
    let value = cx.global::<Settings>().base.clone();
    let (ui, code) = (font_size("ui_font_size", cx), font_size("font_size", cx));
    let size = |size: f64| px((size + zoom(cx) as f64) as f32);
    let (ui, code) = (size(ui), size(code));
    theme::HIGH_CONTRAST.store(value["high_contrast"] == true, Relaxed);
    theme::CALM.store(value["reduce_motion"] == true, Relaxed);
    theme::set_theme(value["theme"].as_str().unwrap_or(theme::DEFAULT_THEME), cx);
    if let Some(accent) = Accent::ALL
        .into_iter()
        .find(|accent| value["accent"] == accent.label())
    {
        theme::set_accent(accent, cx);
    }
    theme::set_density(
        if value["density"] == "Compact" {
            Density::Compact
        } else {
            Density::Comfortable
        },
        cx,
    );
    theme::set_ui_font_size(ui, cx);
    theme::set_mono_font_size(code, cx);
    let spacing = match value["line_height"].as_str() {
        Some("Compact") => 1.35,
        Some("Relaxed") => 1.8,
        _ => theme::MONO_LINE_HEIGHT_RATIO,
    };
    theme::set_mono_line_ratio(spacing, cx);
    let opacity = value["glass_opacity"]
        .as_f64()
        .unwrap_or(0.82)
        .clamp(0.5, 0.98) as f32;
    theme::set_glass(
        (value["glass"] == true && !cfg!(windows)).then_some(opacity),
        cx,
    );
    if let Some(family) = value["font_family"].as_str() {
        theme::set_mono_font_family(family.to_string().into(), cx);
    }
    let own: Vec<_> = cx
        .global::<Settings>()
        .projects
        .iter()
        .map(|(_, all)| {
            let accent = Accent::ALL
                .into_iter()
                .find(|accent| all["accent"] == accent.label());
            (
                all["theme"]
                    .as_str()
                    .unwrap_or(theme::DEFAULT_THEME)
                    .to_string(),
                accent.unwrap_or_default(),
            )
        })
        .collect();
    theme::set_others(&own, cx);
    let settings = cx.global::<Settings>();
    cx.global::<theme::Themes>().show(settings.shown.get());
    icons::load(
        value["icon_pack"].as_str().unwrap_or_default(),
        &value["own_icons"],
    );
    crate::editor::syntax::learn(&value["own_languages"]);
    crate::editor::syntax::associate(&value["associations"]);
    cx.refresh_windows();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_override() {
        let user = json!({ "theme": "A", "tools": { "x": ["php"] }, "projects": { "/a": { "theme": "B", "tools": { "y": ["css"] } }, "/b": {} } });
        let settings = Settings::new(user);
        assert_eq!(settings.current()["theme"], "A");
        settings.shown.set(settings.of(Some(Path::new("/a"))));
        assert_eq!(
            (
                settings.current()["theme"].as_str(),
                settings.current()["tools"].as_object().unwrap().len()
            ),
            (Some("B"), 2)
        );
        assert_eq!(
            (settings.owner("theme").as_deref(), settings.owner("glass")),
            (Some("/a"), None)
        );
        assert_eq!(settings.of(Some(Path::new("/b"))), None);
        assert_eq!(
            parse("{ // note\n \"a\": [1,], }").unwrap(),
            json!({ "a": [1] })
        );
    }
}
