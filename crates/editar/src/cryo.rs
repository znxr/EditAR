use std::path::{Path, PathBuf};

use gpui::Context;
use serde_json::Value;
use ui::prelude::*;

use crate::{
    actions::quote, git, language::lsp::on_path, language::store, palette::Item as Entry, settings,
    workspace::Workspace,
};

const LATEST: &str = "https://api.github.com/repos/znxr/cryodb/releases/latest";
const PAGE: &str = "https://github.com/znxr/cryodb/releases/latest";

fn own_copy() -> PathBuf {
    settings::data_dir().join("apps/cryo")
}

pub fn program() -> Option<PathBuf> {
    on_path("cryo").or(Some(own_copy()).filter(|path| path.is_file()))
}

pub fn entries() -> Vec<Entry> {
    if program().is_none() {
        return vec![
            Entry::new(
                IconName::Database,
                "Cryo: Install the database client",
                "Free, for PostgreSQL, MySQL, SQLite, MongoDB, Redis and more",
                install,
            ),
            Entry::new(
                IconName::ExternalLink,
                "Cryo: What is it?",
                "Opens its page",
                |_, _, cx| cx.open_url("https://github.com/znxr/cryodb"),
            ),
        ];
    }
    vec![
        Entry::new(
            IconName::Database,
            "Cryo: Open",
            "Database client",
            |this, _, cx| open(Vec::new(), this, cx),
        ),
        Entry::new(
            IconName::Plug,
            "Cryo: Open a connection…",
            "",
            |this, window, cx| {
                pick_connection("Open in Cryo", this, window, cx, |name, this, _, cx| {
                    open(vec!["open".into(), name], this, cx)
                })
            },
        ),
        Entry::new(
            IconName::Play,
            "Cryo: Run this SQL file or selection…",
            "",
            run_active,
        ),
        Entry::new(
            IconName::Table,
            "Cryo: List the tables of a connection…",
            "",
            |this, window, cx| {
                pick_connection(
                    "List tables of",
                    this,
                    window,
                    cx,
                    |name, this, window, cx| {
                        this.run_in_terminal(
                            Some(format!("{name} tables")),
                            format!("{} tables -c {}", command(), quote(&name)),
                            None,
                            window,
                            cx,
                        )
                    },
                )
            },
        ),
        Entry::new(
            IconName::Terminal,
            "Cryo: Full-screen terminal interface",
            "",
            |this, window, cx| {
                this.run_in_terminal(
                    Some("Cryo".into()),
                    format!("{} tui", command()),
                    None,
                    window,
                    cx,
                )
            },
        ),
    ]
}

fn command() -> String {
    program().map_or("cryo".into(), |path| quote(&path.to_string_lossy()))
}

fn open(args: Vec<String>, this: &mut Workspace, cx: &mut Context<Workspace>) {
    let Some(program) = program() else {
        return;
    };
    let work = git::query(cx, move || {
        crate::os::command(program)
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map(drop)
            .map_err(|error| error.to_string())
    });
    let _ = this;
    cx.spawn(async move |this, cx| {
        if let Err(error) = work.await {
            this.update(cx, |this, cx| {
                this.toast(format!("Cryo: {error}"), true, cx)
            })
            .ok();
        }
    })
    .detach();
}

pub fn open_database(path: &Path, this: &mut Workspace, cx: &mut Context<Workspace>) {
    open(
        vec![
            "open".into(),
            "--file".into(),
            path.to_string_lossy().into_owned(),
        ],
        this,
        cx,
    );
}

fn connections(text: &str) -> Vec<(String, String)> {
    let value: Value = serde_json::from_str(text).unwrap_or_default();
    let list = value
        .as_array()
        .or(value["connections"].as_array())
        .cloned()
        .unwrap_or_default();
    list.iter()
        .filter_map(|item| {
            let name = item["name"].as_str()?.to_string();
            let detail = ["engine", "driver", "host", "database"]
                .iter()
                .filter_map(|key| item[*key].as_str())
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join("  ");
            Some((name, detail))
        })
        .collect()
}

pub fn pick_connection(
    label: &'static str,
    this: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
    then: impl Fn(String, &mut Workspace, &mut Window, &mut Context<Workspace>) + Clone + 'static,
) {
    let Some(program) = program() else {
        install(this, window, cx);
        return;
    };
    let work = git::query(cx, move || {
        crate::os::command(program)
            .args(["connections", "--json"])
            .output()
            .map(|output| connections(&String::from_utf8_lossy(&output.stdout)))
            .unwrap_or_default()
    });
    cx.spawn_in(window, async move |this, cx| {
        let found = work.await;
        this.update_in(cx, |this, window, cx| {
            if found.is_empty() {
                this.toast(
                    "Cryo has no saved connections yet. Add one in Cryo first.",
                    false,
                    cx,
                );
                open(Vec::new(), this, cx);
                return;
            }
            let entries = found.into_iter().map(|(name, detail)| {
                let then = then.clone();
                Entry::new(
                    IconName::Database,
                    name.clone(),
                    detail,
                    move |this, window, cx| then(name.clone(), this, window, cx),
                )
            });
            this.pick(label.into(), entries.collect(), window, cx);
        })
        .ok();
    })
    .detach();
}

pub fn describe(
    table: String,
    this: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    pick_connection(
        "In which connection?",
        this,
        window,
        cx,
        move |name, this, window, cx| {
            let line = format!(
                "{} describe -c {} -- {}",
                command(),
                quote(&name),
                quote(&table)
            );
            this.run_in_terminal(Some(table.clone()), line, None, window, cx);
        },
    );
}

pub fn run_file(
    path: PathBuf,
    this: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    pick_connection(
        "Run on which connection?",
        this,
        window,
        cx,
        move |name, this, window, cx| {
            let file = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            this.run_in_terminal(
                Some(file),
                format!(
                    "{} query -c {} -f {}",
                    command(),
                    quote(&name),
                    quote(&path.to_string_lossy())
                ),
                None,
                window,
                cx,
            );
        },
    );
}

fn run_active(this: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
    let Some(editor) = this.active_editor() else {
        this.toast("Open a SQL file first", false, cx);
        return;
    };
    let (text, path, dirty) = {
        let editor = editor.read(cx);
        (
            editor.selected_text(),
            editor.path.clone(),
            editor.buffer.is_dirty(),
        )
    };
    if let (None, Some(path), false) = (&text, &path, dirty) {
        return run_file(path.clone(), this, window, cx);
    }
    let text = text.unwrap_or_else(|| editor.read(cx).buffer.rope.to_string());
    let file = settings::cache_dir().join("query.sql");
    match std::fs::create_dir_all(settings::cache_dir()).and_then(|_| std::fs::write(&file, text)) {
        Ok(()) => run_file(file, this, window, cx),
        Err(error) => this.toast(error.to_string(), true, cx),
    }
}

fn fetch() -> Result<(), String> {
    let cache = settings::cache_dir();
    std::fs::create_dir_all(&cache).map_err(|error| error.to_string())?;
    let listing = cache.join("cryo-release.json");
    store::download(LATEST, &listing)?;
    let release: Value = std::fs::read_to_string(&listing)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .ok_or("The release could not be read")?;
    let _ = std::fs::remove_file(&listing);
    let asset = release["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|asset| {
            asset["name"]
                .as_str()
                .is_some_and(|name| name.ends_with("-x86_64.AppImage"))
        })
        .ok_or("There is no Linux build in the latest release")?;
    let url = asset["browser_download_url"]
        .as_str()
        .filter(|url| url.starts_with("https://github.com/"))
        .ok_or("The release has no download")?;
    let wanted = asset["digest"]
        .as_str()
        .and_then(|digest| digest.strip_prefix("sha256:"))
        .ok_or("The release has no checksum")?;
    let target = own_copy();
    let part = target.with_extension("part");
    std::fs::create_dir_all(target.parent().unwrap_or(&cache))
        .map_err(|error| error.to_string())?;
    store::download(url, &part)?;
    let found = crate::viewer::toolbox::file_sha256(&part).map_err(|error| error.to_string())?;
    if found != wanted {
        let _ = std::fs::remove_file(&part);
        return Err("The download was damaged, so it was discarded".into());
    }
    store::make_runnable(&part)?;
    std::fs::rename(&part, &target).map_err(|error| error.to_string())
}

pub fn install(this: &mut Workspace, _: &mut Window, cx: &mut Context<Workspace>) {
    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        cx.open_url(PAGE);
        return;
    }
    this.toast("Downloading Cryo…", false, cx);
    let work = git::query(cx, fetch);
    cx.spawn(async move |this, cx| {
        let outcome = work.await;
        this.update(cx, |this, cx| match outcome {
            Ok(()) => {
                this.toast(
                    "Cryo is installed. Find it in the command palette.",
                    false,
                    cx,
                );
                open(Vec::new(), this, cx);
            }
            Err(error) => this.toast(format!("Cryo was not installed: {error}"), true, cx),
        })
        .ok();
    })
    .detach();
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_connections() {
        let found =
            super::connections(r#"[{"name":"shop","engine":"mysql","host":"localhost"},{"id":1}]"#);
        assert_eq!(
            found,
            [("shop".to_string(), "mysql  localhost".to_string())]
        );
    }
}
