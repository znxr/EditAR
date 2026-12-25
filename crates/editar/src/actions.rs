use std::{
    path::{Path, PathBuf},
    rc::Rc,
};

use gpui::ClipboardItem;
use serde_json::{Value, json};
use ui::prelude::*;

use crate::{
    api,
    commands::Custom,
    cryo,
    debug::{Adapter, Launch},
    docker, git,
    git::diff::Side,
    language::lsp::on_path,
    language::packages,
    palette::Item as Entry,
    settings,
    viewer::forms,
    viewer::preview,
    workspace::{Workspace, act},
};

type Run = Rc<dyn Fn(&mut Workspace, &mut Window, &mut Context<Workspace>)>;

#[derive(Clone)]
pub struct FileAction {
    pub group: Option<&'static str>,
    pub label: String,
    pub icon: IconName,
    pub tip: String,
    pub debug: bool,
    run: Run,
}

impl FileAction {
    fn new(
        label: impl Into<String>,
        icon: IconName,
        run: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
    ) -> Self {
        Self {
            group: None,
            label: label.into(),
            icon,
            tip: String::new(),
            debug: false,
            run: Rc::new(run),
        }
    }

    fn within(mut self, group: &'static str) -> Self {
        self.group = Some(group);
        self
    }

    fn debugs(mut self) -> Self {
        self.debug = true;
        self
    }

    pub fn start(&self, window: &mut Window, cx: &mut App) {
        let run = self.run.clone();
        act(window, cx, move |workspace, window, cx| {
            run(workspace, window, cx)
        })
    }

    pub fn runs(&self) -> bool {
        !self.debug
            && matches!(
                self.icon,
                IconName::Play | IconName::CheckCircle | IconName::Send
            )
    }

    pub fn title(&self) -> String {
        if self.tip.is_empty() {
            self.group.map_or(self.label.clone(), |group| {
                format!("{group} {}", self.label)
            })
        } else {
            self.tip.clone()
        }
    }

    pub fn builds(&self) -> bool {
        !self.debug
            && (self.icon == IconName::Hammer
                || ["build", "compile"].contains(&self.label.to_lowercase().as_str()))
    }

    fn usable(&self, folder: &Path) -> bool {
        let program = self.tip.split(' ').next().unwrap_or_default();
        self.tip.is_empty()
            || if program.contains('/') {
                folder.join(program).is_file()
            } else {
                on_path(program).is_some()
            }
    }

    fn item(&self) -> ContextMenuItem {
        let run = self.run.clone();
        ContextMenuItem::new(self.label.clone())
            .icon(self.icon)
            .on_click(move |window, cx| {
                let run = run.clone();
                act(window, cx, move |workspace, window, cx| {
                    run(workspace, window, cx)
                })
            })
    }
}

pub fn assigned(custom: &Custom) -> FileAction {
    let icon = if custom.button == "build" {
        IconName::Hammer
    } else {
        IconName::Play
    };
    let ran = custom.clone();
    let mut action = FileAction::new(custom.name.clone(), icon, move |this, window, cx| {
        this.run_custom(ran.clone(), window, cx)
    });
    action.tip = custom.run.lines().next().unwrap_or_default().into();
    action
}

pub fn quote(text: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "-_./:@%+=,".contains(c);
    if !text.is_empty() && text.chars().all(safe) {
        text.into()
    } else {
        format!(
            "'{}'",
            text.replace('\'', if cfg!(windows) { "''" } else { "'\\''" })
        )
    }
}

fn command(
    label: impl Into<String>,
    icon: IconName,
    command: impl Into<String>,
    cwd: &Path,
) -> FileAction {
    let (command, cwd) = (command.into(), cwd.to_path_buf());
    let tip = command.clone();
    let title = command.clone();
    let mut action = FileAction::new(label, icon, move |this, window, cx| {
        this.run_in_terminal(
            Some(title.clone()),
            command.clone(),
            Some(cwd.clone()),
            window,
            cx,
        )
    });
    action.tip = tip;
    action
}

fn json_file(path: &Path) -> Value {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn package(
    label: impl Into<String>,
    icon: IconName,
    step: &'static str,
    name: &str,
    folder: &Path,
    root: &Path,
    tool: Option<&'static str>,
) -> FileAction {
    let name = if name.is_empty() {
        String::new()
    } else {
        format!(" {}", quote(name))
    };
    if let Some(tool) = tool {
        return command(label, icon, packages::line(tool, step) + &name, folder);
    }
    let (folder, root) = (folder.to_path_buf(), root.to_path_buf());
    FileAction::new(label, icon, move |this, window, cx| {
        let lock = packages::lock(&folder);
        let entries = packages::installed().into_iter().map(|tool| {
            let (name, folder, root) = (name.clone(), folder.clone(), root.clone());
            let detail = if lock == Some(tool) {
                "What its lock file uses"
            } else if lock.is_some() {
                "Adds a lock file of its own"
            } else {
                ""
            };
            Entry::new(IconName::Terminal, tool, detail, move |this, window, cx| {
                packages::choose(&root, tool, cx);
                let command = packages::line(tool, step) + &name;
                this.run_in_terminal(
                    Some(command.clone()),
                    command,
                    Some(folder.clone()),
                    window,
                    cx,
                )
            })
        });
        this.pick(
            "Which one do you use in this project? EditAR remembers it".into(),
            entries.collect(),
            window,
            cx,
        )
    })
}

fn scripts(value: &Value) -> Vec<String> {
    value["scripts"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, _)| name.clone())
        .filter(|name| !name.starts_with("pre-") && !name.starts_with("post-"))
        .collect()
}

fn targets(text: &str) -> Vec<String> {
    text.lines()
        .filter(|line| !line.starts_with(['\t', ' ', '#', '.']))
        .filter_map(|line| {
            line.split_once(':')
                .filter(|(_, rest)| !rest.starts_with('='))
        })
        .map(|(name, _)| name.trim().to_string())
        .filter(|name| !name.is_empty() && !name.contains(['$', '%', ' ', '=']))
        .collect()
}

fn test_command(path: &Path, root: &Path) -> Option<String> {
    let name = path.file_name()?.to_string_lossy();
    let file = quote(&crate::os::slashed(path.strip_prefix(root).unwrap_or(path)));
    if name.ends_with("Test.php")
        || (name.ends_with(".php")
            && path.components().any(|part| part.as_os_str() == "tests")
            && root.join("vendor/bin/pest").is_file())
    {
        let runner = ["vendor/bin/pest", "vendor/bin/phpunit"]
            .into_iter()
            .find(|runner| root.join(runner).is_file())?;
        return Some(format!("{runner} {file}"));
    }
    if [".test.", ".spec."].iter().any(|part| name.contains(part)) {
        let text = std::fs::read_to_string(root.join("package.json")).unwrap_or_default();
        let runner = ["vitest", "jest", "playwright"]
            .into_iter()
            .find(|runner| text.contains(runner))?;
        let local = format!("node_modules/.bin/{runner}");
        let program = if root.join(&local).is_file() {
            local
        } else {
            packages::run_once(runner)
        };
        return Some(format!(
            "{program} {}{file}",
            match runner {
                "vitest" => "run ",
                "playwright" => "test ",
                _ => "",
            }
        ));
    }
    if name.starts_with("test_") && name.ends_with(".py") || name.ends_with("_test.py") {
        return Some(format!(
            "{} -m pytest {file}",
            python(path.parent().unwrap_or(root), root)
        ));
    }
    name.ends_with("_test.go").then(|| {
        format!(
            "go test ./{}",
            path.parent()
                .and_then(|folder| folder.strip_prefix(root).ok())
                .unwrap_or(Path::new(""))
                .display()
        )
    })
}

fn debug(label: &str, launch: Launch) -> FileAction {
    FileAction::new(label, IconName::Bug, move |this, _, cx| {
        this.debug(launch.clone(), cx)
    })
    .debugs()
}

fn compiled(name: &str, folder: &Path, build: &[&str], out: &str) -> FileAction {
    let made = crate::settings::cache_dir()
        .join("debug")
        .join(Path::new(name).file_stem().unwrap_or_default())
        .with_extension(std::env::consts::EXE_EXTENSION);
    let mut build: Vec<String> = build.iter().map(|part| part.to_string()).collect();
    build.push(format!("{out}{}", made.display()));
    let launch = Launch::new(name, Adapter::Native, folder, json!({ "program": made }));
    debug("Debug", launch.built_with(build))
}

fn cargo_debug(run: &str, folder: &Path) -> FileAction {
    let build = run.replacen("cargo run", "cargo build", 1);
    let build = build.split(' ').map(|part| part.trim_matches('\'').into());
    let launch = Launch::new(run, Adapter::Native, folder, json!({}));
    debug("Debug", launch.built_with(build.collect()))
}

pub fn best(actions: &[FileAction]) -> Option<&FileAction> {
    let grouped = |name: &str| actions.iter().find(|one| one.runs() && one.label == name);
    actions
        .iter()
        .find(|one| one.runs() && one.group.is_none())
        .or_else(|| {
            ["dev", "start", "serve", "run"]
                .into_iter()
                .find_map(grouped)
        })
}

pub fn builder(actions: &[FileAction]) -> Option<&FileAction> {
    actions.iter().find(|one| one.builds())
}

const MANIFESTS: [&str; 23] = [
    "composer.json",
    "artisan",
    "package.json",
    "deno.json",
    "cargo.toml",
    "go.mod",
    "manage.py",
    "cmakelists.txt",
    "build.zig",
    "gradlew",
    "pom.xml",
    "pubspec.yaml",
    "mix.exs",
    "package.swift",
    "gemfile",
    "makefile",
    "compose.yaml",
    "compose.yml",
    "docker-compose.yaml",
    "docker-compose.yml",
    "dockerfile",
    "main.odin",
    "game.odin",
];

fn place_actions(place: &Path, root: &Path, cx: &App) -> Vec<FileAction> {
    let mut found: Vec<(usize, PathBuf)> = std::fs::read_dir(place)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            let rank = MANIFESTS
                .iter()
                .position(|manifest| *manifest == name)
                .or([".csproj", ".sln", ".odin"]
                    .iter()
                    .position(|end| name.ends_with(end))
                    .map(|ix| 50 + ix))?;
            Some((rank, entry.path()))
        })
        .collect();
    found.sort();
    found.dedup_by_key(|(rank, _)| *rank);
    let mut seen = std::collections::HashSet::new();
    found
        .iter()
        .flat_map(|(_, path)| for_file(path, root, cx))
        .filter(|one| {
            (one.runs() || one.builds() || one.debug)
                && one.usable(place)
                && seen.insert(if one.tip.is_empty() {
                    one.label.clone()
                } else {
                    one.tip.clone()
                })
        })
        .collect()
}

pub fn project(root: &Path, active: Option<&Path>, cx: &App) -> Vec<(PathBuf, Vec<FileAction>)> {
    let above = active
        .filter(|path| path.starts_with(root))
        .and_then(Path::parent)
        .unwrap_or(root)
        .ancestors()
        .take_while(|place| place.starts_with(root))
        .take(12);
    let with = |place: PathBuf| {
        Some((place_actions(&place, root, cx), place))
            .filter(|(found, _)| !found.is_empty())
            .map(|(found, place)| (place, found))
    };
    let found: Vec<_> = above.map(Path::to_path_buf).filter_map(with).collect();
    if !found.is_empty() {
        return found;
    }
    let mut inside: Vec<PathBuf> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_dir()
                && !path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .starts_with('.')
        })
        .filter(|path| {
            !["node_modules", "vendor", "target", "dist", "build"]
                .iter()
                .any(|name| path.ends_with(name))
        })
        .collect();
    inside.sort();
    inside
        .into_iter()
        .take(30)
        .filter_map(with)
        .take(8)
        .collect()
}

pub fn xdebug(program: &Path) -> Value {
    json!({
        "program": program, "port": 0, "runtimeArgs": ["-dxdebug.start_with_request=yes"],
        "env": { "XDEBUG_MODE": "debug,develop", "XDEBUG_CONFIG": "client_port=${port}" },
    })
}

pub fn python(folder: &Path, root: &Path) -> String {
    let places = folder
        .ancestors()
        .take_while(|place| place.starts_with(root))
        .flat_map(|place| {
            if cfg!(windows) {
                [".venv/Scripts/python.exe", "venv/Scripts/python.exe"]
            } else {
                [".venv/bin/python", "venv/bin/python"]
            }
            .map(|name| place.join(name))
        });
    places.into_iter().find(|path| path.is_file()).map_or(
        if cfg!(windows) { "python" } else { "python3" }.into(),
        |path| quote(&path.to_string_lossy()),
    )
}

fn head(path: &Path) -> String {
    use std::io::Read;
    let mut bytes = Vec::new();
    let _ = std::fs::File::open(path).and_then(|file| file.take(60_000).read_to_end(&mut bytes));
    String::from_utf8_lossy(&bytes).into_owned()
}

fn scripts_for(path: &Path, root: &Path) -> Vec<FileAction> {
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let extension = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    let folder = path.parent().unwrap_or(root);
    let file = quote(&name);
    let run = |label: &str, text: String| command(label, IconName::Play, text, folder);
    let start =
        |adapter, config: Value| debug("Debug", Launch::new(&name, adapter, folder, config));
    let inside = |names: &[&str]| {
        path.strip_prefix(root)
            .unwrap_or(path)
            .components()
            .any(|part| names.iter().any(|name| part.as_os_str() == *name))
    };
    let text = head(path);
    let shebang = text.starts_with("#!");
    let browser = inside(&[
        "resources",
        "public",
        "static",
        "assets",
        "dist",
        "build",
        "node_modules",
        "vendor",
    ]) || name.contains(".config.")
        || name.contains(".test.")
        || name.contains(".spec.")
        || name.ends_with(".d.ts");
    let is_script = shebang
        || !browser
            && ![
                "react",
                "'vue'",
                "\"vue\"",
                "document.",
                "window.",
                "svelte",
            ]
            .iter()
            .any(|sign| text.contains(sign));
    match extension.as_str() {
        "py" if !["__init__.py", "conftest.py"].contains(&name.as_str())
            && !inside(&["migrations"]) =>
        {
            let python = python(folder, root);
            if name == "manage.py" {
                return vec![
                    run("Run the server", format!("{python} manage.py runserver")),
                    run("Migrate", format!("{python} manage.py migrate")),
                ];
            }
            let locust = text
                .lines()
                .any(|line| line.starts_with("from locust") || line.starts_with("import locust"));
            let first = if locust {
                run("Run with Locust", format!("locust -f {file}"))
            } else {
                run("Run", format!("{python} {file}"))
            };
            vec![
                first,
                start(
                    Adapter::Python,
                    json!({ "program": path, "python": [python.trim_matches('\'')] }),
                ),
            ]
        }
        "js" | "mjs" | "cjs" if is_script => vec![
            run("Run with Node", format!("node {file}")),
            start(Adapter::Node, json!({ "program": path })),
        ],
        "ts" | "mts" if is_script => {
            let runner = if on_path("bun").is_some() {
                "bun".into()
            } else if on_path("deno").is_some() && root.join("deno.json").is_file() {
                "deno run".into()
            } else {
                packages::run_once("tsx")
            };
            vec![
                run("Run", format!("{runner} {file}")),
                start(Adapter::Node, json!({ "program": path })),
            ]
        }
        "sh" | "bash" => vec![
            run("Run", format!("bash {file}")),
            command(
                "Run showing each step",
                IconName::Bug,
                format!("bash -x {file}"),
                folder,
            )
            .debugs(),
        ],
        "zsh" | "fish" => vec![run("Run", format!("{extension} {file}"))],
        "php"
            if !name.ends_with(".blade.php")
                && !inside(&[
                    "config",
                    "routes",
                    "database",
                    "lang",
                    "vendor",
                    "bootstrap",
                    "public",
                ])
                && ![
                    "namespace ",
                    "class ",
                    "interface ",
                    "trait ",
                    "enum ",
                    "abstract ",
                    "final ",
                ]
                .iter()
                .any(|word| text.lines().any(|line| line.starts_with(word))) =>
        {
            vec![
                run("Run with PHP", format!("php {file}")),
                start(Adapter::Php, xdebug(path)),
            ]
        }
        "rs" if folder
            .ancestors()
            .any(|place| place.join("Cargo.toml").is_file())
            && text.contains("fn main(") =>
        {
            let stem = path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let what = match folder.file_name().and_then(|name| name.to_str()) {
                Some("examples") => format!("cargo run --example {}", quote(&stem)),
                Some("bin") => format!("cargo run --bin {}", quote(&stem)),
                _ => "cargo run".into(),
            };
            vec![run("Run", what.clone()), cargo_debug(&what, folder)]
        }
        "go" if text.lines().any(|line| line.trim() == "package main")
            && text.contains("func main(") =>
        {
            vec![
                run("Run", "go run .".into()),
                start(Adapter::Go, json!({ "mode": "debug", "program": folder })),
            ]
        }
        "rb" => vec![run("Run", format!("ruby {file}"))],
        "odin" if text.contains("main :: proc") => vec![
            run("Run", "odin run .".into()),
            command("Build", IconName::Hammer, "odin build .", folder),
            compiled(&name, folder, &["odin", "build", ".", "-debug"], "-out:"),
        ],
        "c" | "cpp" | "cc"
            if text.contains("int main(")
                && !["CMakeLists.txt", "Makefile"]
                    .iter()
                    .any(|name| root.join(name).is_file()) =>
        {
            let (compiler, made) = (
                if extension == "c" { "cc" } else { "c++" },
                quote(&path.file_stem().unwrap_or_default().to_string_lossy()),
            );
            vec![
                run("Run", format!("{compiler} {file} -o {made} && ./{made}")),
                command(
                    "Build",
                    IconName::Hammer,
                    format!("{compiler} {file} -o {made}"),
                    folder,
                ),
                compiled(&name, folder, &[compiler, &name, "-g", "-O0"], "-o"),
            ]
        }
        "lua" if !inside(&["nvim", "lua", "plugin"]) => vec![run("Run", format!("lua {file}"))],
        "java" if text.contains("static void main(") => vec![run("Run", format!("java {file}"))],
        _ if shebang && extension.is_empty() && name != "artisan" => {
            vec![run("Run", format!("./{file}"))]
        }
        _ => Vec::new(),
    }
}

pub fn for_file(path: &Path, root: &Path, cx: &App) -> Vec<FileAction> {
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let lower = name.to_lowercase();
    let extension = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    let folder = path.parent().unwrap_or(root);
    let file = quote(&name);
    let owned = path.to_path_buf();
    let mut out: Vec<FileAction> = Vec::new();
    match lower.as_str() {
        "package.json" => {
            let tool = packages::tool(folder, root, cx);
            out.push(package(
                tool.map_or("Install packages".into(), |tool| {
                    format!("Install ({tool})")
                }),
                IconName::Download,
                "install",
                "",
                folder,
                root,
                tool,
            ));
            out.push(package(
                "Update packages",
                IconName::Refresh,
                "update",
                "",
                folder,
                root,
                tool,
            ));
            out.push(package(
                "Look for outdated packages",
                IconName::Clock,
                "outdated",
                "",
                folder,
                root,
                tool,
            ));
            out.extend(packages::installed().into_iter().map(|one| {
                let place = root.to_path_buf();
                let icon = if tool == Some(one) {
                    IconName::Check
                } else {
                    IconName::Layers
                };
                FileAction::new(one, icon, move |_, _, cx| packages::choose(&place, one, cx))
                    .within("Package manager")
            }));
            out.extend(scripts(&json_file(path)).into_iter().map(|name| {
                package(
                    name.clone(),
                    IconName::Play,
                    "run",
                    &name,
                    folder,
                    root,
                    tool,
                )
                .within("Run script")
            }));
        }
        "composer.json" => {
            out.push(command(
                "Install",
                IconName::Download,
                "composer install",
                folder,
            ));
            out.push(command(
                "Update",
                IconName::Refresh,
                "composer update",
                folder,
            ));
            out.push(command(
                "Dump autoload",
                IconName::RotateCcw,
                "composer dump-autoload",
                folder,
            ));
            out.push(command(
                "Look for outdated packages",
                IconName::Clock,
                "composer outdated --direct",
                folder,
            ));
            out.extend(scripts(&json_file(path)).into_iter().map(|name| {
                command(
                    name.clone(),
                    IconName::Play,
                    format!("composer run {}", quote(&name)),
                    folder,
                )
                .within("Run script")
            }));
        }
        "cargo.toml" => {
            let text = std::fs::read_to_string(path).unwrap_or_default();
            let program = folder.join("src/main.rs").is_file()
                || folder.join("src/bin").is_dir()
                || text.contains("[[bin]]")
                || text.contains("[workspace]");
            if program {
                out.push(command("Run", IconName::Play, "cargo run", folder));
            }
            if program {
                out.push(cargo_debug("cargo run", folder));
            }
            for (label, icon, run) in [
                ("Build", IconName::Hammer, "cargo build"),
                ("Test", IconName::CheckCircle, "cargo test"),
                ("Check with Clippy", IconName::Shield, "cargo clippy"),
                ("Update dependencies", IconName::Refresh, "cargo update"),
            ] {
                out.push(command(label, icon, run, folder));
            }
        }
        "go.mod" => {
            if folder.join("main.go").is_file() {
                out.push(command("Run", IconName::Play, "go run .", folder));
                out.push(debug(
                    "Debug",
                    Launch::new(
                        "go run .",
                        Adapter::Go,
                        folder,
                        json!({ "mode": "debug", "program": folder }),
                    ),
                ));
            }
            for (label, icon, run) in [
                ("Tidy", IconName::Wand, "go mod tidy"),
                ("Build", IconName::Hammer, "go build ./..."),
                ("Test", IconName::CheckCircle, "go test ./..."),
            ] {
                out.push(command(label, icon, run, folder));
            }
        }
        "requirements.txt" => out.push(command(
            "Install with pip",
            IconName::Download,
            "python3 -m pip install -r requirements.txt",
            folder,
        )),
        "pyproject.toml" => out.push(command(
            "Install",
            IconName::Download,
            if on_path("uv").is_some() {
                "uv sync"
            } else {
                "python3 -m pip install -e ."
            },
            folder,
        )),
        "makefile" => {
            let text = std::fs::read_to_string(path).unwrap_or_default();
            out.extend(targets(&text).into_iter().take(40).map(|name| {
                command(
                    name.clone(),
                    IconName::Play,
                    format!("make {}", quote(&name)),
                    folder,
                )
                .within("Run target")
            }));
        }
        "deno.json" => out.extend(
            json_file(path)["tasks"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(name, _)| {
                    command(
                        name.clone(),
                        IconName::Play,
                        format!("deno task {}", quote(name)),
                        folder,
                    )
                    .within("Run task")
                }),
        ),
        "cmakelists.txt" => out.push(command(
            "Build",
            IconName::Hammer,
            "cmake -B build && cmake --build build",
            folder,
        )),
        "build.zig" => out.extend([
            command("Run", IconName::Play, "zig build run", folder),
            command("Build", IconName::Hammer, "zig build", folder),
        ]),
        "gradlew" => out.extend([
            command("Run", IconName::Play, "./gradlew run", folder),
            command("Build", IconName::Hammer, "./gradlew build", folder),
        ]),
        "pom.xml" => out.push(command("Build", IconName::Hammer, "mvn package", folder)),
        "pubspec.yaml" => out.push(
            if std::fs::read_to_string(path)
                .unwrap_or_default()
                .contains("sdk: flutter")
            {
                command("Run", IconName::Play, "flutter run", folder)
            } else {
                command("Run", IconName::Play, "dart run", folder)
            },
        ),
        "mix.exs" => out.extend([
            command(
                "Run",
                IconName::Play,
                if folder.join("lib").join("phoenix").exists()
                    || std::fs::read_to_string(path)
                        .unwrap_or_default()
                        .contains(":phoenix")
                {
                    "mix phx.server"
                } else {
                    "mix run"
                },
                folder,
            ),
            command("Build", IconName::Hammer, "mix compile", folder),
        ]),
        "package.swift" => out.extend([
            command("Run", IconName::Play, "swift run", folder),
            command("Build", IconName::Hammer, "swift build", folder),
        ]),
        "gemfile" if folder.join("bin/rails").is_file() => {
            out.push(command("Serve", IconName::Play, "bin/rails server", folder))
        }
        "artisan" => {
            for (label, icon, run) in [
                ("Serve", IconName::Play, "php artisan serve"),
                ("Open Tinker", IconName::Terminal, "php artisan tinker"),
                ("Migrate", IconName::Database, "php artisan migrate"),
                (
                    "Migration status",
                    IconName::List,
                    "php artisan migrate:status",
                ),
                ("List routes", IconName::ListTree, "php artisan route:list"),
                (
                    "Clear caches",
                    IconName::Trash,
                    "php artisan optimize:clear",
                ),
                (
                    "Work the queue",
                    IconName::Workflow,
                    "php artisan queue:work",
                ),
            ] {
                out.push(command(label, icon, run, folder));
            }
        }
        _ => {}
    }
    let is_docker =
        lower == "dockerfile" || lower.starts_with("dockerfile.") || extension == "dockerfile";
    if docker::enabled(cx) && is_docker {
        let tag: String = folder
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        out.push(command(
            "Build the image",
            IconName::Hammer,
            format!("docker build -f {file} -t {tag} ."),
            folder,
        ));
        out.push(command(
            "Build and run",
            IconName::Play,
            format!("docker build -f {file} -t {tag} . && docker run --rm -it {tag}"),
            folder,
        ));
    }
    let is_compose = (lower.starts_with("compose") || lower.starts_with("docker-compose"))
        && (extension == "yml" || extension == "yaml");
    if docker::enabled(cx) && is_compose {
        for (label, icon, run) in [
            ("Up", IconName::Play, "up --detach"),
            ("Rebuild and up", IconName::Hammer, "up --detach --build"),
            ("Follow logs", IconName::List, "logs --follow --tail 200"),
            ("Stop", IconName::Stop, "stop"),
        ] {
            out.push(command(
                label,
                icon,
                format!("docker compose -f {file} {run}"),
                folder,
            ));
        }
    }
    if lower == "devcontainer.json" || lower == ".devcontainer.json" {
        out.push(command(
            "Open the dev container",
            IconName::Terminal,
            docker::dev_command("open"),
            root,
        ));
        out.push(command(
            "Rebuild the dev container",
            IconName::RefreshCcw,
            docker::dev_command("rebuild"),
            root,
        ));
    }
    if lower.starts_with(".env") {
        let others: Vec<String> = std::fs::read_dir(folder)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|other| other.starts_with(".env") && *other != name)
            .collect();
        for other in others {
            let (left, right) = (folder.join(&other), owned.clone());
            out.push(
                FileAction::new(
                    other.clone(),
                    IconName::GitCompare,
                    move |this, window, cx| {
                        this.open_diff(
                            right.clone(),
                            &other,
                            Side::Disk(left.clone()),
                            Side::Disk(right.clone()),
                            window,
                            cx,
                        )
                    },
                )
                .within("Compare with"),
            );
        }
        let example = folder.join(".env.example");
        if lower != ".env.example" && example.is_file() {
            let target = owned.clone();
            out.push(FileAction::new(
                "Find missing keys",
                IconName::Search,
                move |this, _, cx| {
                    let missing = forms::missing_keys(
                        &std::fs::read_to_string(&example).unwrap_or_default(),
                        &std::fs::read_to_string(&target).unwrap_or_default(),
                    );
                    let text = if missing.is_empty() {
                        "Every key of .env.example is here".to_string()
                    } else {
                        format!("Missing: {}", missing.join(", "))
                    };
                    this.toast(text, !missing.is_empty(), cx);
                },
            ));
        }
        let hidden = settings::flag("hide_secrets", cx);
        out.push(FileAction::new(
            if hidden {
                "Show secrets"
            } else {
                "Hide secrets"
            },
            if hidden {
                IconName::Eye
            } else {
                IconName::EyeOff
            },
            |_, _, cx| settings::toggle("hide_secrets", cx),
        ));
    }
    match extension.as_str() {
        "csproj" | "sln" => out.extend([
            command("Run", IconName::Play, "dotnet run", folder),
            command("Build", IconName::Hammer, "dotnet build", folder),
        ]),
        "sql" => {
            let target = owned.clone();
            let label = if cryo::program().is_some() {
                "Run with Cryo…"
            } else {
                "Run with Cryo (install it first)"
            };
            out.push(FileAction::new(
                label,
                IconName::Play,
                move |this, window, cx| cryo::run_file(target.clone(), this, window, cx),
            ));
        }
        "sqlite" | "sqlite3" | "db" | "duckdb" => {
            let target = owned.clone();
            let ready = cryo::program().is_some();
            out.push(FileAction::new(
                if ready {
                    "Open in Cryo"
                } else {
                    "Install Cryo to open it"
                },
                IconName::Database,
                move |this, window, cx| {
                    if ready {
                        cryo::open_database(&target, this, cx)
                    } else {
                        cryo::install(this, window, cx)
                    }
                },
            ));
        }
        "http" | "rest" => {
            let found = api::from_http(&std::fs::read_to_string(path).unwrap_or_default());
            let many = found.len() > 1;
            for (label, request) in found.into_iter().take(40) {
                let action = FileAction::new(
                    if many { label } else { "Send request".into() },
                    IconName::Send,
                    move |this, window, cx| this.send_request(request.clone(), window, cx),
                );
                out.push(if many {
                    action.within("Send request")
                } else {
                    action
                });
            }
        }
        "svg" => {
            let target = owned.clone();
            out.push(FileAction::new(
                "Preview",
                IconName::Eye,
                move |this, window, cx| this.open_view(target.clone(), true, window, cx),
            ));
            if !packages::installed().is_empty() {
                out.push(command(
                    "Optimize with SVGO",
                    IconName::Wand,
                    format!("{} {file}", packages::run_once("svgo")),
                    folder,
                ));
            }
        }
        "md" | "markdown" | "mdx" => {
            let (shown, saved) = (owned.clone(), owned.clone());
            out.push(FileAction::new(
                "Preview",
                IconName::Eye,
                move |this, window, cx| this.open_view(shown.clone(), true, window, cx),
            ));
            out.push(FileAction::new("Export as PDF", IconName::FileText, move |this, _, cx| {
                let path = saved.clone();
                this.toast("Writing the PDF…", false, cx);
                let work = git::query(cx, move || preview::export_pdf(&path));
                cx.spawn(async move |this, cx| {
                    let outcome = work.await;
                    this.update(cx, |this, cx| match outcome {
                        Ok(made) => {
                            let pdf = made.extension().is_some_and(|extension| extension == "pdf");
                            let name = made.file_name().unwrap_or_default().to_string_lossy().into_owned();
                            this.toast(if pdf { format!("{name} is ready") } else { "No Chromium browser found. Print the page that opened to save it as PDF.".into() }, false, cx);
                            if !pdf {
                                cx.open_url(&crate::language::lsp::uri(&made));
                            }
                            this.refresh_files(cx);
                        }
                        Err(error) => this.toast(format!("The PDF was not made: {error}"), true, cx),
                    })
                    .ok();
                })
                .detach();
            }));
        }
        _ => {}
    }
    let test = test_command(path, root);
    if test.is_none() {
        out.extend(scripts_for(path, root));
    } else if extension == "py" {
        let config = json!({ "module": "pytest", "args": [path], "python": [python(folder, root).trim_matches('\'')] });
        out.push(debug(
            "Debug these tests",
            Launch::new("pytest", Adapter::Python, root, config),
        ));
    } else if extension == "go" {
        out.push(debug(
            "Debug these tests",
            Launch::new(
                "go test",
                Adapter::Go,
                folder,
                json!({ "mode": "test", "program": folder }),
            ),
        ));
    }
    if let Some(test) = test {
        out.insert(
            0,
            command("Run these tests", IconName::CheckCircle, test, root),
        );
    }
    out
}

pub fn add_to_menu(menu: ContextMenu, actions: &[FileAction]) -> ContextMenu {
    let mut groups: Vec<&'static str> = Vec::new();
    let mut menu = menu;
    for action in actions {
        match action.group {
            None => menu = menu.item(action.item()),
            Some(group) if !groups.contains(&group) => {
                groups.push(group);
                let inside: Vec<FileAction> = actions
                    .iter()
                    .filter(|action| action.group == Some(group))
                    .cloned()
                    .collect();
                menu = menu.submenu(group, Some(action.icon), move |menu, _, _| {
                    inside
                        .iter()
                        .fold(menu, |menu, action| menu.item(action.item()))
                });
            }
            _ => {}
        }
    }
    if actions.is_empty() {
        menu
    } else {
        menu.separator()
    }
}

pub fn add_plainly(menu: ContextMenu, actions: &[FileAction]) -> ContextMenu {
    let menu = actions.iter().fold(menu, |menu, action| {
        menu.item(if action.tip.is_empty() || action.tip == action.label {
            action.item()
        } else {
            action.item().detail(action.tip.clone())
        })
    });
    menu.separator()
}

pub fn palette_entries(path: &Path, root: &Path, cx: &App) -> Vec<Entry> {
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    for_file(path, root, cx)
        .into_iter()
        .map(|action| {
            let label = action
                .group
                .map_or(format!("{name}: {}", action.label), |group| {
                    format!("{name}: {group} {}", action.label)
                });
            let run = action.run.clone();
            Entry::new(action.icon, label, "This file", move |this, window, cx| {
                run(this, window, cx)
            })
        })
        .collect()
}

fn namespace_for(folder: &Path, root: &Path) -> Option<String> {
    let composer = json_file(&root.join("composer.json"));
    let relative = format!("{}/", crate::os::slashed(folder.strip_prefix(root).ok()?));

    [
        &composer["autoload"]["psr-4"],
        &composer["autoload-dev"]["psr-4"],
    ]
    .into_iter()
    .filter_map(Value::as_object)
    .flatten()
    .find_map(|(space, base)| {
        let base = base.as_str().or(base[0].as_str())?;
        let rest = relative.strip_prefix(base)?;
        Some(
            format!("{space}{}", rest.replace('/', "\\"))
                .trim_end_matches('\\')
                .to_string(),
        )
    })
}

fn create(
    folder: PathBuf,
    label: &'static str,
    window: &mut Window,
    cx: &mut App,
    make: impl Fn(&str) -> (String, String) + 'static,
) {
    act(window, cx, move |workspace, window, cx| {
        workspace.ask(label, "", window, cx, move |name, workspace, window, cx| {
            let (file, text) = make(name.trim());
            let path = folder.join(&file);
            let made = path
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|_| std::fs::File::create_new(&path))
                .and_then(|mut file| std::io::Write::write_all(&mut file, text.as_bytes()));
            match made {
                Ok(()) => {
                    workspace.refresh_files(cx);
                    workspace.open(path, None, window, cx);
                }
                Err(error) => workspace.toast(format!("{file}: {error}"), true, cx),
            }
        });
    });
}

pub fn project_menu(menu: ContextMenu, folder: &Path, root: &Path) -> ContextMenu {
    let mut menu = menu;
    let has = |name: &str| root.join(name).is_file();
    let place = crate::os::slashed(folder.strip_prefix(root).unwrap_or(folder));
    let under = |names: &[&str]| place.split('/').any(|part| names.contains(&part));
    if under(&[
        "vendor",
        "node_modules",
        ".git",
        "storage",
        "dist",
        "build",
        "target",
    ]) {
        return menu;
    }
    if has("composer.json")
        && let Some(space) = namespace_for(folder, root)
    {
        let place = folder.to_path_buf();
        menu = menu.submenu("New PHP", Some(IconName::FileCode), move |menu, _, _| {
            ["Class", "Interface", "Trait", "Enum"]
                .into_iter()
                .fold(menu, |menu, kind| {
                    let (place, space) = (place.clone(), space.clone());
                    menu.entry(kind, None, move |window, cx| {
                        let space = space.clone();
                        create(place.clone(), "Name", window, cx, move |name| {
                            let name = name.trim_end_matches(".php");
                            let word = if kind == "Class" {
                                "class".into()
                            } else {
                                kind.to_lowercase()
                            };
                            (
                                format!("{name}.php"),
                                format!("<?php\n\nnamespace {space};\n\n{word} {name}\n{{\n}}\n"),
                            )
                        })
                    })
                })
        });
    }
    if has("artisan") {
        let base = root.to_path_buf();
        let kinds = [
            ("Model with migration and factory", "model", " -mf"),
            ("Controller", "controller", ""),
            ("Resource controller", "controller", " --resource"),
            ("Migration", "migration", ""),
            ("Form request", "request", ""),
            ("API resource", "resource", ""),
            ("Job", "job", ""),
            ("Event", "event", ""),
            ("Listener", "listener", ""),
            ("Mail", "mail", ""),
            ("Notification", "notification", ""),
            ("Command", "command", ""),
            ("Middleware", "middleware", ""),
            ("Policy", "policy", ""),
            ("Seeder", "seeder", ""),
            ("Factory", "factory", ""),
            ("Test", "test", ""),
            ("Component", "component", ""),
        ];
        let homes = [
            ("model", "app/Models"),
            ("controller", "app/Http/Controllers"),
            ("migration", "database/migrations"),
            ("request", "app/Http/Requests"),
            ("resource", "app/Http/Resources"),
            ("job", "app/Jobs"),
            ("event", "app/Events"),
            ("listener", "app/Listeners"),
            ("mail", "app/Mail"),
            ("notification", "app/Notifications"),
            ("command", "app/Console"),
            ("middleware", "app/Http/Middleware"),
            ("policy", "app/Policies"),
            ("seeder", "database/seeders"),
            ("factory", "database/factories"),
            ("test", "tests"),
            ("component", "app/View"),
        ];
        let fits = |kind: &str| {
            homes.iter().any(|(name, home)| {
                *name == kind
                    && (format!("{place}/").starts_with(&format!("{home}/"))
                        || home.starts_with(&format!("{place}/"))
                        || place.is_empty())
            })
        };
        let kinds: Vec<_> = kinds
            .into_iter()
            .filter(|(_, kind, _)| fits(kind))
            .collect();
        menu = if kinds.is_empty() {
            menu
        } else {
            menu.submenu("Laravel: make", Some(IconName::Wand), move |menu, _, _| {
                kinds
                    .iter()
                    .copied()
                    .fold(menu, |menu, (label, kind, flags)| {
                        let base = base.clone();
                        menu.entry(label, None, move |window, cx| {
                            let base = base.clone();
                            act(window, cx, move |workspace, window, cx| {
                                workspace.ask(
                                    &format!("{label}: name"),
                                    "",
                                    window,
                                    cx,
                                    move |name, workspace, window, cx| {
                                        let run = format!(
                                            "php artisan make:{kind} {}{flags}",
                                            quote(name.trim())
                                        );
                                        workspace.run_in_terminal(
                                            Some(format!("make:{kind}")),
                                            run,
                                            Some(base.clone()),
                                            window,
                                            cx,
                                        )
                                    },
                                )
                            })
                        })
                    })
            })
        };
    }
    let front = under(&[
        "src",
        "js",
        "ts",
        "components",
        "pages",
        "views",
        "client",
        "frontend",
        "web",
        "layouts",
        "screens",
    ]) || under(&["app"]) && !has("artisan");
    let packages = std::fs::read_to_string(root.join("package.json")).unwrap_or_default();
    let uses = |name: &str| packages.contains(&format!("\"{name}\""));
    let typed = has("tsconfig.json");
    let capital = |name: &str| {
        name.chars().next().map_or(String::new(), |c| {
            c.to_uppercase()
                .chain(name.chars().skip(1))
                .collect::<String>()
        })
    };
    if front && uses("react") {
        let place = folder.to_path_buf();
        menu = menu.entry("New React component", Some(IconName::Braces), move |window, cx| {
            create(place.clone(), "Name of the component", window, cx, move |name| {
                let name = capital(name);
                (format!("{name}.{}", if typed { "tsx" } else { "jsx" }), if typed { format!("type {name}Props = {{\n}}\n\nexport function {name}({{}}: {name}Props) {{\n  return <div>{name}</div>\n}}\n") } else { format!("export function {name}() {{\n  return <div>{name}</div>\n}}\n") })
            })
        });
    }
    if front && uses("vue") {
        let place = folder.to_path_buf();
        menu = menu.entry("New Vue component", Some(IconName::Code), move |window, cx| {
            create(place.clone(), "Name of the component", window, cx, move |name| (format!("{}.vue", capital(name)), format!("<script setup{}>\n</script>\n\n<template>\n  <div></div>\n</template>\n", if typed { " lang=\"ts\"" } else { "" })))
        });
    }
    menu
}

pub fn copy(text: String, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(text));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_and_targets() {
        assert_eq!(
            quote("a b'c"),
            if cfg!(windows) {
                "'a b''c'"
            } else {
                "'a b'\\''c'"
            }
        );
        assert_eq!(quote("src/a.rs"), "src/a.rs");
        assert_eq!(quote(""), "''");
        assert_eq!(
            targets("# x\nVAR := 1\nbuild: dep\n\tcc\n.PHONY: all\nall test:\nrun:\n"),
            ["build", "run"]
        );
    }

    #[test]
    fn finds_namespaces() {
        let root = std::env::temp_dir().join(format!("editar-ns-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("composer.json"),
            r#"{"autoload":{"psr-4":{"App\\":"app/"}}}"#,
        )
        .unwrap();
        assert_eq!(
            namespace_for(&root.join("app/Http"), &root).as_deref(),
            Some("App\\Http")
        );
        assert_eq!(
            namespace_for(&root.join("app"), &root).as_deref(),
            Some("App")
        );
        assert_eq!(namespace_for(&root.join("public"), &root), None);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
