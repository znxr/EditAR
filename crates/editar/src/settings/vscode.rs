use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use futures::StreamExt;
use gpui::{FocusHandle, Focusable, PathPromptOptions, ScrollHandle};
use serde_json::{Map, Value, json};
use ui::{ProgressBar, WithBar, prelude::*};

use crate::{
    editor::syntax::Lang,
    language::lsp::{Lsp, SERVERS, on_path},
    language::store,
    language::tools,
    settings,
    settings::keymap,
    settings::keymaps::{self, Source},
    settings::themes,
    workspace::act,
};

const EDITORS: [(&str, &str, &str); 6] = [
    ("VS Code", "Code", ".vscode"),
    ("Insiders", "Code - Insiders", ".vscode-insiders"),
    ("VSCodium", "VSCodium", ".vscode-oss"),
    ("Code OSS", "Code - OSS", ".vscode-oss"),
    ("Cursor", "Cursor", ".cursor"),
    ("Windsurf", "Windsurf", ".windsurf"),
];

const EXTENSIONS: [(&str, &str, &str); 52] = [
    (
        "bmewburn.vscode-intelephense-client",
        "intelephense",
        "intelephense",
    ),
    (
        "devsense.phptools-vscode devsense.intelli-php-vscode",
        "",
        "devsense-php-ls",
    ),
    ("phpactor.vscode-phpactor", "phpactor", "phpactor"),
    ("dbaeumer.vscode-eslint", "eslint", "eslint-lsp"),
    (
        "esbenp.prettier-vscode prettier.prettier-vscode",
        "prettier",
        "prettier",
    ),
    (
        "stylelint.vscode-stylelint",
        "stylelint",
        "stylelint-language-server",
    ),
    ("biomejs.biome", "biome", "biome"),
    ("oxc.oxc-vscode", "oxc", "oxlint"),
    (
        "bradlc.vscode-tailwindcss",
        "tailwindCSS",
        "tailwindcss-language-server",
    ),
    ("antfu.unocss", "unocss", "unocss-language-server"),
    (
        "vue.volar octref.vetur",
        "volar vue vetur",
        "vue-language-server",
    ),
    ("svelte.svelte-vscode", "svelte", "svelte-language-server"),
    ("astro-build.astro-vscode", "astro", "astro-language-server"),
    ("angular.ng-template", "angular", "angular-language-server"),
    ("redhat.vscode-yaml", "yaml", "yaml-language-server"),
    (
        "ms-azuretools.vscode-docker docker.docker",
        "",
        "dockerfile-language-server",
    ),
    (
        "ms-python.python ms-python.vscode-pylance ms-pyright.pyright",
        "python",
        "pyright",
    ),
    ("detachhead.basedpyright", "basedpyright", "basedpyright"),
    ("charliermarsh.ruff", "ruff", "ruff"),
    ("ms-python.black-formatter", "black-formatter", "black"),
    ("ms-python.autopep8", "autopep8", "autopep8"),
    ("rust-lang.rust-analyzer", "rust-analyzer", "rust-analyzer"),
    ("golang.go", "go gopls", "gopls"),
    (
        "llvm-vs-code-extensions.vscode-clangd ms-vscode.cpptools",
        "clangd C_Cpp",
        "clangd",
    ),
    ("sumneko.lua", "Lua", "lua-language-server"),
    ("johnnymorganz.stylua", "stylua", "stylua"),
    (
        "mads-hartmann.bash-ide-vscode",
        "bashIde",
        "bash-language-server",
    ),
    (
        "foxundermoon.shell-format mkhl.shfmt",
        "shellformat",
        "shfmt",
    ),
    ("tamasfe.even-better-toml", "evenBetterToml", "taplo"),
    ("prisma.prisma", "prisma", "prisma-language-server"),
    (
        "graphql.vscode-graphql",
        "graphql-config",
        "graphql-language-service-cli",
    ),
    ("denoland.vscode-deno", "deno", "deno"),
    ("hashicorp.terraform", "terraform", "terraform-ls"),
    ("shopify.ruby-lsp", "rubyLsp", "ruby-lsp"),
    ("ziglang.vscode-zig", "zig", "zls"),
    (
        "elixir-lsp.vscode-elixir-ls jakebecker.elixir-ls",
        "elixirLS",
        "elixir-ls",
    ),
    (
        "streetsidesoftware.code-spell-checker",
        "cSpell",
        "cspell-lsp",
    ),
    (
        "shufo.vscode-blade-formatter",
        "bladeFormatter",
        "blade-formatter",
    ),
    ("junstyle.php-cs-fixer", "php-cs-fixer", "php-cs-fixer"),
    ("open-southeners.laravel-pint", "laravel-pint", "pint"),
    (
        "laravel.vscode-laravel amiralizadeh9480.laravel-extra-intellisense",
        "Laravel",
        "laravel_lsp",
    ),
    ("valeryanm.vscode-phpsab", "phpsab", "phpcbf phpcs"),
    ("ikappas.phpcs shevaua.phpcs", "phpcs", "phpcs"),
    (
        "sanderronde.phpstan-vscode swordev.phpstan breezelin.phpstan",
        "phpstan",
        "phpstan",
    ),
    (
        "mblode.twig-language-2 whatwedo.twig",
        "",
        "twiggy-language-server",
    ),
    (
        "ms-dotnettools.csharp ms-dotnettools.csdevkit",
        "",
        "roslyn-language-server",
    ),
    (
        "ms-vscode.powershell",
        "powershell",
        "powershell-editor-services",
    ),
    ("haskell.haskell", "haskell", "haskell-language-server"),
    (
        "vscode.typescript-language-features ms-vscode.vscode-typescript-next",
        "typescript javascript",
        "typescript-language-server",
    ),
    ("vscode.css-language-features", "css scss less", "css-lsp"),
    ("vscode.html-language-features", "html", "html-lsp"),
    ("vscode.json-language-features", "json", "json-lsp"),
];

const SECTIONS: &str = "intelephense typescript javascript css scss less html json yaml eslint stylelint tailwindCSS rust-analyzer gopls python basedpyright Lua svelte vue biome bashIde deno prettier phpstan phpcs php-cs-fixer unocss cSpell ruff";
const RENAMED: [(&str, &str); 4] = [
    ("phpsab", "phpcbf"),
    ("laravel-pint", "pint"),
    ("bladeFormatter.format", "blade-formatter"),
    ("bladeFormatter", "blade-formatter"),
];
const HELD_GLOBALLY: [&str; 10] = [
    "font_size",
    "font_family",
    "ui_font_size",
    "line_height",
    "zoom",
    "density",
    "glass",
    "ai",
    "restore_tabs",
    "keep_unsaved",
];

#[derive(Default, Debug)]
pub struct Found {
    ours: Map<String, Value>,
    theme: Option<String>,
    wants: Vec<(String, String, bool)>,
    kept: Vec<String>,
    dropped: Vec<String>,
}

pub fn is_foreign(value: &Value) -> bool {
    value.as_object().is_some_and(|all| {
        all.keys()
            .any(|key| key.contains('.') || key.starts_with('['))
    })
}

fn language(id: &str) -> Option<&'static Lang> {
    let wanted = match id {
        "jsonc" | "json5" => "json",
        "dockercompose" | "github-actions-workflow" => "yaml",
        "jsx-tags" => "javascriptreact",
        other => other,
    };
    Lang::all().find(|lang| lang.id == wanted && wanted != "plaintext")
}

fn packages(extension: &str) -> Option<&'static str> {
    EXTENSIONS
        .iter()
        .find(|(ids, ..)| ids.split(' ').any(|id| id.eq_ignore_ascii_case(extension)))
        .map(|(.., names)| *names)
}

fn font(listed: &str, fonts: &[String]) -> Option<String> {
    listed
        .split(',')
        .map(|name| name.trim().trim_matches(['\'', '"']))
        .find_map(|name| {
            fonts
                .iter()
                .find(|font| font.eq_ignore_ascii_case(name))
                .cloned()
        })
}

fn simple(
    key: &str,
    value: &Value,
    all: &Map<String, Value>,
    fonts: &[String],
) -> Option<Vec<(&'static str, Value)>> {
    let yes = |name: &'static str| Some(vec![(name, json!(value.as_bool()?))]);
    let pick = |name: &'static str, options: &[(&str, &str)]| {
        options
            .iter()
            .find(|(from, _)| Some(*from) == value.as_str())
            .map(|(_, to)| vec![(name, json!(to))])
    };
    let unless = |name: &'static str, off: &[&str]| {
        Some(vec![(
            name,
            json!(
                value
                    .as_bool()
                    .unwrap_or_else(|| !off.contains(&value.as_str().unwrap_or_default()))
            ),
        )])
    };
    let size = || {
        value
            .as_f64()
            .map(|size| json!(size.round().clamp(10., 22.)))
    };
    match key {
        "editor.fontSize" => Some(vec![("font_size", size()?)]),
        "editor.fontFamily" => Some(vec![("font_family", json!(font(value.as_str()?, fonts)?))]),
        "editor.lineHeight" => {
            let height = value.as_f64().filter(|height| *height > 0.)?;
            let ratio = if height < 8. {
                height
            } else {
                height
                    / all
                        .get("editor.fontSize")
                        .and_then(Value::as_f64)
                        .unwrap_or(14.)
            };
            Some(vec![(
                "line_height",
                json!(if ratio < 1.45 {
                    "Compact"
                } else if ratio > 1.7 {
                    "Relaxed"
                } else {
                    "Comfortable"
                }),
            )])
        }
        "window.zoomLevel" => Some(vec![(
            "zoom",
            json!((value.as_f64()? * 3.).round().clamp(-4., 8.) as i64),
        )]),
        "editor.formatOnSave" => yes("format_on_save"),
        "files.trimTrailingWhitespace" => yes("trim_on_save"),
        "files.insertFinalNewline" => yes("final_newline"),
        "files.autoSave" => pick(
            "auto_save",
            &[
                ("off", "Off"),
                ("afterDelay", "After a delay"),
                ("onFocusChange", "On focus change"),
                ("onWindowChange", "On focus change"),
            ],
        ),
        "editor.minimap.enabled" => yes("minimap"),
        "editor.lineNumbers" => pick(
            "line_numbers",
            &[
                ("on", "On"),
                ("interval", "On"),
                ("off", "Off"),
                ("relative", "Relative"),
            ],
        ),
        "editor.cursorStyle" => pick(
            "cursor_style",
            &[
                ("line", "Bar"),
                ("line-thin", "Bar"),
                ("block", "Block"),
                ("block-outline", "Block"),
                ("underline", "Underline"),
                ("underline-thin", "Underline"),
            ],
        ),
        "editor.cursorBlinking" => unless("cursor_blink", &["solid"]),
        "editor.renderLineHighlight" => unless("active_line", &["none", "gutter"]),
        "editor.matchBrackets" => unless("match_brackets", &["never"]),
        "editor.bracketPairColorization.enabled" => yes("rainbow_brackets"),
        "editor.guides.indentation" => yes("indent_guides"),
        "editor.inlayHints.enabled" => Some(vec![(
            "inlay_hints",
            json!(!matches!(value.as_str()?, "off")),
        )]),
        "editor.codeLens" => yes("code_lens"),
        "editor.linkedEditing" => yes("linked_tags"),
        "editor.occurrencesHighlight" => unless("highlight_word", &["off"]),
        "editor.semanticHighlighting.enabled" => yes("semantic_colors"),
        "editor.stickyScroll.enabled" => yes("sticky_scroll"),
        "editor.stickyScroll.maxLineCount" => {
            Some(vec![("sticky_lines", json!(value.as_u64()?.clamp(1, 10)))])
        }
        "editor.autoClosingBrackets" => unless("auto_close", &["never"]),
        "editor.quickSuggestions" => {
            let on = |value: &Value| value.as_bool().unwrap_or(value != "off");
            Some(vec![(
                "autocomplete",
                json!(
                    value
                        .as_object()
                        .map_or(on(value), |all| all.get("other").is_none_or(on))
                ),
            )])
        }
        "editor.hover.enabled" => unless("hover_info", &["off"]),
        "editor.smoothScrolling" => yes("smooth_scroll"),
        "breadcrumbs.enabled" => yes("breadcrumbs"),
        "workbench.statusBar.visible" => yes("status_bar"),
        "workbench.activityBar.visible" => yes("activity_bar"),
        "workbench.activityBar.location" => unless("activity_bar", &["hidden"]),
        "workbench.sideBar.location" => {
            let right = value == "right";
            Some(vec![
                ("sidebar_side", json!(if right { "Right" } else { "Left" })),
                ("agent_side", json!(if right { "Left" } else { "Right" })),
            ])
        }
        "workbench.panel.defaultLocation" => {
            pick("terminal_side", &[("bottom", "Bottom"), ("right", "Right")])
        }
        "window.openFoldersInNewWindow" => pick(
            "open_project",
            &[("on", "New window"), ("off", "This window")],
        ),
        "window.restoreWindows" => unless("restore_tabs", &["none"]),
        "files.hotExit" => unless("keep_unsaved", &["off"]),
        "explorer.autoReveal" => unless("explorer_reveal", &[]),
        "chat.disableAIFeatures" => Some(vec![("ai", json!(!value.as_bool()?))]),
        "scm.defaultViewMode" => Some(vec![("git_tree", json!(value == "tree"))]),
        "git.autoRepositoryDetection" => (value == false || value == "openEditors")
            .then(|| vec![("inner_repos", json!(0))])
            .or(Some(Vec::new())),
        "git.repositoryScanMaxDepth" => {
            let off = all
                .get("git.autoRepositoryDetection")
                .is_some_and(|on| on == false);
            let depth = value.as_i64()?;
            let depth = if depth < 0 { 4 } else { depth.min(4) };
            Some(vec![("inner_repos", json!(if off { 0 } else { depth }))])
        }
        "git.autofetch" => {
            let minutes = all
                .get("git.autofetchPeriod")
                .and_then(Value::as_u64)
                .unwrap_or(180)
                .div_ceil(60);
            let minutes = if minutes <= 1 {
                1
            } else if minutes <= 5 {
                5
            } else {
                15
            };
            let on = value != false;
            Some(
                vec![
                    ("git_auto_fetch", json!(if on { minutes } else { 0 })),
                    ("git_fetch_all", json!(value == "all")),
                ]
                .into_iter()
                .take(if on { 2 } else { 1 })
                .collect(),
            )
        }
        "git.autofetchPeriod" => all.contains_key("git.autofetch").then(Vec::new),
        "git.pruneOnFetch" => yes("git_fetch_prune"),
        "git.blame.editorDecoration.enabled" | "gitlens.currentLine.enabled" => yes("inline_blame"),
        "terminal.integrated.fontFamily" => Some(vec![(
            "terminal_font",
            json!(font(value.as_str()?, fonts)?),
        )]),
        "terminal.integrated.scrollback" => Some(vec![(
            "terminal_scrollback",
            json!(value.as_u64()?.clamp(100, 100_000)),
        )]),
        "terminal.integrated.copyOnSelection" => yes("terminal_copy_on_select"),
        "terminal.integrated.defaultProfile.linux" if cfg!(target_os = "linux") => shell(value),
        "terminal.integrated.defaultProfile.osx" if cfg!(target_os = "macos") => shell(value),
        "files.exclude" => {
            let hidden: Vec<_> = value
                .as_object()?
                .iter()
                .filter(|(_, on)| **on == true)
                .map(|(pattern, _)| pattern.clone())
                .collect();
            Some(vec![("exclude", json!(hidden))])
        }
        "files.associations" => {
            let known: Map<String, Value> = value
                .as_object()?
                .iter()
                .filter_map(|(pattern, id)| {
                    Some((pattern.clone(), json!(language(id.as_str()?)?.id)))
                })
                .collect();
            (!known.is_empty()).then(|| vec![("associations", json!(known))])
        }
        _ => None,
    }
}

fn shell(value: &Value) -> Option<Vec<(&'static str, Value)>> {
    Some(vec![("terminal_shell", json!(on_path(value.as_str()?)?))])
}

fn indent(block: &Map<String, Value>, all: &Map<String, Value>) -> Option<Value> {
    let keys = ["editor.tabSize", "editor.insertSpaces"];
    if keys.iter().all(|key| !block.contains_key(*key)) {
        return None;
    }
    let read = |key: &str| block.get(key).or(all.get(key));
    if read(keys[1]).is_some_and(|spaces| *spaces == false) {
        return Some(json!("Tabs"));
    }
    let size = read(keys[0])
        .and_then(|size| size.as_u64().or_else(|| size.as_str()?.parse().ok()))
        .unwrap_or(4)
        .clamp(1, 16);
    Some(json!(format!("{size} spaces")))
}

fn nest(into: &mut Value, path: &[&str], value: Value) {
    let Some((key, rest)) = path.split_first() else {
        return *into = value;
    };
    if !into.is_object() {
        *into = json!({});
    }
    nest(&mut into[*key], rest, value);
}

fn section(key: &str, value: &Value, into: &mut Value) -> bool {
    let mut value = value.clone();
    if key == "yaml.schemas"
        && let Some(all) = value.as_object_mut()
    {
        all.retain(|url, _| !(url.starts_with("file:") && url.contains("/extensions/")));
        if all.is_empty() {
            return false;
        }
    }
    if let Some((from, to)) = RENAMED.iter().find(|(from, _)| {
        key.strip_prefix(from)
            .is_some_and(|rest| rest.starts_with('.'))
    }) {
        let path: Vec<_> = std::iter::once(*to)
            .chain(key[from.len() + 1..].split('.'))
            .collect();
        nest(into, &path, value);
        return true;
    }
    let known = SECTIONS.split(' ').any(|name| {
        key.strip_prefix(name)
            .is_some_and(|rest| rest.starts_with('.'))
    });
    if known {
        nest(into, &key.split('.').collect::<Vec<_>>(), value);
    }
    known
}

pub fn convert(source: &Value, extensions: &[String], fonts: &[String]) -> Found {
    let empty = Map::new();
    let all = source.as_object().unwrap_or(&empty);
    let mut found = Found::default();
    let mut formats: HashMap<&'static str, &'static str> = HashMap::new();
    let mut wanted: Vec<(&'static str, &'static str)> = Vec::new();
    let (mut languages, mut servers) = (json!({}), json!({}));
    let main = |names: &'static str| names.split(' ').next().unwrap_or_default();

    let blocks = all.iter().filter(|(key, _)| key.starts_with('['));
    for (key, block) in blocks {
        let Some(block) = block.as_object() else {
            continue;
        };
        let ids: Vec<_> = key.split(['[', ']']).filter(|id| !id.is_empty()).collect();
        for lang in ids.iter().filter_map(|id| {
            language(id)
                .filter(|lang| lang.id == *id || !all.contains_key(&format!("[{}]", lang.id)))
        }) {
            if let Some(names) = block
                .get("editor.defaultFormatter")
                .and_then(|id| packages(id.as_str()?))
            {
                formats.entry(lang.id).or_insert(main(names));
                wanted.extend(names.split(' ').map(|name| (name, "formats")));
            }
            if let Some(indent) = indent(block, all) {
                languages[lang.id]["indent"] = indent;
            }
            for (key, value) in block {
                for (ours, value) in
                    simple(key, value, all, fonts)
                        .into_iter()
                        .flatten()
                        .filter(|(ours, _)| {
                            ["format_on_save", "trim_on_save", "final_newline"].contains(ours)
                        })
                {
                    languages[lang.id][ours] = value;
                }
            }
        }
        let carried = ids.iter().any(|id| {
            language(id)
                .is_some_and(|lang| !languages[lang.id].is_null() || formats.contains_key(lang.id))
        });
        if carried {
            &mut found.kept
        } else {
            &mut found.dropped
        }
        .push(key.clone());
    }

    for (key, value) in all.iter().filter(|(key, _)| !key.starts_with('[')) {
        let mut carried = true;
        match key.as_str() {
            "editor.tabSize" | "editor.insertSpaces" => drop(
                found
                    .ours
                    .insert("indent".into(), indent(all, all).unwrap_or_default()),
            ),
            "editor.defaultFormatter" => match value.as_str().and_then(packages) {
                Some(names) => {
                    let name = main(names);
                    let covered = tools::named(name)
                        .or(tools::named("prettier"))
                        .map(|tool| tool.languages)
                        .unwrap_or_default();
                    for lang in covered {
                        formats.entry(lang).or_insert(name);
                    }
                    wanted.extend(names.split(' ').map(|name| (name, "formats")));
                }
                None => carried = false,
            },
            "workbench.colorTheme" => {
                let detect = all
                    .get("window.autoDetectColorScheme")
                    .is_some_and(|on| *on == true);
                let dark = all
                    .get("workbench.preferredDarkColorTheme")
                    .filter(|_| detect);
                found.theme = dark.unwrap_or(value).as_str().map(str::to_string);
            }
            "workbench.preferredDarkColorTheme"
                if all
                    .get("window.autoDetectColorScheme")
                    .is_some_and(|on| *on == true) =>
            {
                found.theme = value.as_str().map(str::to_string);
            }
            name => match simple(name, value, all, fonts) {
                Some(pairs) => pairs
                    .into_iter()
                    .for_each(|(ours, value)| drop(found.ours.insert(ours.into(), value))),
                None => carried = section(name, value, &mut servers),
            },
        }
        if key.contains('.') {
            let prefix = key.split('.').next().unwrap_or_default();
            let names = EXTENSIONS
                .iter()
                .find(|(_, prefixes, _)| prefixes.split(' ').any(|one| one == prefix));
            let off = ["enable", "enabled"].iter().any(|end| {
                all.get(&format!("{prefix}.{end}"))
                    .is_some_and(|on| *on == false)
            });
            let asked = prefix != "deno" || all.get("deno.enable").is_some_and(|on| *on == true);
            if let Some((.., names)) = names.filter(|_| !off && asked) {
                wanted.extend(names.split(' ').map(|name| (name, "settings")));
            }
            if carried {
                &mut found.kept
            } else {
                &mut found.dropped
            }
            .push(key.clone());
        }
    }

    for names in extensions.iter().filter_map(|id| packages(id)) {
        wanted.extend(names.split(' ').map(|name| (name, "extensions")));
    }
    let mut seen: Vec<&str> = Vec::new();
    for (name, why) in &wanted {
        if seen.contains(name) {
            continue;
        }
        seen.push(name);
        let tool = tools::named(name);
        if let Some(tool) = tool.filter(|tool| !tool.lint && tool.languages.len() == 1) {
            formats.entry(tool.languages[0]).or_insert(tool.name);
        }
        let mut formatted: Vec<_> = formats
            .iter()
            .filter(|(_, by)| *by == name)
            .filter_map(|(id, _)| Some(language(id)?.name))
            .collect();
        formatted.sort();
        let reason = match (tool, *why) {
            (Some(tool), _) if tool.lint => "Checks PHP when you open or save a file".into(),
            _ if !formatted.is_empty() => format!("Formats {}", formatted.join(", ")),
            (_, "settings") => "Named in your settings".into(),
            _ => "You have its extension".to_string(),
        };
        found
            .wants
            .push((name.to_string(), reason, *why != "extensions"));
    }
    let mut chosen = json!({});
    for (lang, name) in &formats {
        let list = chosen[*name].as_array().cloned().unwrap_or_default();
        chosen[*name] = json!(list.into_iter().chain([json!(lang)]).collect::<Vec<_>>());
    }
    for tool in seen
        .iter()
        .filter_map(|name| tools::named(name))
        .filter(|tool| tool.lint)
    {
        chosen[tool.name] = json!(tool.languages);
    }
    for (key, value) in [
        ("languages", languages),
        ("server_settings", servers),
        ("tools", chosen),
    ] {
        if value.as_object().is_some_and(|all| !all.is_empty()) {
            found.ours.insert(key.into(), value);
        }
    }
    found.kept.sort();
    found.dropped.sort();
    found
}

fn title(name: &str) -> String {
    let known = SERVERS
        .iter()
        .find(|def| def.registry == name)
        .map(|def| def.name);
    known
        .or(tools::named(name).map(|tool| tool.title))
        .unwrap_or(name)
        .to_string()
}

fn is_installed(name: &str) -> bool {
    store::command_of(name).is_some()
        || SERVERS
            .iter()
            .any(|def| def.registry == name && def.is_installed())
        || tools::named(name).is_some_and(|tool| tool.is_ready(None))
}

fn install(name: &str) -> Result<String, String> {
    if is_installed(name) {
        return Ok("It was already here".into());
    }
    if name.starts_with("php") && tools::named(name).is_some() && on_path("php").is_none() {
        return Err("It needs PHP on this computer".into());
    }
    store::install_named(name).map(|_| "Installed".into())
}

#[derive(Clone, Debug)]
pub struct Origin {
    pub label: SharedString,
    pub source: Source,
    file: Option<PathBuf>,
    keys: Option<PathBuf>,
    extensions: PathBuf,
}

impl Origin {
    pub fn brings(&self) -> &'static str {
        match self.source {
            Source::Code => "Settings, theme, shortcuts, formatters and language servers",
            Source::Zed => "Settings, theme, shortcuts and language servers",
            Source::JetBrains => {
                "Keyboard shortcuts from IntelliJ IDEA, PyCharm, Rider or any other of its IDEs"
            }
        }
    }

    fn base(&self) -> &'static str {
        match self.source {
            Source::Code => "VS Code",
            Source::Zed => "Zed",
            Source::JetBrains => "JetBrains",
        }
    }
}

fn jetbrains(config: &Path) -> Option<Origin> {
    let folders = [config.join("JetBrains"), config.join("Google")]
        .into_iter()
        .filter_map(|folder| std::fs::read_dir(folder).ok())
        .flatten()
        .flatten();
    let mut products: Vec<_> = folders
        .map(|entry| entry.path())
        .filter(|path| path.join("options").is_dir())
        .collect();
    products.sort_by_key(|path| {
        std::cmp::Reverse(
            std::fs::metadata(path.join("options"))
                .and_then(|meta| meta.modified())
                .ok(),
        )
    });
    let own = products.iter().find_map(|product| {
        let chosen = [
            "options/keymap.xml",
            "options/linux/keymap.xml",
            "options/mac/keymap.xml",
        ]
        .iter()
        .find_map(|file| std::fs::read_to_string(product.join(file)).ok())?;
        let active = format!(
            "name=\"{}\"",
            chosen
                .split("active_keymap name=\"")
                .nth(1)?
                .split('"')
                .next()?
        );
        std::fs::read_dir(product.join("keymaps"))
            .ok()?
            .flatten()
            .map(|entry| entry.path())
            .find(|path| std::fs::read_to_string(path).is_ok_and(|text| text.contains(&active)))
    });
    (!products.is_empty()).then(|| Origin {
        label: "JetBrains".into(),
        source: Source::JetBrains,
        file: None,
        keys: own,
        extensions: PathBuf::new(),
    })
}

pub fn origins() -> Vec<Origin> {
    let home = crate::os::home();
    let dots =
        std::env::var_os("XDG_CONFIG_HOME").map_or_else(|| home.join(".config"), PathBuf::from);
    let config = match std::env::consts::OS {
        "macos" => home.join("Library/Application Support"),
        "windows" => PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()),
        _ => dots.clone(),
    };
    let there = |path: PathBuf| Some(path).filter(|path| path.is_file());
    let zed = dots.join("zed");
    EDITORS
        .iter()
        .map(|(label, folder, dot)| {
            let user = config.join(folder).join("User");
            Origin {
                label: (*label).into(),
                source: Source::Code,
                file: there(user.join("settings.json")),
                keys: there(user.join("keybindings.json")),
                extensions: home.join(dot).join("extensions"),
            }
        })
        .chain([Origin {
            label: "Zed".into(),
            source: Source::Zed,
            file: there(zed.join("settings.json")),
            keys: there(zed.join("keymap.json")),
            extensions: PathBuf::new(),
        }])
        .filter(|origin| origin.file.is_some() || origin.keys.is_some())
        .chain(jetbrains(&config))
        .collect()
}

fn from_zed(zed: &Value) -> (Value, Value) {
    let mut out = json!({});
    let mut servers = json!({});
    let state = |value: &Value| {
        value
            .as_bool()
            .or_else(|| value.as_str().map(|text| text != "off" && text != "never"))
    };
    let mut put = |key: &str, value: Value| {
        if !value.is_null() {
            out[key] = value;
        }
    };
    let theme = &zed["theme"];
    let tone = if theme["mode"] == "light" {
        "light"
    } else {
        "dark"
    };
    put(
        "workbench.colorTheme",
        theme
            .as_str()
            .map_or_else(|| theme[tone].clone(), |name| json!(name)),
    );
    for (from, to) in [
        ("buffer_font_size", "editor.fontSize"),
        ("buffer_font_family", "editor.fontFamily"),
        ("relative_line_numbers", ""),
        ("show_completions_on_input", "editor.quickSuggestions"),
        ("hover_popover_enabled", "editor.hover.enabled"),
        (
            "remove_trailing_whitespace_on_save",
            "files.trimTrailingWhitespace",
        ),
        ("ensure_final_newline_on_save", "files.insertFinalNewline"),
        ("use_autoclose", "editor.autoClosingBrackets"),
        ("disable_ai", "chat.disableAIFeatures"),
        ("file_scan_exclusions", ""),
        ("cursor_blink", ""),
    ] {
        if !to.is_empty() {
            put(to, zed[from].clone());
        }
    }
    put(
        "editor.lineNumbers",
        state(&zed["relative_line_numbers"])
            .filter(|on| *on)
            .map_or(Value::Null, |_| json!("relative")),
    );
    put(
        "editor.cursorBlinking",
        if zed["cursor_blink"] == false {
            json!("solid")
        } else {
            Value::Null
        },
    );
    put(
        "editor.minimap.enabled",
        json!(state(&zed["minimap"]["show"])),
    );
    put(
        "git.blame.editorDecoration.enabled",
        zed["git"]["inline_blame"]["enabled"].clone(),
    );
    put(
        "workbench.sideBar.location",
        zed["project_panel"]["dock"].clone(),
    );
    put(
        "scm.defaultViewMode",
        if zed["git_panel"]["tree_view"] == true {
            json!("tree")
        } else {
            Value::Null
        },
    );
    put(
        "terminal.integrated.fontFamily",
        zed["terminal"]["font_family"].clone(),
    );
    put(
        "terminal.integrated.copyOnSelection",
        zed["terminal"]["copy_on_select"].clone(),
    );
    put(
        "terminal.integrated.scrollback",
        zed["terminal"]["max_scroll_history_lines"].clone(),
    );
    put(
        "files.autoSave",
        match &zed["autosave"] {
            Value::String(text) => json!(
                text.replace("on_focus_change", "onFocusChange")
                    .replace("on_window_change", "onWindowChange")
            ),
            Value::Object(_) => json!("afterDelay"),
            _ => Value::Null,
        },
    );
    let local = |block: &Value| {
        let mut own = json!({});
        for (key, value) in [
            ("editor.tabSize", block["tab_size"].clone()),
            (
                "editor.insertSpaces",
                block["hard_tabs"]
                    .as_bool()
                    .map_or(Value::Null, |tabs| json!(!tabs)),
            ),
            (
                "editor.formatOnSave",
                json!(state(&block["format_on_save"])),
            ),
        ] {
            if !value.is_null() {
                own[key] = value;
            }
        }
        let formatter = block["formatter"].to_string();
        if formatter.contains("prettier") || block["prettier"]["allowed"] == true {
            own["editor.defaultFormatter"] = json!("esbenp.prettier-vscode");
        }
        own
    };
    for (key, value) in local(zed).as_object().into_iter().flatten() {
        put(key, value.clone());
    }
    let mut used: HashMap<String, Vec<&'static str>> = HashMap::new();
    for (name, block) in zed["languages"].as_object().into_iter().flatten() {
        let wanted = match name.as_str() {
            "TSX" => "typescriptreact",
            "Shell Script" => "shellscript",
            other => other,
        };
        let Some(lang) =
            Lang::all().find(|lang| lang.name.eq_ignore_ascii_case(wanted) || lang.id == wanted)
        else {
            continue;
        };
        let own = local(block);
        if own.as_object().is_some_and(|own| !own.is_empty()) {
            put(&format!("[{}]", lang.id), own);
        }
        for server in block["language_servers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            used.entry(server.to_string()).or_default().push(lang.id);
        }
    }
    for (name, block) in zed["lsp"].as_object().into_iter().flatten() {
        let options = &block["initialization_options"];
        let program = block["binary"]["path"]
            .as_str()
            .map(str::to_string)
            .or_else(|| {
                [name.clone(), format!("{name}-server")]
                    .iter()
                    .find_map(|name| Some(on_path(name)?.to_string_lossy().into_owned()))
            });
        let known = SERVERS.iter().any(|def| def.registry == name);
        match (program, used.get(name)) {
            (Some(program), Some(languages)) if !known => {
                let command: Vec<_> = std::iter::once(program)
                    .chain(
                        crate::language::lsp::strings(&block["binary"]["arguments"])
                            .unwrap_or_default(),
                    )
                    .collect();
                servers[name] =
                    json!({ "command": command, "languages": languages, "options": options });
            }
            _ => {
                for (key, value) in options.as_object().into_iter().flatten() {
                    put(&format!("{name}.{key}"), value.clone());
                }
            }
        }
        for (section, value) in block["settings"].as_object().into_iter().flatten() {
            for (key, value) in value.as_object().into_iter().flatten() {
                put(&format!("{section}.{key}"), value.clone());
            }
        }
    }
    (out, servers)
}

fn installed_extensions(folder: &Path) -> Vec<String> {
    let listed: Option<Value> = std::fs::read_to_string(folder.join("extensions.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok());
    let mut out: Vec<String> = listed
        .iter()
        .flat_map(|all| all.as_array())
        .flatten()
        .filter_map(|one| Some(one["identifier"]["id"].as_str()?.to_lowercase()))
        .collect();
    out.sort();
    out.dedup();
    out
}

#[derive(Clone)]
enum Work {
    Settings,
    Theme(String, Option<PathBuf>),
    Project(PathBuf, Map<String, Value>, Option<String>),
    Install(String),
    Keys(&'static str, Vec<Value>),
}

#[derive(Clone, PartialEq)]
enum State {
    Waiting,
    Working,
    Done(SharedString),
    Failed(SharedString),
}

struct Step {
    work: Work,
    title: SharedString,
    detail: SharedString,
    on: bool,
    state: State,
}

impl Step {
    fn new(work: Work, title: impl Into<SharedString>, detail: impl Into<SharedString>) -> Self {
        Self {
            work,
            title: title.into(),
            detail: detail.into(),
            on: true,
            state: State::Waiting,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    Review,
    Working,
    Done,
}

pub struct ImportView {
    lsp: Option<Entity<Lsp>>,
    root: Option<PathBuf>,
    origins: Vec<Origin>,
    origin: usize,
    issue: Option<SharedString>,
    found: Found,
    steps: Vec<Step>,
    details: bool,
    stage: Stage,
    before: Option<Value>,
    pub embedded: bool,
    scroll: ScrollHandle,
    focus: FocusHandle,
}

impl Focusable for ImportView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ImportView {
    pub fn new(lsp: Option<Entity<Lsp>>, root: Option<PathBuf>, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            lsp,
            root,
            origins: origins(),
            origin: 0,
            issue: None,
            found: Found::default(),
            steps: Vec::new(),
            details: false,
            stage: Stage::Review,
            before: None,
            embedded: false,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
        };
        this.read(cx);
        this
    }

    pub fn pick(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.origin = ix;
        self.steps.clear();
        self.read(cx);
    }

    pub fn progress(&self) -> (usize, usize) {
        let chosen = self.steps.iter().filter(|step| step.on);
        (
            chosen
                .clone()
                .filter(|step| matches!(step.state, State::Done(_) | State::Failed(_)))
                .count(),
            chosen.count(),
        )
    }

    pub fn is_started(&self) -> bool {
        self.stage != Stage::Review
    }

    pub fn base(&self) -> Option<&'static str> {
        self.steps.iter().find_map(|step| match &step.work {
            Work::Keys(base, _) if step.on => Some(*base),
            _ => None,
        })
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        let Some(origin) = self.origins.get(self.origin).cloned() else {
            return;
        };
        let text = origin
            .file
            .as_ref()
            .map(std::fs::read_to_string)
            .unwrap_or(Ok("{}".into()));
        let source = text
            .map_err(|error| error.to_string())
            .and_then(|text| settings::parse(&text).map_err(|error| error.to_string()));
        self.issue = source.as_ref().err().map(|error| {
            format!(
                "{}: {error}",
                origin.file.as_deref().unwrap_or(Path::new("")).display()
            )
            .into()
        });
        let (mut value, folder) = (
            source.unwrap_or_default(),
            Some(origin.extensions.clone()).filter(|folder| folder.is_dir()),
        );
        let mut servers = json!({});
        if origin.source == Source::Zed {
            (value, servers) = from_zed(&value);
        }
        self.plan(&value, folder, origin.source == Source::Code, cx);
        let extra: Vec<_> = servers
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, _)| name.clone())
            .collect();
        if let Some(step) = self
            .steps
            .iter_mut()
            .find(|step| !extra.is_empty() && matches!(step.work, Work::Settings))
        {
            step.detail =
                format!("{}, plus your own server {}", step.detail, extra.join(", ")).into();
        }
        for (name, server) in servers.as_object_mut().into_iter().flatten() {
            let options = server["options"].take();
            self.found
                .ours
                .entry("server_settings")
                .or_insert(json!({}))[name] = if options.is_null() {
                json!({})
            } else {
                options
            };
            let own = json!({ "command": server["command"], "languages": server["languages"] });
            self.found.ours.entry("servers").or_insert(json!({}))[name] = own;
        }
        if origin.file.is_none() {
            self.steps
                .retain(|step| !matches!(step.work, Work::Settings));
        }
        let own = origin
            .keys
            .as_ref()
            .and_then(|path| keymaps::read_file(path))
            .map(|(_, found)| found)
            .unwrap_or_default();
        let entries = keymaps::entries(&own, origin.base());
        let mut detail = match entries.len() {
            0 => format!("The ones {} comes with", origin.label),
            count => format!(
                "The ones {} comes with, plus {count} of your changes",
                origin.label
            ),
        };
        if !own.unknown.is_empty() {
            detail.push_str(&format!(
                " ({} for things EditAR does not have)",
                own.unknown.len()
            ));
        }
        let at = self
            .steps
            .iter()
            .take_while(|step| matches!(step.work, Work::Settings | Work::Theme(..)))
            .count();
        self.steps.insert(
            at,
            Step::new(
                Work::Keys(origin.base(), entries),
                "Keyboard shortcuts",
                detail,
            ),
        );
    }

    fn plan(
        &mut self,
        source: &Value,
        extensions: Option<PathBuf>,
        projects: bool,
        cx: &mut Context<Self>,
    ) {
        let fonts = cx.text_system().all_font_names();
        let installed = extensions
            .as_deref()
            .map(installed_extensions)
            .unwrap_or_default();
        let found = convert(source, &installed, &fonts);
        let count = |count: usize, one: &str, many: &str| {
            format!("{count} {}", if count == 1 { one } else { many })
        };
        let summary = format!(
            "{} carried over, {} with no equivalent here",
            count(found.kept.len(), "setting", "settings"),
            found.dropped.len()
        );
        let mut steps = vec![Step::new(Work::Settings, "Settings", summary)];
        if let Some(theme) = &found.theme {
            steps.push(Step::new(
                Work::Theme(theme.clone(), extensions.clone()),
                format!("Theme: {theme}"),
                "From your own copy, or the closest one in the EditAR catalog",
            ));
        }
        let recents = settings::state()["recents"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let mut folders: Vec<PathBuf> = self
            .root
            .iter()
            .cloned()
            .chain(
                recents
                    .iter()
                    .filter_map(|path| path.as_str().map(PathBuf::from)),
            )
            .collect();
        let mut seen = std::collections::HashSet::new();
        folders.retain(|folder| projects && seen.insert(folder.clone()));
        for folder in folders {
            let Some(value) = std::fs::read_to_string(folder.join(".vscode/settings.json"))
                .ok()
                .and_then(|text| settings::parse(&text).ok())
            else {
                continue;
            };
            let Found {
                mut ours, theme, ..
            } = convert(&value, &[], &fonts);
            ours.retain(|key, _| {
                !HELD_GLOBALLY.contains(&key.as_str()) && !settings::LAYOUT.contains(&key.as_str())
            });
            if ours.is_empty() && theme.is_none() {
                continue;
            }
            let name = folder
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let detail = match &theme {
                Some(theme) => format!(
                    "Only in this project: {}, theme {theme}",
                    count(ours.len(), "setting", "settings")
                ),
                None => format!(
                    "Only in this project: {}",
                    count(ours.len(), "setting", "settings")
                ),
            };
            steps.push(Step::new(
                Work::Project(folder, ours, theme),
                format!("Project: {name}"),
                detail,
            ));
        }
        for (name, reason, asked) in &found.wants {
            let mut step = Step::new(Work::Install(name.clone()), title(name), reason.clone());
            if is_installed(name) {
                step.state = State::Done("Already installed".into());
            }
            step.on = *asked;
            steps.push(step);
        }
        self.found = found;
        self.steps = steps;
        self.stage = Stage::Review;
        cx.notify();
    }

    pub fn adopt(&mut self, pasted: Value, window: &mut Window, cx: &mut Context<Self>) {
        let extensions = self
            .origins
            .first()
            .map(|origin| origin.extensions.clone())
            .filter(|folder| folder.is_dir());
        let mut kept = pasted.clone();
        if let Some(all) = kept.as_object_mut() {
            all.retain(|key, _| !key.contains('.') && !key.starts_with('['));
        }
        self.origins.clear();
        self.plan(&pasted, None, false, cx);
        for step in &mut self.steps {
            if let Work::Theme(_, folder) = &mut step.work {
                *folder = extensions.clone();
            }
        }
        for (key, value) in kept.as_object().into_iter().flatten() {
            self.found.ours.entry(key).or_insert(value.clone());
        }
        self.start(window, cx);
    }

    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await
                && let Some(file) = paths.into_iter().next()
            {
                this.update(cx, |this, cx| {
                    let label = file
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                    let extensions = this
                        .origins
                        .first()
                        .map(|origin| origin.extensions.clone())
                        .unwrap_or_default();
                    let text = std::fs::read_to_string(&file).unwrap_or_default();
                    let keys = keymaps::read_file(&file).map(|(source, _)| source);
                    let zed = settings::parse(&text).is_ok_and(|value| !is_foreign(&value));
                    let source = keys.unwrap_or(if zed { Source::Zed } else { Source::Code });
                    let (file, keys) = if keys.is_some() {
                        (None, Some(file))
                    } else {
                        (Some(file), None)
                    };
                    this.origins.push(Origin {
                        label: label.into(),
                        source,
                        file,
                        keys,
                        extensions,
                    });
                    this.origin = this.origins.len() - 1;
                    this.read(cx);
                })
                .ok();
            }
        })
        .detach();
    }

    fn write(
        &mut self,
        user: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), SharedString> {
        settings::replace(user, cx).map_err(|error| SharedString::from(error.to_string()))?;
        keymap::refresh(cx);
        act(window, cx, |workspace, _, cx| {
            let changed = [settings::settings_path()].into_iter().collect();
            workspace.reload_editors(Some(&changed), cx);
            workspace.refresh_files(cx);
        });
        Ok(())
    }

    pub fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stage = Stage::Working;
        self.before = Some(settings::user(cx));
        if let Some(tools) = self
            .found
            .ours
            .get_mut("tools")
            .and_then(Value::as_object_mut)
        {
            let refused = |name: &String| {
                self.steps.iter().any(|step| {
                    !step.on
                        && step.state == State::Waiting
                        && matches!(&step.work, Work::Install(own) if own == name)
                })
            };
            tools.retain(|name, _| !refused(name));
        }
        self.scroll.set_offset(gpui::point(px(0.), px(0.)));
        let keys = self.steps.iter_mut().find_map(|step| match &step.work {
            Work::Keys(base, entries) if step.on => {
                step.state = State::Done("In use".into());
                Some((*base, entries.clone()))
            }
            _ => None,
        });
        let settings_at = self
            .steps
            .iter()
            .position(|step| step.on && matches!(step.work, Work::Settings));
        if settings_at.is_some() || keys.is_some() {
            let mut user = settings::user(cx);
            for (key, value) in self.found.ours.iter().filter(|_| settings_at.is_some()) {
                settings::merge(&mut user[key], value);
            }
            if let Some((base, entries)) = keys {
                user["keymap_base"] = json!(base);
                user["keymap"] = json!(entries);
            }
            let outcome = self.write(user, window, cx);
            if let Some(at) = settings_at {
                self.steps[at].state = match outcome {
                    Ok(()) => {
                        State::Done("Saved. The previous ones are in settings.backup.json".into())
                    }
                    Err(error) => State::Failed(error),
                };
            }
        }
        let waiting = |step: &Step| step.on && step.state == State::Waiting;
        let jobs: Vec<(usize, Work)> = self
            .steps
            .iter()
            .enumerate()
            .filter(|(_, step)| waiting(step))
            .map(|(ix, step)| (ix, step.work.clone()))
            .collect();
        let executor = cx.background_executor().clone();
        cx.spawn_in(window, async move |this, cx| {
            let (looks, installs): (Vec<_>, Vec<_>) = jobs.into_iter().partition(|(_, work)| !matches!(work, Work::Install(_)));
            for (ix, work) in looks {
                this.update(cx, |this, cx| this.mark(ix, State::Working, cx)).ok();
                let (name, folder, project) = match work {
                    Work::Theme(name, folder) => (Some(name), folder, None),
                    Work::Project(path, ours, theme) => (theme, this.read_with(cx, |this, _| this.origins.get(this.origin).map(|origin| origin.extensions.clone())).ok().flatten(), Some((path, ours))),
                    _ => continue,
                };
                let theme = executor.spawn(async move { name.map(|name| themes::find(&name, folder.as_deref())) }).await;
                this.update(cx, |this, cx| {
                    let state = this.dress(theme, project, cx);
                    this.mark(ix, state, cx);
                })
                .ok();
            }
            let ready = executor.spawn(async { store::load_registry(false).map(drop) });
            if !installs.is_empty() {
                let _ = ready.await;
            }
            let mut running = futures::stream::iter(installs)
                .map(|(ix, work)| {
                    let (this, executor) = (this.clone(), executor.clone());
                    let mut cx = cx.clone();
                    async move {
                        this.update(&mut cx, |this, cx| this.mark(ix, State::Working, cx)).ok();
                        let Work::Install(name) = work else { return };
                        let outcome = executor.spawn(async move { install(&name) }).await;
                        let state = match outcome {
                            Ok(text) => State::Done(text.into()),
                            Err(error) => State::Failed(error.into()),
                        };
                        this.update(&mut cx, |this, cx| this.mark(ix, state, cx)).ok();
                    }
                })
                .buffer_unordered(3);
            while running.next().await.is_some() {}
            drop(running);
            this.update_in(cx, |this, window, cx| {
                this.stage = Stage::Done;
                let failed = this.steps.iter().filter(|step| matches!(step.state, State::Failed(_))).count();
                if this.embedded {
                    let text = if failed == 0 { "EditAR finished setting up".to_string() } else { format!("{failed} tools could not be installed. Try again in Settings › Language servers.") };
                    act(window, cx, move |workspace, _, cx| workspace.toast(text, failed > 0, cx));
                }
                if let Some(lsp) = &this.lsp {
                    lsp.update(cx, |lsp, cx| lsp.restart(cx));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn dress(
        &mut self,
        theme: Option<Result<themes::Match, String>>,
        project: Option<(PathBuf, Map<String, Value>)>,
        cx: &mut Context<Self>,
    ) -> State {
        let place = project
            .as_ref()
            .map(|(path, _)| path.to_string_lossy().into_owned());
        for (key, value) in project.into_iter().flat_map(|(_, ours)| ours) {
            settings::store(place.as_deref(), &key, Some(value), cx);
        }
        match theme {
            None => State::Done("Saved for this project".into()),
            Some(Err(error)) => State::Failed(error.into()),
            Some(Ok(found)) => {
                if let Some(scheme) = &found.scheme
                    && let Err(error) = themes::save(scheme, cx)
                {
                    return State::Failed(error.into());
                }
                settings::store(
                    place.as_deref(),
                    "theme",
                    Some(json!(found.name.as_ref())),
                    cx,
                );
                State::Done(found.origin)
            }
        }
    }

    fn mark(&mut self, ix: usize, state: State, cx: &mut Context<Self>) {
        if let Some(step) = self.steps.get_mut(ix) {
            step.state = state;
        }
        cx.notify();
    }

    fn undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(before) = self.before.take() {
            if let Err(error) = self.write(before.clone(), window, cx) {
                self.issue = Some(error);
                self.before = Some(before);
                return cx.notify();
            }
            if let Some(lsp) = &self.lsp {
                lsp.update(cx, |lsp, cx| lsp.restart(cx));
            }
            act(window, cx, |workspace, _, cx| {
                workspace.toast("Your previous settings are back", false, cx)
            });
            self.origins = origins();
            self.origin = 0;
            self.steps.clear();
            self.found = Found::default();
            self.stage = Stage::Review;
            self.read(cx);
        }
    }

    fn render_step(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        let step = &self.steps[ix];
        let ready = matches!(&step.state, State::Done(_));
        let mark = match &step.state {
            State::Working => Spinner::new()
                .id(("import-busy", ix))
                .size(IconSize::Small)
                .into_any_element(),
            State::Done(_) => Icon::new(IconName::CheckCircle)
                .size(IconSize::Small)
                .color(Color::Success)
                .into_any_element(),
            State::Failed(_) => Icon::new(IconName::XCircle)
                .size(IconSize::Small)
                .color(Color::Danger)
                .into_any_element(),
            State::Waiting if self.stage == Stage::Review => {
                Checkbox::new(("import-step", ix), step.on)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.steps[ix].on = !this.steps[ix].on;
                        cx.notify();
                    }))
                    .into_any_element()
            }
            State::Waiting => Icon::new(if step.on {
                IconName::Clock
            } else {
                IconName::Minus
            })
            .size(IconSize::Small)
            .color(Color::Placeholder)
            .into_any_element(),
        };
        let result = match &step.state {
            State::Done(text) => Some((text.clone(), Color::Success)),
            State::Failed(text) => Some((text.clone(), Color::Danger)),
            State::Working => Some(("Working…".into(), Color::Muted)),
            State::Waiting if !step.on && self.stage != Stage::Review => {
                Some(("Skipped".into(), Color::Placeholder))
            }
            State::Waiting => None,
        };
        let failed = matches!(&step.state, State::Failed(_));
        h_flex()
            .w_full()
            .min_h(rems_from_px(48.))
            .px_4()
            .py_1p5()
            .gap_3()
            .border_b_1()
            .border_color(colors.border_variant)
            .child(
                h_flex()
                    .flex_none()
                    .size(rems_from_px(20.))
                    .justify_center()
                    .child(mark),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(Label::new(step.title.clone()).medium().truncate())
                    .child(
                        Label::new(step.detail.clone())
                            .size(LabelSize::Small)
                            .color(Color::Muted)
                            .truncate(),
                    )
                    .when(failed, |this| {
                        this.children(result.clone().map(|(text, color)| {
                            Label::new(text).size(LabelSize::Small).color(color)
                        }))
                    }),
            )
            .when(
                matches!(step.work, Work::Settings) && !self.found.kept.is_empty(),
                |this| {
                    this.child(
                        Button::new(
                            "import-details",
                            if self.details {
                                "Hide the list"
                            } else {
                                "See the list"
                            },
                        )
                        .size(ButtonSize::Compact)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.details = !this.details;
                            cx.notify();
                        })),
                    )
                },
            )
            .when(
                !failed
                    && (!matches!(step.work, Work::Settings)
                        || !ready
                        || self.stage != Stage::Review),
                |this| {
                    this.children(result.map(|(text, color)| {
                        div().flex_none().max_w(rems_from_px(320.)).child(
                            Label::new(text)
                                .size(LabelSize::Small)
                                .color(color)
                                .truncate(),
                        )
                    }))
                },
            )
            .into_any_element()
    }

    fn render_details(&self, cx: &App) -> AnyElement {
        let colors = cx.theme().colors;
        let list = |title: String, keys: &[String], color: Color| {
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(Label::new(title).size(LabelSize::Small).semibold())
                .children(keys.iter().map(|key| {
                    Label::new(key.clone())
                        .size(LabelSize::XSmall)
                        .color(color)
                        .mono()
                        .truncate()
                }))
        };
        h_flex()
            .w_full()
            .items_start()
            .gap_6()
            .p_4()
            .bg(colors.surface)
            .border_b_1()
            .border_color(colors.border_variant)
            .child(list(
                format!("Carried over ({})", self.found.kept.len()),
                &self.found.kept,
                Color::Default,
            ))
            .child(list(
                format!("Left out ({})", self.found.dropped.len()),
                &self.found.dropped,
                Color::Placeholder,
            ))
            .into_any_element()
    }

    fn render_group(
        &self,
        title: &'static str,
        pick: impl Fn(&Work) -> bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let listed: Vec<_> = (0..self.steps.len())
            .filter(|ix| pick(&self.steps[*ix].work))
            .collect();
        if listed.is_empty() {
            return None;
        }
        let colors = cx.theme().colors;
        let mut rows = Vec::new();
        for ix in listed {
            rows.push(self.render_step(ix, cx));
            if matches!(self.steps[ix].work, Work::Settings) && self.details {
                rows.push(self.render_details(cx));
            }
        }
        Some(
            v_flex()
                .w_full()
                .gap_2()
                .child(Label::new(title).semibold())
                .child(
                    v_flex()
                        .w_full()
                        .rounded_lg()
                        .overflow_hidden()
                        .border_1()
                        .border_color(colors.border_variant)
                        .children(rows),
                )
                .into_any_element(),
        )
    }
}

impl Render for ImportView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let chosen: Vec<_> = self
            .steps
            .iter()
            .filter(|step| step.on || matches!(step.state, State::Done(_)))
            .collect();
        let total = chosen.len();
        let finished = chosen
            .iter()
            .filter(|step| matches!(step.state, State::Done(_) | State::Failed(_)))
            .count();
        let failed = chosen
            .iter()
            .filter(|step| matches!(step.state, State::Failed(_)))
            .count();
        let stage = self.stage;
        let heading = match stage {
            Stage::Review => "Import your setup",
            Stage::Working => "Adapting your settings…",
            Stage::Done => "Your settings are ready",
        };
        let about = match stage {
            Stage::Review => "Check what will come over. The files of the other editor are only read, never changed.".to_string(),
            Stage::Working => format!("{finished} of {total} done. You can keep working meanwhile."),
            Stage::Done if failed > 0 => format!("Everything else is in place, but {failed} could not be completed."),
            Stage::Done => "Everything is in place.".into(),
        };
        let empty = self.origins.is_empty() && self.steps.is_empty();
        let usable = !self.steps.is_empty() && self.issue.is_none();
        let picker = self.origins.iter().fold(
            SegmentedControl::new("import-origin").size(ButtonSize::Compact),
            |control, origin| control.option(origin.label.clone(), None),
        );
        let header = v_flex()
            .w_full()
            .gap_3()
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .child(Icon::new(IconName::Download).color(Color::Accent))
                    .child(Label::new(heading).size(LabelSize::Title).semibold())
                    .child(div().flex_1())
                    .when(stage == Stage::Review, |this| {
                        this.child(
                            Button::new("import-file", "Choose a file…")
                                .icon(IconName::FileText)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.choose(window, cx)),
                                ),
                        )
                        .child(
                            Button::new("import-start", "Import")
                                .icon(IconName::Check)
                                .style(ButtonStyle::Filled)
                                .disabled(!usable || !self.steps.iter().any(|step| step.on))
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.start(window, cx)),
                                ),
                        )
                    })
                    .when(stage == Stage::Done && self.before.is_some(), |this| {
                        this.child(
                            Button::new("import-undo", "Undo")
                                .icon(IconName::RotateCcw)
                                .tooltip(
                                    "Puts back the settings you had. What was installed stays.",
                                )
                                .on_click(cx.listener(|this, _, window, cx| this.undo(window, cx))),
                        )
                    }),
            )
            .child(Label::new(about).size(LabelSize::Small).color(Color::Muted))
            .when(stage == Stage::Review && self.origins.len() > 1, |this| {
                this.child(
                    h_flex().child(picker.selected(self.origin).on_select(cx.processor(
                        |this, ix: usize, _, cx| {
                            this.origin = ix;
                            this.read(cx);
                        },
                    ))),
                )
            })
            .when(stage != Stage::Review, |this| {
                this.child(
                    ProgressBar::new(finished as f32 / total.max(1) as f32).color(
                        if stage == Stage::Done && failed == 0 {
                            Color::Success
                        } else {
                            Color::Accent
                        },
                    ),
                )
            })
            .children(self.issue.clone().map(|issue| {
                Label::new(issue)
                    .size(LabelSize::Small)
                    .color(Color::Danger)
            }));
        let groups = [
            self.render_group(
                "Settings, theme and shortcuts",
                |work| matches!(work, Work::Settings | Work::Theme(..) | Work::Keys(..)),
                cx,
            ),
            self.render_group("Projects", |work| matches!(work, Work::Project(..)), cx),
            self.render_group(
                "Language servers, linters and formatters",
                |work| matches!(work, Work::Install(_)),
                cx,
            ),
        ];
        let body = v_flex()
            .id("import-scroll")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .items_center()
            .child(
                v_flex()
                    .w_full()
                    .max_w(rems_from_px(860.))
                    .p_6()
                    .gap_6()
                    .when(!self.embedded, |this| this.child(header))
                    .when(empty, |this| this.child(Label::new("No other editor was found on this computer. Choose its settings or shortcuts file: VS Code and Zed use .json, JetBrains exports a keymap .xml.").color(Color::Muted)))
                    .when(usable, |this| this.children(groups.into_iter().flatten())),
            )
            .into_any_element();
        div()
            .track_focus(&self.focus)
            .size_full()
            .bg(colors.editor)
            .child(body.with_scroll("import-bar", self.scroll.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_settings() {
        let text = r#"{
            "editor.formatOnSave": true, /* mine */ "editor.fontSize": 15, "editor.fontFamily": "'Nope', Fira Code, monospace", "workbench.sideBar.location": "right",
            "editor.tabSize": 2, "git.autofetch": true, "workbench.colorTheme": "Omarchy", "intelephense.environment.phpVersion": "8.3",
            "[php]": { "editor.defaultFormatter": "valeryanm.vscode-phpsab", "editor.tabSize": 4 },
            "[javascript][typescript]": { "editor.defaultFormatter": "esbenp.prettier-vscode", "editor.formatOnSave": false },
            "[dockercompose]": { "editor.insertSpaces": true }, "bladeFormatter.format.indentSize": 2, "phpstan.level": "2", "eslint.enable": false,
            "yaml.schemas": { "file:///home/me/.vscode/extensions/x/y.json": ["a"] }, "github.copilot.enable": { "*": true }, "prettier.semi": false,
        }"#;
        let source = settings::parse(text).unwrap();
        assert!(
            is_foreign(&source) && !is_foreign(&json!({ "theme": "x", "servers": { "a.b": 1 } }))
        );
        let found = convert(
            &source,
            &["rust-lang.rust-analyzer".into()],
            &["Fira Code".into()],
        );
        let ours = Value::Object(found.ours);
        assert_eq!(
            (&ours["font_size"], &ours["font_family"], &ours["indent"]),
            (&json!(15.), &json!("Fira Code"), &json!("2 spaces"))
        );
        assert_eq!(
            (
                &ours["sidebar_side"],
                &ours["agent_side"],
                &ours["git_auto_fetch"]
            ),
            (&json!("Right"), &json!("Left"), &json!(5))
        );
        assert_eq!(
            ours["languages"],
            json!({ "php": { "indent": "4 spaces" }, "javascript": { "format_on_save": false }, "typescript": { "format_on_save": false }, "yaml": { "indent": "2 spaces" } })
        );
        assert_eq!(
            (
                &ours["tools"]["phpcbf"],
                &ours["tools"]["blade-formatter"],
                &ours["tools"]["phpstan"]
            ),
            (&json!(["php"]), &json!(["blade"]), &json!(["php"]))
        );
        assert_eq!(ours["tools"]["prettier"].as_array().unwrap().len(), 2);
        assert_eq!(
            ours["server_settings"],
            json!({ "intelephense": { "environment": { "phpVersion": "8.3" } }, "blade-formatter": { "indentSize": 2 }, "phpstan": { "level": "2" }, "prettier": { "semi": false }, "eslint": { "enable": false } })
        );
        assert_eq!(found.theme.as_deref(), Some("Omarchy"));
        assert_eq!(found.dropped, ["github.copilot.enable", "yaml.schemas"]);
        let names: Vec<_> = found.wants.iter().map(|(name, ..)| name.as_str()).collect();
        for name in [
            "intelephense",
            "prettier",
            "phpcbf",
            "phpcs",
            "phpstan",
            "blade-formatter",
            "rust-analyzer",
            "yaml-language-server",
        ] {
            assert!(names.contains(&name), "{name} in {names:?}");
        }
        assert!(!names.contains(&"eslint-lsp"));
    }

    #[cfg(unix)]
    #[test]
    fn reads_zed() {
        let zed = settings::parse(r#"{ "theme": { "mode": "dark", "dark": "Tokyo Night", "light": "One Light" }, "buffer_font_size": 15, "tab_size": 2, "minimap": { "show": "never" },
            "languages": { "PHP": { "tab_size": 4, "language_servers": ["intelephense", "sh"] } }, "lsp": { "sh": { "initialization_options": { "memoryLimit": "3G" } }, "intelephense": { "initialization_options": { "licenceKey": "x" } } }, }"#).unwrap();
        let (code, servers) = from_zed(&zed);
        assert_eq!(
            (
                &code["workbench.colorTheme"],
                &code["editor.tabSize"],
                &code["editor.minimap.enabled"]
            ),
            (&json!("Tokyo Night"), &json!(2), &json!(false))
        );
        assert_eq!(
            (
                &code["[php]"]["editor.tabSize"],
                &code["intelephense.licenceKey"]
            ),
            (&json!(4), &json!("x"))
        );
        assert_eq!(
            (
                &servers["sh"]["languages"],
                &servers["sh"]["options"]["memoryLimit"]
            ),
            (&json!(["php"]), &json!("3G"))
        );
        assert!(is_foreign(&code));
    }

    #[test]
    fn known_names() {
        assert_eq!(packages("DBaeumer.vscode-eslint"), Some("eslint-lsp"));
        assert_eq!(
            convert(
                &json!({ "editor.defaultFormatter": "biomejs.biome" }),
                &[],
                &[]
            )
            .ours["tools"]["biome"]
                .as_array()
                .unwrap()
                .len(),
            13
        );
        assert_eq!(title("pyright"), "Pyright");
    }
}
