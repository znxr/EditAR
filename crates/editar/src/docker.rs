use std::{
    collections::HashSet,
    ops::Range,
    path::{Path, PathBuf},
    time::Duration,
};

use gpui::{
    FocusHandle, Focusable, Global, PromptLevel, Subscription, UniformListScrollHandle,
    uniform_list,
};
use serde_json::{Value, json};
use ui::{EmptyState, ListItem, SectionHeader, prelude::*};

use crate::{git, language::lsp::on_path, settings, terminal::Profile, workspace::act};

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Container {
    id: String,
    name: String,
    image: String,
    status: String,
    running: bool,
    ports: Vec<u16>,
    project: String,
    service: String,
    folder: String,
}

#[derive(Clone, PartialEq, Debug)]
struct Image {
    id: String,
    name: String,
    size: String,
    used: bool,
}

#[derive(Default)]
pub struct Docker {
    containers: Vec<Container>,
    images: Vec<Image>,
    volumes: Vec<String>,
    issue: Option<String>,
    loaded: bool,
    busy: HashSet<String>,
}

impl Global for Docker {}

pub fn enabled(cx: &App) -> bool {
    match settings::text("docker", cx).as_str() {
        "On" => true,
        "Off" => false,
        _ => on_path("docker").is_some(),
    }
}

fn run(args: &[&str]) -> Result<String, String> {
    let output = crate::os::command("docker")
        .args(args)
        .output()
        .map_err(|error| format!("docker: {error}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&output.stderr)
            .trim()
            .lines()
            .last()
            .unwrap_or("Docker did not answer")
            .to_string())
    }
}

pub fn names() -> Vec<String> {
    let found = run(&["ps", "--format", "{{.Names}}"]).unwrap_or_default();
    found.lines().map(str::to_string).collect()
}

fn containers(text: &str) -> Vec<Container> {
    let mut out: Vec<Container> = text
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .map(|item| {
            let text = |key: &str| item[key].as_str().unwrap_or_default().to_string();
            let labels = text("Labels");
            let label = |key: &str| {
                let start = format!("com.docker.compose.{key}=");
                labels
                    .split(',')
                    .find_map(|part| part.strip_prefix(&start))
                    .unwrap_or_default()
                    .to_string()
            };
            let mut ports: Vec<u16> = text("Ports")
                .split(", ")
                .filter_map(|port| port.split_once("->")?.0.rsplit(':').next()?.parse().ok())
                .collect();
            ports.sort();
            ports.dedup();
            Container {
                id: text("ID"),
                name: text("Names"),
                image: text("Image"),
                status: text("Status"),
                running: text("State") == "running",
                ports,
                project: label("project"),
                service: label("service"),
                folder: label("project.working_dir"),
            }
        })
        .collect();
    out.sort_by(|a, b| {
        (a.project.is_empty(), &a.project, !a.running, &a.name).cmp(&(
            b.project.is_empty(),
            &b.project,
            !b.running,
            &b.name,
        ))
    });
    out
}

fn images(text: &str) -> Vec<Image> {
    text.lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .map(|item| {
            let text = |key: &str| item[key].as_str().unwrap_or_default().to_string();
            let name = if text("Repository") == "<none>" {
                text("ID")
            } else {
                format!("{}:{}", text("Repository"), text("Tag"))
            };
            Image {
                id: text("ID"),
                name,
                size: text("Size"),
                used: !matches!(text("Containers").as_str(), "0" | "N/A"),
            }
        })
        .collect()
}

pub fn summary(cx: &App) -> Value {
    let Some(docker) = cx.try_global::<Docker>().filter(|docker| docker.loaded) else {
        return json!("Docker has not been read yet. Run the command “Docker” first.");
    };
    json!(docker.containers.iter().map(|one| json!({ "name": one.name, "image": one.image, "status": one.status, "running": one.running, "ports": one.ports, "project": one.project, "service": one.service })).collect::<Vec<_>>())
}

pub fn refresh(cx: &mut App) {
    if !enabled(cx) {
        return;
    }
    let work = git::query(cx, || {
        let listed = run(&["ps", "--all", "--no-trunc", "--format", "{{json .}}"])?;
        let images_text = run(&["images", "--format", "{{json .}}"]).unwrap_or_default();
        let volumes = run(&["volume", "ls", "--quiet"]).unwrap_or_default();
        Ok::<_, String>((
            containers(&listed),
            images(&images_text),
            volumes.lines().map(str::to_string).collect::<Vec<_>>(),
        ))
    });
    cx.spawn(async move |cx| {
        let outcome = work.await;
        cx.update(|cx| {
            let (next, issue) = match outcome {
                Ok(found) => (found, None),
                Err(error) => (Default::default(), Some(error)),
            };
            let docker = cx.default_global::<Docker>();
            let same = docker.loaded
                && docker.issue == issue
                && docker.containers == next.0
                && docker.images == next.1
                && docker.volumes == next.2;
            if !same {
                (docker.containers, docker.images, docker.volumes) = next;
                docker.issue = issue;
                docker.loaded = true;
                cx.refresh_windows();
            }
        })
        .ok();
    })
    .detach();
}

pub fn running_here(root: &Path, cx: &App) -> Vec<String> {
    let Some(docker) = cx.try_global::<Docker>().filter(|_| enabled(cx)) else {
        return Vec::new();
    };
    let mut found: Vec<&Container> = docker
        .containers
        .iter()
        .filter(|container| container.running)
        .collect();
    found.sort_by_key(|container| !belongs(container, root));
    found
        .iter()
        .take(12)
        .map(|container| container.name.clone())
        .collect()
}

fn belongs(container: &Container, root: &Path) -> bool {
    !container.folder.is_empty()
        && (Path::new(&container.folder).starts_with(root) || root.starts_with(&container.folder))
}

pub fn shell_profile(name: &str) -> Profile {
    let shell = "if command -v bash >/dev/null 2>&1; then exec bash; else exec sh; fi";
    Profile {
        name: name.into(),
        program: on_path("docker")
            .unwrap_or("docker".into())
            .to_string_lossy()
            .into_owned(),
        args: ["exec", "-it", name, "sh", "-c", shell]
            .map(str::to_string)
            .to_vec(),
    }
}

pub fn compose_file(root: &Path) -> Option<PathBuf> {
    let names = [
        "compose.yml",
        "compose.yaml",
        "docker-compose.yml",
        "docker-compose.yaml",
    ];
    [
        root.to_path_buf(),
        root.join("docker"),
        root.join(".docker"),
    ]
    .iter()
    .find_map(|folder| {
        names
            .iter()
            .map(|name| folder.join(name))
            .find(|path| path.is_file())
    })
}

pub fn dev_container(root: &Path) -> Option<PathBuf> {
    [
        root.join(".devcontainer/devcontainer.json"),
        root.join(".devcontainer.json"),
    ]
    .into_iter()
    .find(|path| path.is_file())
}

fn dev_cli() -> String {
    if on_path("devcontainer").is_some() {
        "devcontainer".into()
    } else {
        crate::language::packages::run_once("@devcontainers/cli")
    }
}

pub fn dev_command(step: &str) -> String {
    let cli = dev_cli();
    match step {
        "rebuild" => format!("{cli} up --workspace-folder . --remove-existing-container"),
        "shell" => format!("{cli} exec --workspace-folder . bash"),
        _ => format!("{cli} up --workspace-folder . && {cli} exec --workspace-folder . bash"),
    }
}

pub fn create_dev_container(root: &Path) -> Result<PathBuf, String> {
    let has = |name: &str| root.join(name).is_file();
    let image = if has("composer.json") {
        "mcr.microsoft.com/devcontainers/php:8"
    } else if has("Cargo.toml") {
        "mcr.microsoft.com/devcontainers/rust:1"
    } else if has("go.mod") {
        "mcr.microsoft.com/devcontainers/go:1"
    } else if has("pyproject.toml") || has("requirements.txt") {
        "mcr.microsoft.com/devcontainers/python:3"
    } else if has("package.json") {
        "mcr.microsoft.com/devcontainers/typescript-node:22"
    } else {
        "mcr.microsoft.com/devcontainers/base:ubuntu"
    };
    let mut config = serde_json::json!({ "name": root.file_name().unwrap_or_default().to_string_lossy(), "image": image });
    if has("package.json") && !image.contains("node") {
        config["features"] = serde_json::json!({ "ghcr.io/devcontainers/features/node:1": {} });
    }
    let path = root.join(".devcontainer/devcontainer.json");
    settings::write_json(&path, &config).map_err(|error| error.to_string())?;
    Ok(path)
}

#[derive(Clone)]
enum Row {
    Header(&'static str, usize),
    Group(String, String, usize, usize),
    Container(Container, bool),
    Image(Image),
    Volume(String),
}

pub struct DockerPanel {
    root: Option<PathBuf>,
    closed: HashSet<String>,
    pub visible: bool,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    _subscription: Subscription,
}

impl Focusable for DockerPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn terminal(
    name: String,
    command: String,
    cwd: Option<PathBuf>,
    window: &mut Window,
    cx: &mut App,
) {
    act(window, cx, move |workspace, window, cx| {
        workspace.run_in_terminal(Some(name), command, cwd, window, cx)
    });
}

impl DockerPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.default_global::<Docker>();
        Self {
            root: None,
            closed: HashSet::from(["Images".to_string(), "Volumes".into()]),
            visible: false,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            _subscription: cx.observe_global::<Docker>(|_, cx| cx.notify()),
        }
    }

    pub fn set_root(&mut self, root: Option<PathBuf>, cx: &mut Context<Self>) {
        self.root = root;
        refresh(cx);
        cx.notify();
    }

    pub fn show(&mut self, cx: &mut Context<Self>) {
        refresh(cx);
        if std::mem::replace(&mut self.visible, true) {
            return;
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(4)).await;
                let alive = this.update(cx, |this, cx| {
                    if this.visible && cx.active_window().is_some() {
                        refresh(cx);
                    }
                    this.visible
                });
                if !alive.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    fn act(
        &self,
        label: &'static str,
        names: Vec<String>,
        args: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.default_global::<Docker>()
            .busy
            .extend(names.iter().cloned());
        let shown = names.join(", ");
        let work = git::query(cx, move || {
            run(&args
                .iter()
                .map(String::as_str)
                .chain(names.iter().map(String::as_str))
                .collect::<Vec<_>>())
        });
        cx.spawn_in(window, async move |_, cx| {
            let outcome = work.await;
            cx.update(|window, cx| {
                cx.default_global::<Docker>().busy.clear();
                refresh(cx);
                act(window, cx, move |workspace, _, cx| match outcome {
                    Ok(_) => workspace.toast(format!("{shown} {label}"), false, cx),
                    Err(error) => workspace.toast(error, true, cx),
                });
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn confirm(
        &self,
        question: String,
        detail: &'static str,
        label: &'static str,
        names: Vec<String>,
        args: &[&str],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let args = git::args(args);
        let answer = window.prompt(
            PromptLevel::Warning,
            &question,
            Some(detail),
            &["Remove", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await == Ok(0) {
                this.update_in(cx, |this, window, cx| {
                    this.act(label, names, args, window, cx)
                })
                .ok();
            }
        })
        .detach();
    }

    fn rows(&self, cx: &App) -> Vec<Row> {
        let docker = cx.global::<Docker>();
        let root = self.root.as_deref();
        let mut rows = Vec::new();
        let mut groups: Vec<(String, Vec<&Container>)> = Vec::new();
        for container in &docker.containers {
            match groups
                .iter_mut()
                .find(|(name, _)| *name == container.project)
            {
                Some((_, list)) => list.push(container),
                None => groups.push((container.project.clone(), vec![container])),
            }
        }
        groups.sort_by_key(|(_, list)| !root.is_some_and(|root| belongs(list[0], root)));
        if !docker.containers.is_empty() {
            rows.push(Row::Header("Containers", docker.containers.len()));
        }
        for (name, list) in groups
            .iter()
            .filter(|_| !self.closed.contains("Containers"))
        {
            if !name.is_empty() {
                let up = list.iter().filter(|container| container.running).count();
                rows.push(Row::Group(
                    name.clone(),
                    list[0].folder.clone(),
                    up,
                    list.len(),
                ));
                if self.closed.contains(&format!("group-{name}")) {
                    continue;
                }
            }
            rows.extend(
                list.iter()
                    .map(|container| Row::Container((*container).clone(), !name.is_empty())),
            );
        }
        if !docker.images.is_empty() {
            rows.push(Row::Header("Images", docker.images.len()));
            if !self.closed.contains("Images") {
                rows.extend(docker.images.iter().cloned().map(Row::Image));
            }
        }
        if !docker.volumes.is_empty() {
            rows.push(Row::Header("Volumes", docker.volumes.len()));
            if !self.closed.contains("Volumes") {
                rows.extend(docker.volumes.iter().cloned().map(Row::Volume));
            }
        }
        rows
    }

    fn toggle(&mut self, key: String, cx: &mut Context<Self>) {
        if !self.closed.remove(&key) {
            self.closed.insert(key);
        }
        cx.notify();
    }

    fn render_row(&self, ix: usize, row: Row, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        let weak = cx.entity().downgrade();
        let small = |text: String| {
            Label::new(text)
                .size(LabelSize::XSmall)
                .color(Color::Placeholder)
        };
        match row {
            Row::Header(name, count) => {
                let open = !self.closed.contains(name);
                ListItem::new(("docker-header", ix))
                    .toggle(Some(open))
                    .child(
                        Label::new(name)
                            .size(LabelSize::Small)
                            .semibold()
                            .color(Color::Muted),
                    )
                    .end_slot(small(count.to_string()))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(name.into(), cx)))
                    .into_any_element()
            }
            Row::Group(name, folder, up, total) => {
                let key = format!("group-{name}");
                let open = !self.closed.contains(&key);
                let here = self.root.as_deref().is_some_and(|root| {
                    Path::new(&folder).starts_with(root)
                        || (!folder.is_empty() && root.starts_with(&folder))
                });
                let title = name.clone();
                ListItem::new(("docker-group", ix))
                    .toggle(Some(open))
                    .start_slot(
                        Icon::new(IconName::Layers)
                            .size(IconSize::Small)
                            .color(if up > 0 { Color::Success } else { Color::Muted }),
                    )
                    .child(Label::new(title).medium().truncate())
                    .when(here, |this| {
                        this.child(
                            div()
                                .px_1p5()
                                .rounded_md()
                                .bg(colors.accent.opacity(0.14))
                                .child(
                                    Label::new("This project")
                                        .size(LabelSize::XSmall)
                                        .color(Color::Accent),
                                ),
                        )
                    })
                    .end_slot(small(format!("{up}/{total}")))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(key.clone(), cx)))
                    .context_menu(move |menu, _, _| {
                        let step = |menu: ContextMenu,
                                    label: &'static str,
                                    icon: IconName,
                                    command: String| {
                            let (name, folder) = (name.clone(), folder.clone());
                            menu.entry(label, Some(icon), move |window, cx| {
                                terminal(
                                    format!("{name}: {}", label.to_lowercase()),
                                    command.clone(),
                                    Some(PathBuf::from(&folder)).filter(|path| path.is_dir()),
                                    window,
                                    cx,
                                )
                            })
                        };
                        let compose = format!("docker compose -p {}", crate::actions::quote(&name));
                        let menu = menu.header(name.clone());
                        let menu = step(menu, "Start", IconName::Play, format!("{compose} start"));
                        let menu = step(menu, "Stop", IconName::Stop, format!("{compose} stop"));
                        let menu = step(
                            menu,
                            "Restart",
                            IconName::RotateCcw,
                            format!("{compose} restart"),
                        );
                        step(
                            menu,
                            "Follow logs",
                            IconName::List,
                            format!("{compose} logs --follow --tail 200"),
                        )
                    })
                    .into_any_element()
            }
            Row::Container(container, nested) => {
                let busy = cx.global::<Docker>().busy.contains(&container.name);
                let shown = if container.service.is_empty() || !nested {
                    container.name.clone()
                } else {
                    container.service.clone()
                };
                let (menu_of, clicked) = (container.clone(), container.clone());
                let dot = if container.status.contains("unhealthy")
                    || container.status.starts_with("Restarting")
                {
                    colors.warning
                } else if container.running {
                    colors.success
                } else {
                    colors.text_disabled
                };
                ListItem::new(("docker-container", ix))
                    .depth(nested as usize)
                    .start_slot(if busy {
                        Spinner::new()
                            .id(("docker-busy", ix))
                            .size(IconSize::XSmall)
                            .into_any_element()
                    } else {
                        div()
                            .size(rems_from_px(8.))
                            .rounded_full()
                            .bg(dot)
                            .into_any_element()
                    })
                    .child(Label::new(shown).truncate().color(if container.running {
                        Color::Default
                    } else {
                        Color::Muted
                    }))
                    .child(
                        div()
                            .min_w_0()
                            .child(small(container.image.clone()).truncate()),
                    )
                    .end_slot(small(
                        container
                            .ports
                            .first()
                            .map_or(String::new(), |port| format!(":{port}")),
                    ))
                    .on_click(move |event, window, cx| {
                        if event.click_count() > 1 && clicked.running {
                            let profile = shell_profile(&clicked.name);
                            act(window, cx, move |workspace, window, cx| {
                                workspace.open_profile(profile, window, cx)
                            });
                        }
                    })
                    .context_menu(move |menu, _, _| {
                        let name = menu_of.name.clone();
                        let call = |label: &'static str, args: &'static [&'static str]| {
                            let (weak, name) = (weak.clone(), name.clone());
                            move |window: &mut Window, cx: &mut App| {
                                weak.update(cx, |this, cx| {
                                    this.act(label, vec![name.clone()], git::args(args), window, cx)
                                })
                                .ok();
                            }
                        };
                        let menu = menu.header(format!("{} · {}", name, menu_of.status));
                        let menu = if menu_of.running {
                            let (shell, logs) = (name.clone(), name.clone());
                            let menu = menu
                                .entry(
                                    "Open a terminal in it",
                                    Some(IconName::Terminal),
                                    move |window, cx| {
                                        let profile = shell_profile(&shell);
                                        act(window, cx, move |workspace, window, cx| {
                                            workspace.open_profile(profile, window, cx)
                                        });
                                    },
                                )
                                .entry("Follow logs", Some(IconName::List), move |window, cx| {
                                    terminal(
                                        format!("{logs} logs"),
                                        format!(
                                            "docker logs --follow --tail 200 {}",
                                            crate::actions::quote(&logs)
                                        ),
                                        None,
                                        window,
                                        cx,
                                    )
                                });
                            let menu = menu_of.ports.iter().take(4).fold(menu, |menu, port| {
                                let url = format!("http://localhost:{port}");
                                menu.entry(
                                    format!("Open {url}"),
                                    Some(IconName::Globe),
                                    move |_, cx| crate::os::browse(&url, cx),
                                )
                            });
                            menu.separator()
                                .entry(
                                    "Restart",
                                    Some(IconName::RotateCcw),
                                    call("restarted", &["restart"]),
                                )
                                .entry("Stop", Some(IconName::Stop), call("stopped", &["stop"]))
                        } else {
                            let logs = name.clone();
                            menu.entry("Start", Some(IconName::Play), call("started", &["start"]))
                                .entry("Show logs", Some(IconName::List), move |window, cx| {
                                    terminal(
                                        format!("{logs} logs"),
                                        format!(
                                            "docker logs --tail 500 {}",
                                            crate::actions::quote(&logs)
                                        ),
                                        None,
                                        window,
                                        cx,
                                    )
                                })
                        };
                        let (inspected, copied, removed, gone) =
                            (name.clone(), menu_of.id.clone(), name.clone(), weak.clone());
                        menu.separator()
                            .entry("Inspect", Some(IconName::Info), move |window, cx| {
                                let name = inspected.clone();
                                let work = git::query(cx, move || run(&["inspect", &name]));
                                window
                                    .spawn(cx, async move |cx| {
                                        let outcome = work.await;
                                        cx.update(|window, cx| {
                                            act(window, cx, move |workspace, window, cx| {
                                                match outcome {
                                                    Ok(text) => workspace
                                                        .open_scratch(&text, "a.json", window, cx),
                                                    Err(error) => workspace.toast(error, true, cx),
                                                }
                                            })
                                        })
                                        .ok();
                                    })
                                    .detach();
                            })
                            .entry("Copy ID", Some(IconName::Copy), move |_, cx| {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                    copied.clone(),
                                ))
                            })
                            .item(
                                ContextMenuItem::new("Remove…")
                                    .icon(IconName::Trash)
                                    .danger()
                                    .on_click(move |window, cx| {
                                        let name = removed.clone();
                                        gone.update(cx, |this, cx| {
                                            this.confirm(
                                                format!("Remove the container “{name}”?"),
                                                "It is stopped first. Its volumes stay.",
                                                "removed",
                                                vec![name],
                                                &["rm", "--force"],
                                                window,
                                                cx,
                                            )
                                        })
                                        .ok();
                                    }),
                            )
                    })
                    .into_any_element()
            }
            Row::Image(image) => {
                let (name, id, used) = (image.name.clone(), image.id.clone(), image.used);
                ListItem::new(("docker-image", ix))
                    .start_slot(
                        Icon::new(IconName::HardDrive)
                            .size(IconSize::Small)
                            .color(Color::Muted),
                    )
                    .child(
                        Label::new(image.name.clone())
                            .truncate()
                            .color(if image.used {
                                Color::Default
                            } else {
                                Color::Muted
                            }),
                    )
                    .end_slot(small(image.size.clone()))
                    .context_menu(move |menu, _, _| {
                        let (ran, copied, gone, removed) =
                            (name.clone(), name.clone(), weak.clone(), id.clone());
                        let shown = name.clone();
                        menu.header(if used {
                            "Used by a container"
                        } else {
                            "Not used"
                        })
                        .entry(
                            "Run in a terminal",
                            Some(IconName::Play),
                            move |window, cx| {
                                terminal(
                                    ran.clone(),
                                    format!("docker run --rm -it {}", crate::actions::quote(&ran)),
                                    None,
                                    window,
                                    cx,
                                )
                            },
                        )
                        .entry("Copy name", Some(IconName::Copy), move |_, cx| {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(copied.clone()))
                        })
                        .separator()
                        .item(
                            ContextMenuItem::new("Remove…")
                                .icon(IconName::Trash)
                                .danger()
                                .on_click(move |window, cx| {
                                    let id = removed.clone();
                                    gone.update(cx, |this, cx| {
                                        this.confirm(
                                            format!("Remove the image “{shown}”?"),
                                            "Docker keeps it if a container still needs it.",
                                            "removed",
                                            vec![id],
                                            &["rmi"],
                                            window,
                                            cx,
                                        )
                                    })
                                    .ok();
                                }),
                        )
                    })
                    .into_any_element()
            }
            Row::Volume(name) => {
                let shown = name.clone();
                ListItem::new(("docker-volume", ix))
                    .start_slot(
                        Icon::new(IconName::Database)
                            .size(IconSize::Small)
                            .color(Color::Muted),
                    )
                    .child(Label::new(name.clone()).truncate())
                    .context_menu(move |menu, _, _| {
                        let (copied, removed, gone) = (shown.clone(), shown.clone(), weak.clone());
                        menu.entry("Copy name", Some(IconName::Copy), move |_, cx| {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(copied.clone()))
                        })
                        .item(
                            ContextMenuItem::new("Remove…")
                                .icon(IconName::Trash)
                                .danger()
                                .on_click(move |window, cx| {
                                    let name = removed.clone();
                                    gone.update(cx, |this, cx| {
                                        this.confirm(
                                            format!("Remove the volume “{name}”?"),
                                            "Everything stored in it is lost for good.",
                                            "removed",
                                            vec![name],
                                            &["volume", "rm"],
                                            window,
                                            cx,
                                        )
                                    })
                                    .ok();
                                }),
                        )
                    })
                    .into_any_element()
            }
        }
    }

    fn render_project(&self, cx: &mut Context<Self>) -> Option<Div> {
        let root = self.root.clone()?;
        let colors = cx.theme().colors;
        let (compose, dev) = (compose_file(&root), dev_container(&root));
        if compose.is_none() && dev.is_none() && !root.join("Dockerfile").is_file() {
            return None;
        }
        let button = |id: &'static str,
                      label: &'static str,
                      icon: IconName,
                      command: String,
                      cwd: PathBuf| {
            Button::new(id, label)
                .icon(icon)
                .size(ButtonSize::Compact)
                .on_click(move |_, window, cx| {
                    terminal(label.into(), command.clone(), Some(cwd.clone()), window, cx)
                })
        };
        Some(
            v_flex()
                .flex_none()
                .w_full()
                .px_3()
                .pb_2()
                .gap_2()
                .border_b_1()
                .border_color(colors.border_variant)
                .children(compose.map(|path| {
                    let cwd = path.parent().unwrap_or(&root).to_path_buf();
                    h_flex()
                        .w_full()
                        .flex_wrap()
                        .gap_1p5()
                        .child(
                            button(
                                "compose-up",
                                "Up",
                                IconName::Play,
                                "docker compose up --detach".into(),
                                cwd.clone(),
                            )
                            .style(ButtonStyle::Filled),
                        )
                        .child(button(
                            "compose-build",
                            "Rebuild",
                            IconName::Hammer,
                            "docker compose up --detach --build".into(),
                            cwd.clone(),
                        ))
                        .child(button(
                            "compose-logs",
                            "Logs",
                            IconName::List,
                            "docker compose logs --follow --tail 200".into(),
                            cwd.clone(),
                        ))
                        .child(button(
                            "compose-stop",
                            "Stop",
                            IconName::Stop,
                            "docker compose stop".into(),
                            cwd,
                        ))
                }))
                .child(match dev {
                    Some(_) => h_flex()
                        .w_full()
                        .flex_wrap()
                        .gap_1p5()
                        .child(button(
                            "dev-open",
                            "Open dev container",
                            IconName::Terminal,
                            dev_command("open"),
                            root.clone(),
                        ))
                        .child(button(
                            "dev-rebuild",
                            "Rebuild it",
                            IconName::RefreshCcw,
                            dev_command("rebuild"),
                            root.clone(),
                        )),
                    None => h_flex().child(
                        Button::new("dev-create", "Add a dev container")
                            .icon(IconName::Plus)
                            .style(ButtonStyle::Ghost)
                            .size(ButtonSize::Compact)
                            .on_click(move |_, window, cx| {
                                let made = create_dev_container(&root);
                                act(window, cx, move |workspace, window, cx| match made {
                                    Ok(path) => workspace.open(path, None, window, cx),
                                    Err(error) => workspace.toast(error, true, cx),
                                });
                            }),
                    ),
                }),
        )
    }
}

impl Render for DockerPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let docker = cx.global::<Docker>();
        let (loaded, issue) = (docker.loaded, docker.issue.clone());
        let rows = self.rows(cx);
        let count = rows.len();
        let project = self.render_project(cx);
        v_flex()
            .size_full()
            .key_context("DockerPanel")
            .track_focus(&self.focus)
            .child(
                SectionHeader::new("DOCKER").action(
                    IconButton::new("docker-refresh", IconName::Refresh)
                        .size(ButtonSize::Compact)
                        .tooltip("Refresh")
                        .on_click(|_, _, cx| refresh(cx)),
                ),
            )
            .children(project)
            .child(match issue {
                Some(issue) => div()
                    .flex_1()
                    .child(EmptyState::new(
                        IconName::Unplug,
                        "Docker is not answering",
                        issue,
                    ))
                    .into_any_element(),
                None if count == 0 => div()
                    .flex_1()
                    .child(EmptyState::new(
                        IconName::Layers,
                        if loaded {
                            "Nothing here yet"
                        } else {
                            "Asking Docker…"
                        },
                        if loaded {
                            "Containers, images and volumes show up here."
                        } else {
                            ""
                        },
                    ))
                    .into_any_element(),
                None => div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        uniform_list(
                            "docker-rows",
                            count,
                            cx.processor(move |this, range: Range<usize>, _, cx| {
                                range
                                    .map(|ix| this.render_row(ix, rows[ix].clone(), cx))
                                    .collect::<Vec<_>>()
                            }),
                        )
                        .track_scroll(self.scroll.clone())
                        .size_full()
                        .px_1p5()
                        .pt_1(),
                    )
                    .child(Scrollbar::new(
                        "docker-scroll",
                        self.scroll.0.borrow().base_handle.clone(),
                    ))
                    .into_any_element(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_containers() {
        let line = r#"{"ID":"abc","Names":"shop-db-1","Image":"mariadb:11","State":"running","Status":"Up 2 hours","Ports":"0.0.0.0:3307->3306/tcp, [::]:3307->3306/tcp, 33060/tcp","Labels":"com.docker.compose.project=shop,x=y,com.docker.compose.service=db,com.docker.compose.project.working_dir=/work/shop"}"#;
        let found = containers(line);
        assert_eq!(
            (
                found[0].project.as_str(),
                found[0].service.as_str(),
                found[0].ports.as_slice()
            ),
            ("shop", "db", &[3307][..])
        );
        assert!(
            belongs(&found[0], Path::new("/work/shop"))
                && !belongs(&found[0], Path::new("/work/other"))
        );
    }
}
