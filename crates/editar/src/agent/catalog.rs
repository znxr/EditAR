use std::{
    collections::HashSet,
    ops::Range,
    path::{Component, Path, PathBuf},
    rc::Rc,
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, Ordering},
    },
};

use gpui::{
    FocusHandle, Focusable, PromptLevel, Subscription, UniformListScrollHandle, svg, uniform_list,
};
use serde_json::{Value, json};
use ui::{EmptyState, TextInputEvent, prelude::*};

use super::agents::{self, Install, Installs};
use crate::{
    git, guard,
    language::{packages, store},
    os::{on_path, runnable},
    settings,
};

const SOURCE: &str = "https://cdn.agentclientprotocol.com/registry/v1/latest/";
const RECEIPT: &str = "editar.json";
const ARCHIVES: [&str; 5] = [".zip", ".tar.gz", ".tgz", ".tar.bz2", ".tbz2"];
const SAME: [(&str, &str); 5] = [
    ("claude-acp", "Claude Code"),
    ("codex-acp", "Codex"),
    ("github-copilot-cli", crate::copilot::AGENT),
    ("gemini", "Gemini CLI"),
    ("opencode", "OpenCode"),
];

#[derive(Clone, Debug, PartialEq)]
enum Way {
    Npm(String),
    Uv(String),
    Binary {
        url: String,
        program: PathBuf,
        digest: Option<String>,
    },
}

#[derive(Clone, Debug)]
struct Plan {
    way: Way,
    args: Vec<String>,
    env: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Entry {
    id: String,
    pub name: String,
    version: String,
    about: String,
    by: String,
    license: String,
    page: String,
    plan: Option<Plan>,
}

#[derive(Clone, Debug)]
pub struct Own {
    pub name: String,
    pub detail: String,
    pub command: Vec<String>,
    pub folder: PathBuf,
    version: String,
}

static LISTED: RwLock<Option<Arc<Vec<Entry>>>> = RwLock::new(None);
static OWN: RwLock<Option<Arc<Vec<Own>>>> = RwLock::new(None);
static CHECKED: AtomicBool = AtomicBool::new(false);

fn file() -> PathBuf {
    settings::cache_dir().join("agent-catalog.json")
}

fn icon(id: &str) -> PathBuf {
    settings::cache_dir()
        .join("agent-icons")
        .join(format!("{id}.svg"))
}

fn place(id: &str) -> PathBuf {
    settings::data_dir()
        .join("agents")
        .join(format!("acp-{id}"))
}

fn plain(text: &str, more: &str) -> bool {
    !text.is_empty()
        && !text.starts_with(['-', '.'])
        && text
            .chars()
            .all(|one| one.is_ascii_alphanumeric() || more.contains(one))
}

pub fn harmless(name: &str) -> bool {
    let name = name.to_uppercase();
    plain(&name, "_")
        && !["LD_", "DYLD_", "PYTHON", "NODE_", "SSL_", "GIT_"]
            .iter()
            .any(|start| name.starts_with(start))
        && !name.ends_with("_PROXY")
        && !["PATH", "BASH_ENV", "ENV", "HOME", "SHELL", "COMSPEC"].contains(&name.as_str())
}

pub fn variables(env: &Value) -> Vec<String> {
    env.as_object()
        .into_iter()
        .flatten()
        .filter(|(name, _)| harmless(name))
        .filter_map(|(name, value)| Some(format!("{name}={}", value.as_str()?)))
        .collect()
}

fn words(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|word| Some(word.as_str()?.to_string()))
        .collect()
}

fn inside(path: &str) -> Option<PathBuf> {
    let path: PathBuf = Path::new(&path.replace('\\', "/"))
        .components()
        .filter(|part| *part != Component::CurDir)
        .collect();
    let fine = path
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    (fine && !path.as_os_str().is_empty() && !path.to_string_lossy().contains(':')).then_some(path)
}

fn plan(all: &Value, system: &str, chip: &str) -> Option<Plan> {
    let build = |part: &Value, way: Way| Plan {
        way,
        args: words(&part["args"]),
        env: variables(&part["env"]),
    };
    let package = |kind: &str| {
        all[kind]["package"]
            .as_str()
            .filter(|name| plain(name.trim_start_matches('@'), "@/._-+=[]"))
            .map(str::to_string)
    };
    let binary = &all["binary"][format!("{system}-{chip}")];
    let digest = binary["sha256"].as_str().map(str::to_lowercase);
    let binary = binary["archive"]
        .as_str()
        .filter(|url| url.starts_with("https://"))
        .zip(binary["cmd"].as_str().and_then(inside))
        .map(|(url, program)| {
            let way = Way::Binary {
                url: url.into(),
                program,
                digest: digest.clone(),
            };
            build(binary, way)
        });
    let npm = package("npx").map(|name| build(&all["npx"], Way::Npm(name)));
    let (sure, unsure) = if digest.is_some() {
        (binary, None)
    } else {
        (None, binary)
    };
    sure.or(npm)
        .or(unsure)
        .or_else(|| package("uvx").map(|name| build(&all["uvx"], Way::Uv(name))))
}

fn read(all: &Value) -> Vec<Entry> {
    let chip = std::env::consts::ARCH;
    let system = match std::env::consts::OS {
        "macos" => "darwin",
        other => other,
    };
    let mut found: Vec<Entry> = all["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let text = |key: &str| {
                let text = item[key].as_str().unwrap_or_default();
                let text = text.chars().filter(|one| !one.is_control());
                text.take(300).collect::<String>()
            };
            let (id, version) = (text("id"), text("version"));
            let page = [text("repository"), text("website"), text("license_url")]
                .into_iter()
                .find(|page| page.starts_with("https://"));
            let name = SAME
                .iter()
                .find(|(same, _)| *same == id)
                .map_or(text("name"), |(_, name)| name.to_string());
            let fine = plain(&id, "-") && plain(&version, ".-+") && !name.is_empty();
            (fine && !name.contains("(legacy ID)")).then(|| Entry {
                about: text("description"),
                by: words(&item["authors"])
                    .iter()
                    .map(|name| name.split('<').next().unwrap_or_default().trim())
                    .collect::<Vec<_>>()
                    .join(", "),
                license: match text("license") {
                    license if license.is_empty() => "Unknown license".into(),
                    license if license.eq_ignore_ascii_case("proprietary") => {
                        "Closed source".into()
                    }
                    license => license,
                },
                page: page.unwrap_or_default(),
                plan: plan(&item["distribution"], system, chip),
                id,
                name,
                version,
            })
        })
        .collect();
    found.sort_by_key(|entry| entry.name.to_lowercase());
    found.dedup_by(|a, b| a.name == b.name);
    found
}

fn listed() -> Arc<Vec<Entry>> {
    if let Some(known) = LISTED.read().ok().and_then(|known| known.clone()) {
        return known;
    }
    let text = std::fs::read_to_string(file()).unwrap_or_default();
    let found = Arc::new(read(&serde_json::from_str(&text).unwrap_or_default()));
    if let Ok(mut known) = LISTED.write() {
        *known = Some(found.clone());
    }
    found
}

pub fn own() -> Arc<Vec<Own>> {
    if let Some(known) = OWN.read().ok().and_then(|known| known.clone()) {
        return known;
    }
    let mut found: Vec<Own> = std::fs::read_dir(settings::data_dir().join("agents"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("acp-"))
        .filter_map(|entry| {
            let folder = entry.path();
            let text = std::fs::read_to_string(folder.join(RECEIPT)).ok()?;
            let receipt: Value = serde_json::from_str(&text).ok()?;
            let text = |key: &str| receipt[key].as_str().unwrap_or_default().to_string();
            Some(Own {
                name: text("name"),
                detail: text("detail"),
                version: text("version"),
                command: words(&receipt["command"]),
                folder,
            })
        })
        .filter(|own| !own.name.is_empty() && !own.command.is_empty())
        .collect();
    found.sort_by_key(|own| own.name.to_lowercase());
    let found = Arc::new(found);
    if let Ok(mut known) = OWN.write() {
        *known = Some(found.clone());
    }
    found
}

pub fn forget() {
    if let Ok(mut known) = OWN.write() {
        *known = None;
    }
}

pub fn find(name: &str) -> Option<Own> {
    own().iter().find(|own| own.name == name).cloned()
}

pub fn newer(name: &str) -> Option<String> {
    let own = find(name)?;
    let all = listed();
    let entry = all.iter().find(|entry| entry.name == name)?;
    (entry.version != own.version && entry.plan.is_some()).then(|| entry.version.clone())
}

fn is_old() -> bool {
    std::fs::metadata(file())
        .and_then(|about| about.modified())
        .ok()
        .and_then(|when| when.elapsed().ok())
        .is_none_or(|age| age.as_secs() > 86400)
}

fn download() -> Result<(), String> {
    let folder = settings::cache_dir();
    std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    let fresh = folder.join(format!("agent-answer-{}.json", std::process::id()));
    let done = store::download(&format!("{SOURCE}registry.json"), &fresh);
    let text =
        done.and_then(|()| std::fs::read_to_string(&fresh).map_err(|error| error.to_string()));
    std::fs::remove_file(&fresh).ok();
    let all: Value = serde_json::from_str(&text?).map_err(|error| error.to_string())?;
    let found = read(&all);
    if found.is_empty() {
        return Err("The catalog came empty".into());
    }
    settings::write_json(&file(), &all).map_err(|error| error.to_string())?;
    if let Ok(mut known) = LISTED.write() {
        *known = Some(Arc::new(found));
    }
    Ok(())
}

fn download_icons() {
    let all = listed();
    let missing: Vec<_> = all
        .iter()
        .filter(|entry| !icon(&entry.id).is_file())
        .collect();
    std::fs::create_dir_all(settings::cache_dir().join("agent-icons")).ok();
    std::thread::scope(|scope| {
        for part in missing.chunks(missing.len().div_ceil(6).max(1)) {
            scope.spawn(move || {
                for entry in part {
                    let to = icon(&entry.id);
                    let fresh = to.with_extension(format!("{}.part", std::process::id()));
                    let done = store::download(&format!("{SOURCE}{}.svg", entry.id), &fresh);
                    if done.is_err() || std::fs::rename(&fresh, &to).is_err() {
                        std::fs::remove_file(&fresh).ok();
                    }
                }
            });
        }
    });
}

pub fn check(cx: &mut App) {
    if own().is_empty() || !is_old() || CHECKED.swap(true, Ordering::Relaxed) {
        return;
    }
    let work = git::query(cx, download);
    cx.spawn(async move |cx| {
        if work.await.is_ok() {
            cx.update(|cx| {
                cx.default_global::<Installs>();
            })
            .ok();
        }
    })
    .detach();
}

pub fn download_agent(name: &str) -> Result<(), String> {
    let all = listed();
    let entry = all.iter().find(|entry| entry.name == name);
    let entry = entry.ok_or("It is no longer in the catalog.")?;
    let plan = entry.plan.as_ref();
    let plan = plan.ok_or("It is not available for this computer.")?;
    let (target, old) = (
        place(&entry.id),
        place(&entry.id).with_file_name(format!(".acp-{}-old", entry.id)),
    );
    let fail = |error: std::io::Error| error.to_string();
    if target.exists() {
        std::fs::remove_dir_all(&old).ok();
        std::fs::rename(&target, &old).map_err(fail)?;
    }
    let work = || {
        std::fs::create_dir_all(&target).map_err(fail)?;
        let mut command = plan.env.clone();
        if !command.is_empty() {
            command.insert(0, "env".into());
        }
        command.extend(fetch(&plan.way, &target)?);
        command.extend(plan.args.iter().cloned());
        let receipt = json!({
            "name": entry.name, "version": entry.version, "command": command,
            "detail": format!("{} {}. {}", entry.name, entry.version, entry.about),
        });
        settings::write_json(&target.join(RECEIPT), &receipt).map_err(fail)
    };
    let done = work();
    if done.is_err() {
        std::fs::remove_dir_all(&target).ok();
        if old.exists() {
            std::fs::rename(&old, &target).ok();
        }
    }
    std::fs::remove_dir_all(&old).ok();
    forget();
    done
}

fn fetch(way: &Way, target: &Path) -> Result<Vec<String>, String> {
    let shown = |path: PathBuf| path.to_string_lossy().into_owned();
    let missing = "It was downloaded, but its program is missing.";
    match way {
        Way::Npm(package) => {
            packages::add(target, std::slice::from_ref(package), false)?;
            let end = package.rfind('@').filter(|at| *at > 0);
            let name = &package[..end.unwrap_or(package.len())];
            let modules = target.join("node_modules");
            let about = std::fs::read_to_string(modules.join(name).join("package.json"));
            let about: Value = serde_json::from_str(&about.map_err(|_| missing)?)
                .map_err(|error| error.to_string())?;
            let (program, script) = bin(&about["bin"], name).ok_or(missing)?;
            if let Some(path) = runnable(modules.join(".bin").join(program)) {
                return Ok(vec![shown(path)]);
            }
            let script = modules.join(name).join(inside(&script).ok_or(missing)?);
            let script = Some(script)
                .filter(|script| script.is_file())
                .ok_or(missing)?;
            Ok(vec!["node".into(), shown(script)])
        }
        Way::Uv(package) => {
            on_path("uv")
                .ok_or("It is written in Python and needs uv. Install uv and try again.")?;
            let output = guard::command("uv")
                .args(["tool", "install", "--quiet", package])
                .env("UV_TOOL_DIR", target.join("tools"))
                .env("UV_TOOL_BIN_DIR", target.join("bin"))
                .stdin(std::process::Stdio::null())
                .output()
                .map_err(|error| format!("uv could not run: {error}"))?;
            if !output.status.success() {
                let text = String::from_utf8_lossy(&output.stderr);
                let last = text.lines().rev().find(|line| !line.trim().is_empty());
                return Err(format!("uv: {}", last.unwrap_or("it stopped").trim()));
            }
            let name = package.split(['=', '@', '[']).next().unwrap_or_default();
            let path = runnable(target.join("bin").join(name)).ok_or(missing)?;
            Ok(vec![shown(path)])
        }
        Way::Binary {
            url,
            program,
            digest,
        } => {
            let path = target.join(program);
            let bare = url
                .split(['?', '#'])
                .next()
                .unwrap_or_default()
                .to_lowercase();
            let end = ARCHIVES.into_iter().find(|end| bare.ends_with(end));
            let saved = match end {
                Some(".tbz2") => target.join("download.tar.bz2"),
                Some(end) => target.join(format!("download{end}")),
                None => path.clone(),
            };
            store::download(url, &saved)?;
            let found = crate::viewer::toolbox::file_sha256(&saved);
            let found = found.map_err(|error| error.to_string())?;
            if digest.as_ref().is_some_and(|digest| *digest != found) {
                return Err(
                    "The download does not match the one in the catalog, so it was discarded."
                        .into(),
                );
            }
            if end.is_some() {
                store::unpack(&saved, target)?;
                std::fs::remove_file(&saved).ok();
            }
            if !path.is_file() {
                return Err(missing.into());
            }
            store::make_runnable(&path)?;
            Ok(vec![shown(path)])
        }
    }
}

fn bin(bin: &Value, package: &str) -> Option<(String, String)> {
    let last = package.rsplit('/').next()?;
    if let Some(script) = bin.as_str() {
        return Some((last.into(), script.into()));
    }
    let all = bin.as_object()?;
    let (name, script) = all.get_key_value(last).or(all.iter().next())?;
    (plain(name, "._-")).then(|| Some((name.clone(), script.as_str()?.into())))?
}

pub struct CatalogView {
    own: bool,
    search: Entity<TextInput>,
    status: Option<Result<(), SharedString>>,
    icons: HashSet<String>,
    scroll: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for CatalogView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.search.focus_handle(cx)
    }
}

impl CatalogView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("Search agents")
                .icon(IconName::Search)
                .compact()
        });
        cx.default_global::<Installs>();
        let subscriptions = vec![
            cx.subscribe_in(&search, window, |this, _, event, window, cx| {
                if matches!(event, TextInputEvent::Submitted)
                    && let [entry] = this.found(cx).as_slice()
                {
                    match agents::state(&entry.name, cx) {
                        Install::Ready => settings::set("agent", json!(entry.name), cx),
                        _ if agents::is_busy(&entry.name, cx) => {}
                        _ => Self::ask(entry, window, cx),
                    }
                }
                cx.notify()
            }),
            cx.observe_global::<Installs>(|_, cx| cx.notify()),
            cx.observe_global::<settings::Settings>(|_, cx| cx.notify()),
        ];
        let mut view = Self {
            own: false,
            search,
            status: Some(Ok(())),
            icons: HashSet::new(),
            scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        view.find_icons();
        if listed().is_empty() || is_old() {
            view.refresh(cx);
        }
        view
    }

    fn find_icons(&mut self) {
        let all = listed();
        self.icons = all
            .iter()
            .filter(|entry| icon(&entry.id).is_file())
            .map(|entry| entry.id.clone())
            .collect();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.status = None;
        cx.notify();
        let work = git::query(cx, download);
        cx.spawn(async move |this, cx| {
            let done = work.await;
            let Ok(icons) = this.update(cx, |this, cx| {
                this.status = Some(done.map_err(Into::into));
                cx.notify();
                git::query(cx, download_icons)
            }) else {
                return;
            };
            icons.await;
            this.update(cx, |this, cx| {
                this.find_icons();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn found(&self, cx: &App) -> Vec<Entry> {
        let query = self.search.read(cx).text().trim().to_lowercase();
        listed()
            .iter()
            .filter(|entry| !self.own || agents::state(&entry.name, cx) == Install::Ready)
            .filter(|entry| {
                let text = format!("{} {} {}", entry.name, entry.by, entry.about).to_lowercase();
                query.split_whitespace().all(|word| text.contains(word))
            })
            .cloned()
            .collect()
    }

    fn ask(entry: &Entry, window: &mut Window, cx: &mut App) {
        let Some(plan) = &entry.plan else {
            return;
        };
        let name = entry.name.clone();
        if agents::is_known(&name) || find(&name).is_some() {
            return agents::install(&name, cx);
        }
        let from = match &plan.way {
            Way::Npm(package) => format!("npm, package {package}"),
            Way::Uv(package) => format!("PyPI, package {package}"),
            Way::Binary { url, .. } => url.split('/').nth(2).unwrap_or_default().into(),
        };
        let unsure = matches!(&plan.way, Way::Binary { digest: None, .. });
        let detail = format!(
            "Made by {}. {}. It is downloaded from {from}.{}\n\nIt is a program of its own, not made by EditAR: while you use it, it can read and change your files. It may ask for its own account or payment.",
            if entry.by.is_empty() {
                "unknown authors"
            } else {
                &entry.by
            },
            entry.license,
            if unsure {
                " Its authors publish no checksum, so EditAR cannot check that the download is the right one."
            } else {
                ""
            },
        );
        let answer = window.prompt(
            PromptLevel::Info,
            &format!("Install {name} {}?", entry.version),
            Some(&detail),
            &["Install", "Cancel"],
            cx,
        );
        cx.spawn(async move |cx| {
            if answer.await == Ok(0) {
                cx.update(|cx| agents::install(&name, cx)).ok();
            }
        })
        .detach();
    }

    fn render_card(&self, ix: usize, entry: &Entry, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        let name = entry.name.clone();
        let state = agents::state(&name, cx);
        let (ready, busy) = (state == Install::Ready, agents::is_busy(&name, cx));
        let picked = settings::text("agent", cx) == name;
        let newer = newer(&name);
        let picture = if self.icons.contains(&entry.id) {
            svg()
                .path(icon(&entry.id).to_string_lossy().into_owned())
                .size(rems_from_px(18.))
                .flex_none()
                .text_color(colors.text)
                .into_any_element()
        } else {
            Icon::new(IconName::Bot).into_any_element()
        };
        let (about, color) = match &state {
            Install::Failed(error) => (
                error.lines().last().unwrap_or_default().to_string(),
                Color::Danger,
            ),
            _ => (entry.about.clone(), Color::Muted),
        };
        let by = if entry.by.is_empty() {
            &entry.license
        } else {
            &entry.by
        };
        let version = if agents::is_known(&name) {
            String::new()
        } else {
            entry.version.clone()
        };
        let (wanted, page) = (entry.clone(), entry.page.clone());
        let (used, removed) = (name.clone(), name.clone());
        let install = match &state {
            Install::Running => Some("Installing…".to_string()),
            Install::Removing => Some("Removing…".into()),
            _ if entry.plan.is_none() && !ready => Some("Not for this system".into()),
            Install::Failed(_) => Some("Try again".into()),
            Install::Missing => Some("Install".into()),
            Install::Ready => newer.map(|version| format!("Update to {version}")),
        };
        v_flex()
            .flex_1()
            .min_w_0()
            .h(rems_from_px(168.))
            .p_3()
            .gap_2()
            .rounded_lg()
            .border_1()
            .border_color(if picked {
                colors.accent
            } else {
                colors.border_variant
            })
            .bg(colors.surface)
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .child(picture)
                    .child(
                        div()
                            .min_w_0()
                            .child(Label::new(name.clone()).semibold().truncate()),
                    )
                    .child(
                        Label::new(version)
                            .size(LabelSize::XSmall)
                            .color(Color::Placeholder),
                    )
                    .child(div().flex_1())
                    .when(!page.is_empty(), |this| {
                        this.child(
                            IconButton::new(("agent-page", ix), IconName::ExternalLink)
                                .size(ButtonSize::Compact)
                                .tooltip(page.trim_start_matches("https://").to_string())
                                .on_click(move |_, _, cx| crate::os::browse(&page, cx)),
                        )
                    }),
            )
            .child(
                div()
                    .id(("agent-about", ix))
                    .tooltip(Tooltip::text(about.clone()))
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .text_size(LabelSize::Small.px())
                    .line_height(rems_from_px(17.))
                    .line_clamp(3)
                    .text_color(color.hsla(cx))
                    .child(about),
            )
            .child(
                Label::new(format!("{by} · {}", entry.license))
                    .size(LabelSize::XSmall)
                    .color(Color::Placeholder)
                    .truncate(),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .children(install.map(|label| {
                        Button::new(("agent-get", ix), label)
                            .icon(IconName::Download)
                            .size(ButtonSize::Compact)
                            .disabled(busy || entry.plan.is_none())
                            .on_click(move |_, window, cx| Self::ask(&wanted, window, cx))
                    }))
                    .when(ready, |this| {
                        this.child(
                            Button::new(("agent-use", ix), if picked { "In use" } else { "Use" })
                                .size(ButtonSize::Compact)
                                .selected(picked)
                                .on_click(move |_, _, cx| settings::set("agent", json!(used), cx)),
                        )
                    })
                    .child(div().flex_1())
                    .when(agents::is_downloaded(&name, cx), |this| {
                        this.child(
                            IconButton::new(("agent-remove", ix), IconName::Trash)
                                .size(ButtonSize::Compact)
                                .disabled(busy)
                                .tooltip("Disconnect and delete the download")
                                .on_click(move |_, window, cx| {
                                    agents::ask_remove(removed.clone(), window, cx)
                                }),
                        )
                    }),
            )
            .into_any_element()
    }
}

impl Render for CatalogView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let found = Rc::new(self.found(cx));
        let width = window.viewport_size().width / window.rem_size() * 16.;
        let columns = (((width - 420.) / 290.) as usize).clamp(1, 4);
        let empty = match &self.status {
            None if listed().is_empty() => Some((
                "Loading the catalog…",
                "Agents from the ACP registry.".to_string(),
            )),
            Some(Err(error)) if listed().is_empty() => {
                Some(("The catalog could not be downloaded", error.to_string()))
            }
            _ if found.is_empty() => Some(("No matching agents", "Try another name.".into())),
            _ => None,
        };
        let count = match &self.status {
            None => "Updating…".into(),
            Some(Err(_)) => "Could not be updated, this is the last copy".into(),
            _ if found.len() == 1 => "1 agent".into(),
            _ => format!("{} agents", found.len()),
        };
        div().size_full().bg(colors.editor).child(
            v_flex()
                .size_full()
                .child(
                    v_flex()
                        .flex_none()
                        .w_full()
                        .px_6()
                        .pt_5()
                        .pb_3()
                        .gap_3()
                        .child(
                            h_flex()
                                .gap_2()
                                .child(Icon::new(IconName::Bot).color(Color::Accent))
                                .child(Label::new("Agent catalog").size(LabelSize::Title).semibold()),
                        )
                        .child(
                            div()
                                .text_size(LabelSize::Small.px())
                                .text_color(colors.text_muted)
                                .child("From the open registry of the Agent Client Protocol. Each one is made by its own authors, and may need its own account."),
                        )
                        .child(
                            h_flex()
                                .w_full()
                                .flex_wrap()
                                .gap_2()
                                .child(
                                    SegmentedControl::new("agents-show")
                                        .option("All", None)
                                        .option("Installed", None)
                                        .selected(self.own as usize)
                                        .size(ButtonSize::Compact)
                                        .on_select(cx.processor(|this, ix: usize, _, cx| {
                                            this.own = ix == 1;
                                            cx.notify()
                                        })),
                                )
                                .child(div().w(rems_from_px(240.)).child(self.search.clone()))
                                .child(Label::new(count).size(LabelSize::XSmall).color(Color::Placeholder))
                                .child(
                                    IconButton::new("agents-refresh", IconName::Refresh)
                                        .size(ButtonSize::Compact)
                                        .disabled(self.status.is_none())
                                        .tooltip("Download the catalog again")
                                        .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                                ),
                        ),
                )
                .child(match empty {
                    Some((title, detail)) => div()
                        .flex_1()
                        .child(EmptyState::new(IconName::Bot, title, detail))
                        .into_any_element(),
                    None => div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .child(
                            uniform_list(
                                "agent-cards",
                                found.len().div_ceil(columns),
                                cx.processor(move |this, range: Range<usize>, _, cx| {
                                    range
                                        .map(|line| {
                                            let cards = (0..columns).map(|column| {
                                                let ix = line * columns + column;
                                                match found.get(ix) {
                                                    Some(entry) => this.render_card(ix, entry, cx),
                                                    None => div().flex_1().into_any_element(),
                                                }
                                            });
                                            let cards: Vec<_> = cards.collect();
                                            h_flex().w_full().px_6().pb_4().gap_4().items_start().children(cards)
                                        })
                                        .collect::<Vec<_>>()
                                }),
                            )
                            .track_scroll(self.scroll.clone())
                            .size_full(),
                        )
                        .child(Scrollbar::new("agents-scroll", self.scroll.0.borrow().base_handle.clone()))
                        .into_any_element(),
                }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_an_install() {
        let all = json!({
            "binary": { "linux-x86_64": { "archive": "https://a.dev/x.zip", "cmd": "./bin\\x", "env": { "A": "1", "LD_PRELOAD": "x", "PATH": "y" } } },
            "npx": { "package": "@a/x@1.0.0", "args": ["acp"] },
        });
        let npm = plan(&all, "linux", "x86_64").unwrap();
        assert_eq!(
            (npm.way, npm.args),
            (Way::Npm("@a/x@1.0.0".into()), vec!["acp".to_string()])
        );
        let mut sure = all.clone();
        sure["binary"]["linux-x86_64"]["sha256"] = json!("AB");
        let sure = plan(&sure, "linux", "x86_64").unwrap();
        assert_eq!(sure.env, ["A=1"]);
        assert!(
            matches!(sure.way, Way::Binary { program, digest: Some(digest), .. } if program == Path::new("bin/x") && digest == "ab")
        );
        let bad = |part: Value| plan(&part, "linux", "x86_64").is_none();
        assert!(bad(json!({ "npx": { "package": "--global" } })));
        assert!(bad(json!({ "npx": { "package": "https://a.dev/x" } })));
        assert!(bad(
            json!({ "binary": { "linux-x86_64": { "archive": "https://a.dev/x", "cmd": "../x" } } })
        ));
        assert!(bad(
            json!({ "binary": { "linux-x86_64": { "archive": "http://a.dev/x", "cmd": "x" } } })
        ));
    }

    #[test]
    fn finds_the_program() {
        assert_eq!(
            bin(&json!("a.js"), "@b/x"),
            Some(("x".into(), "a.js".into()))
        );
        assert_eq!(
            bin(&json!({ "a": "1", "x": "2" }), "x"),
            Some(("x".into(), "2".into()))
        );
        assert_eq!(bin(&json!({ "../a": "1" }), "x"), None);
    }
}
