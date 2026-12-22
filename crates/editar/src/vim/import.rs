use std::path::{Path, PathBuf};

use gpui::App;
use regex::Regex;
use serde_json::{Value, json};

use super::split_keys;
use crate::{
    settings,
    settings::keymaps::{self, Source},
};

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Found {
    pub name: &'static str,
    pub on: bool,
    pub keys: Vec<Value>,
    pub options: Vec<(&'static str, Value)>,
    pub unknown: usize,
}

impl Found {
    fn option(&mut self, key: &'static str, value: Value) {
        self.options.retain(|(known, _)| *known != key);
        self.options.push((key, value));
    }

    fn map(&mut self, mode: &str, keys: &str, to: Option<String>, about: &str) {
        let Some(to) = to.filter(|to| !to.is_empty() && !to.contains("<Plug>")) else {
            self.unknown += 1;
            return;
        };
        self.keys
            .retain(|one| !(one["mode"] == mode && one["keys"] == keys));
        let mut entry = json!({ "mode": mode, "keys": keys, "to": to });
        if !about.is_empty() {
            entry["about"] = json!(about);
        }
        self.keys.push(entry);
    }
}

fn leader(text: &str) -> Value {
    json!(match text {
        " " | "<space>" | "<Space>" | "\\<Space>" => "space",
        text => text,
    })
}

fn option(found: &mut Found, name: &str, on: bool, value: &str) {
    match name {
        "relativenumber" | "rnu" => {
            found.option("line_numbers", json!(if on { "Relative" } else { "On" }))
        }
        "number" | "nu" if !found.options.iter().any(|(key, _)| *key == "line_numbers") => {
            found.option("line_numbers", json!(if on { "On" } else { "Off" }))
        }
        "clipboard" => found.option(
            "vim_clipboard",
            json!(if value.contains("unnamed") {
                "Always"
            } else {
                "Never"
            }),
        ),
        "ignorecase" | "ic" | "smartcase" | "scs" => found.option("vim_smartcase", json!(on)),
        _ => {}
    }
}

fn read_code(text: &str, installed: bool) -> Option<Found> {
    let value = settings::parse(text).ok()?;
    let mut found = Found {
        name: "VS Code",
        on: installed,
        ..Default::default()
    };
    let keys = |value: &Value| {
        value
            .as_array()
            .map(|all| all.iter().filter_map(Value::as_str).collect::<String>())
    };
    for (name, value) in value.as_object()? {
        match name.as_str() {
            "vim.leader" => found.option("vim_leader", leader(value.as_str().unwrap_or("space"))),
            "vim.useSystemClipboard" => found.option(
                "vim_clipboard",
                json!(if value == true { "Always" } else { "Never" }),
            ),
            "vim.useCtrlKeys" => found.option("vim_ctrl_keys", json!(value == true)),
            "vim.smartcase" | "vim.ignorecase" => {
                found.option("vim_smartcase", json!(value == true))
            }
            "vim.smartRelativeLine" if value == true => {
                found.option("line_numbers", json!("Relative"))
            }
            name if name.starts_with("vim.") && name.contains("KeyBindings") => {
                let mode = if name.contains("insert") {
                    "i"
                } else if name.contains("visual") {
                    "v"
                } else if name.contains("normal") {
                    "n"
                } else {
                    continue;
                };
                for one in value.as_array().into_iter().flatten() {
                    let Some(before) = keys(&one["before"]) else {
                        continue;
                    };
                    let command = one["commands"][0]
                        .as_str()
                        .or(one["commands"][0]["command"].as_str());
                    let to = match command {
                        Some(command) if command.starts_with(':') => Some(format!("{command}<CR>")),
                        Some(command) => keymaps::ours(Source::Code, command).map(str::to_string),
                        None => keys(&one["after"]),
                    };
                    found.map(mode, &before, to, "");
                }
            }
            _ => continue,
        }
        found.on |= name.starts_with("vim.");
    }
    found.on.then_some(found)
}

fn from_zed(keys: &str) -> Option<String> {
    let one = |stroke: &str| {
        if stroke.chars().count() == 1 {
            return Some(stroke.to_string());
        }
        let (held, key) = stroke
            .rsplit_once('-')
            .filter(|(_, key)| !key.is_empty())
            .unwrap_or(("", stroke));
        let key = match key {
            "space" => "Space",
            "escape" => "Esc",
            "enter" => "CR",
            "tab" => "Tab",
            "backspace" => "BS",
            key if key.chars().count() == 1 => key,
            _ => return None,
        };
        match held {
            "" => Some(format!("<{key}>")),
            "shift" if key.len() == 1 => Some(key.to_uppercase()),
            "ctrl" => Some(format!("<C-{key}>")),
            "alt" => Some(format!("<A-{key}>")),
            _ => None,
        }
    };
    keys.split(' ').map(one).collect()
}

fn read_zed(text: &str, keymap: &str) -> Option<Found> {
    let value = settings::parse(text).ok()?;
    let mut found = Found {
        name: "Zed",
        on: value["vim_mode"] == true,
        ..Default::default()
    };
    match value["vim"]["use_system_clipboard"].as_str() {
        Some("always") => found.option("vim_clipboard", json!("Always")),
        Some("never") => found.option("vim_clipboard", json!("Never")),
        Some("on_yank") => found.option("vim_clipboard", json!("Yank")),
        _ => {}
    }
    if value["vim"]["use_smartcase_find"].is_boolean() {
        found.option("vim_smartcase", value["vim"]["use_smartcase_find"].clone());
    }
    if value["relative_line_numbers"] == true
        || value["relative_line_numbers"] == "enabled"
        || value["vim"]["toggle_relative_line_numbers"] == true
    {
        found.option("line_numbers", json!("Relative"));
    }
    for block in settings::parse(keymap)
        .ok()
        .as_ref()
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let place = block["context"].as_str().unwrap_or_default();
        if !place.contains("vim_") && !place.contains("Vim") {
            continue;
        }
        let mode = if place.contains("insert") {
            "i"
        } else if place.contains("visual") {
            "v"
        } else if place.contains("normal") {
            "n"
        } else {
            "nv"
        };
        for (keys, target) in block["bindings"].as_object().into_iter().flatten() {
            let name = target.as_str().or(target[0].as_str()).unwrap_or_default();
            let to = match name {
                "vim::NormalBefore" | "vim::SwitchToNormalMode" => Some("<Esc>".to_string()),
                "workspace::SendKeystrokes" => target[1].as_str().and_then(from_zed),
                name => keymaps::ours(Source::Zed, name).map(str::to_string),
            };
            match from_zed(keys) {
                Some(keys) => found.map(mode, &keys, to, ""),
                None => found.unknown += 1,
            }
        }
    }
    (found.on || !found.keys.is_empty()).then_some(found)
}

fn read_script(text: &str, found: &mut Found, home: &Path, depth: usize) {
    let map = Regex::new(r"^\s*([nvxios]?)(?:nore)?map!?\s+((?:<(?:silent|buffer|nowait|unique|expr|script|special)>\s*)*)(\S+)\s+(.+?)\s*$").expect("valid");
    let lead = Regex::new(r#"^\s*let\s+(?:g:)?mapleader\s*=\s*["'](.+?)["']"#).expect("valid");
    let source = Regex::new(r"^\s*(?:source|so)\s+(\S+)").expect("valid");
    let lua_lead = Regex::new(r#"vim\.g\.mapleader\s*=\s*["'](.+?)["']"#).expect("valid");
    let lua_option = Regex::new(r#"vim\.(?:opt|o|wo|go)\.(\w+)\s*=\s*(true|false|["'][^"']*["'])"#)
        .expect("valid");
    let lua_map = Regex::new(r#"(?:vim\.keymap\.set|nvim_set_keymap|\bmap|\bkeymap|\bkeymap\.set)\(\s*(\{[^}]*\}|"[^"]*"|'[^']*')\s*,\s*(?:"((?:[^"\\]|\\.)*)"|'([^']*)')\s*,\s*(?:"((?:[^"\\]|\\.)*)"|'([^']*)'|(\w[^,\n]*))"#).expect("valid");
    let about = Regex::new(r#"desc\s*=\s*["']([^"']*)["']"#).expect("valid");
    let java = Regex::new(r"<Action>\((\w+(?:\.\w+)*)\)|:action\s+([\w.]+)\s*<CR>").expect("valid");
    for line in text.lines() {
        if line.trim_start().starts_with(['"', '-']) {
            continue;
        }
        if let Some(one) = lead.captures(line).or(lua_lead.captures(line)) {
            found.option("vim_leader", leader(&one[1]));
        } else if let Some(one) = source.captures(line).filter(|_| depth < 2) {
            let path = one[1].replacen('~', &home.to_string_lossy(), 1);
            let path = PathBuf::from(path);
            if path.starts_with(home)
                && let Ok(text) = std::fs::read_to_string(path)
            {
                read_script(&text, found, home, depth + 1);
            }
        } else if let Some(rest) = line.trim_start().strip_prefix("set ") {
            for word in rest
                .split_whitespace()
                .take_while(|word| !word.starts_with('"'))
            {
                let (name, value) = word.split_once(['=', '+', '^']).unwrap_or((word, ""));
                let (name, on) = name
                    .strip_prefix("no")
                    .filter(|rest| *rest != "number")
                    .map_or((name, true), |rest| (rest, false));
                option(found, name.trim_end_matches(['+', '^']), on, value);
            }
        } else if let Some(one) = lua_option.captures(line) {
            option(found, &one[1], &one[2] != "false", &one[2]);
        } else if let Some(one) = map.captures(line) {
            let mode = match &one[1] {
                "" => "nv",
                "x" | "s" => "v",
                "o" => continue,
                mode => mode,
            };
            let to = match java.captures(&one[4]) {
                Some(action) => keymaps::ours(
                    Source::JetBrains,
                    action
                        .get(1)
                        .or(action.get(2))
                        .map_or("", |name| name.as_str()),
                )
                .map(str::to_string),
                None if one[2].contains("expr") => None,
                None => Some(
                    one[4]
                        .split(" \"")
                        .next()
                        .unwrap_or_default()
                        .trim()
                        .to_string(),
                ),
            };
            found.map(mode, &one[3].replace("<leader>", "<Leader>"), to, "");
        } else if let Some(one) = lua_map.captures(line) {
            let mode: String = one[1]
                .chars()
                .filter(|c| "nvxi".contains(*c))
                .map(|c| if c == 'x' { 'v' } else { c })
                .collect();
            let keys = one.get(2).or(one.get(3)).map_or("", |keys| keys.as_str());
            let to = one
                .get(4)
                .or(one.get(5))
                .map(|to| to.as_str().replace("\\\\", "\\"));
            let words = about
                .captures(line)
                .map(|about| about[1].to_string())
                .unwrap_or_default();
            if !mode.is_empty() && !keys.is_empty() {
                found.map(&mode, &keys.replace("<leader>", "<Leader>"), to, &words);
            }
        }
    }
}

pub fn detect() -> Vec<Found> {
    let Some(home) = Some(crate::os::home()) else {
        return Vec::new();
    };
    detect_in(&home)
}

fn detect_in(home: &Path) -> Vec<Found> {
    let config = if home.join("Library/Application Support").is_dir() {
        home.join("Library/Application Support")
    } else if home.join("AppData/Roaming").is_dir() {
        home.join("AppData/Roaming")
    } else {
        home.join(".config")
    };
    let read = |path: PathBuf| std::fs::read_to_string(path).unwrap_or_default();
    let mut out = Vec::new();
    for (folder, extensions) in [
        ("Code", ".vscode"),
        ("Cursor", ".cursor"),
        ("VSCodium", ".vscode-oss"),
    ] {
        let installed = std::fs::read_dir(home.join(extensions).join("extensions"))
            .into_iter()
            .flatten()
            .flatten()
            .any(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("vscodevim.vim-")
            });
        let text = read(config.join(folder).join("User/settings.json"));
        out.extend(
            read_code(if text.is_empty() { "{}" } else { &text }, installed)
                .filter(|_| installed || !text.is_empty()),
        );
    }
    let zed = [home.join(".config/zed"), config.join("Zed")]
        .into_iter()
        .find(|folder| folder.join("settings.json").is_file());
    out.extend(zed.and_then(|folder| {
        read_zed(
            &read(folder.join("settings.json")),
            &read(folder.join("keymap.json")),
        )
    }));
    for (name, files) in [
        ("JetBrains", &[".ideavimrc"][..]),
        (
            "Neovim",
            &[
                ".config/nvim/init.vim",
                ".config/nvim/init.lua",
                ".config/nvim/lua/config/options.lua",
                ".config/nvim/lua/config/keymaps.lua",
            ],
        ),
        ("Vim", &[".vimrc", ".vim/vimrc"]),
    ] {
        let texts: Vec<String> = files
            .iter()
            .map(|file| read(home.join(file)))
            .filter(|text| !text.trim().is_empty())
            .collect();
        if texts.is_empty() {
            continue;
        }
        let mut found = Found {
            name,
            on: true,
            ..Default::default()
        };
        if name == "Neovim" {
            found.option(
                "vim_leader",
                json!(if home.join(".config/nvim/lazyvim.json").is_file() {
                    "space"
                } else {
                    "\\"
                }),
            );
            if home.join(".config/nvim/lazyvim.json").is_file() {
                found.option("line_numbers", json!("Relative"));
                found.option("vim_clipboard", json!("Always"));
            }
        }
        texts
            .iter()
            .for_each(|text| read_script(text, &mut found, home, 0));
        out.push(found);
    }
    out
}

pub fn apply(found: &Found, cx: &mut App) {
    for (key, value) in &found.options {
        settings::set(key, value.clone(), cx);
    }
    let mut all = settings::get("vim_keys", cx)
        .as_array()
        .cloned()
        .unwrap_or_default();
    all.retain(|one| {
        !found.keys.iter().any(|new| {
            new["mode"] == one["mode"]
                && split_keys(new["keys"].as_str().unwrap_or_default())
                    == split_keys(one["keys"].as_str().unwrap_or_default())
        })
    });
    all.extend(found.keys.iter().cloned());
    settings::set("vim_keys", json!(all), cx);
    settings::set("vim", json!(true), cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(found: &Found, keys: &str) -> String {
        found
            .keys
            .iter()
            .find(|one| one["keys"] == keys)
            .and_then(|one| one["to"].as_str())
            .unwrap_or_default()
            .to_string()
    }

    #[test]
    fn reads_other_editors() {
        let code = read_code(r#"{ "vim.leader": "<space>", "vim.useSystemClipboard": true, "vim.insertModeKeyBindings": [{ "before": ["j", "j"], "after": ["<Esc>"] }], "vim.normalModeKeyBindingsNonRecursive": [{ "before": ["<leader>", "w"], "commands": [":w"] }, { "before": ["<leader>", "p"], "commands": ["workbench.action.quickOpen"] }, { "before": ["x"], "commands": ["some.extension"] }] }"#, false).unwrap();
        assert_eq!(
            (
                key(&code, "jj"),
                key(&code, "<leader>w"),
                key(&code, "<leader>p"),
                code.unknown
            ),
            (
                "<Esc>".into(),
                ":w<CR>".into(),
                "workspace::OpenFiles".into(),
                1
            )
        );
        assert!(
            code.options.contains(&("vim_leader", json!("space")))
                && code.options.contains(&("vim_clipboard", json!("Always")))
        );
        assert!(read_code("{}", false).is_none() && read_code("{}", true).is_some());
        let zed = read_zed(r#"{ "vim_mode": true, "relative_line_numbers": true }"#, r#"[{ "context": "Editor && vim_mode == insert", "bindings": { "j k": "vim::NormalBefore" } }, { "context": "VimControl && !menu", "bindings": { "space f": "file_finder::Toggle" } }]"#).unwrap();
        assert_eq!(
            (key(&zed, "jk"), key(&zed, "<Space>f")),
            ("<Esc>".into(), "workspace::OpenFiles".into())
        );
    }

    #[test]
    fn reads_scripts() {
        let home = std::env::temp_dir().join(format!("editar-vimrc-{}", std::process::id()));
        std::fs::create_dir_all(home.join(".config/nvim")).unwrap();
        std::fs::write(home.join(".vimrc"), "\" mine\nlet mapleader = \",\"\nset relativenumber clipboard=unnamedplus\ninoremap jk <Esc>\nnnoremap <silent> <leader>w :w<CR>\nnmap <C-n> <Plug>(x)\n").unwrap();
        std::fs::write(home.join(".ideavimrc"), "source ~/.vimrc\nmap <leader>r <Action>(RenameElement)\nnmap gi :action GotoImplementation<CR>\n").unwrap();
        std::fs::write(home.join(".config/nvim/init.lua"), "vim.g.mapleader = \" \"\nvim.opt.ignorecase = true\nvim.keymap.set(\"n\", \"<leader>q\", \"<cmd>q<CR>\", { desc = \"Quit\" })\nvim.keymap.set({ \"n\", \"v\" }, \"<leader>y\", '\"+y')\nvim.keymap.set(\"n\", \"<leader>z\", function() end)\n").unwrap();
        let found = detect_in(&home);
        std::fs::remove_dir_all(&home).unwrap();
        assert_eq!(
            found.iter().map(|one| one.name).collect::<Vec<_>>(),
            ["JetBrains", "Neovim", "Vim"]
        );
        assert_eq!(
            (
                key(&found[0], "jk"),
                key(&found[0], "<Leader>r"),
                key(&found[0], "gi")
            ),
            (
                "<Esc>".into(),
                "editor::Rename".into(),
                "editor::GoToImplementation".into()
            )
        );
        assert_eq!(
            (
                key(&found[1], "<Leader>q"),
                key(&found[1], "<Leader>y"),
                found[1].unknown
            ),
            ("<cmd>q<CR>".into(), "\"+y".into(), 1)
        );
        assert!(
            found[2].options.contains(&("vim_leader", json!(",")))
                && found[2]
                    .options
                    .contains(&("line_numbers", json!("Relative")))
        );
    }
}
