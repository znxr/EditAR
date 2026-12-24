use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::Duration,
};

use gpui::{App, Global, PromptLevel, Window};
use serde_json::Value;

use super::catalog;
use crate::{
    git,
    language::lsp,
    os::{on_path, runnable},
    settings,
};

struct Agent {
    name: &'static str,
    package: &'static str,
    command: &'static [&'static str],
    local: Option<(&'static str, &'static str)>,
    detail: &'static str,
}

const ADAPTER_ONLY: &str = "adapter-only";

const AGENTS: [Agent; 5] = [
    Agent {
        name: "Claude Code",
        package: "@agentclientprotocol/claude-agent-acp",
        command: &["claude-agent-acp"],
        local: Some(("claude", "CLAUDE_CODE_EXECUTABLE")),
        detail: "Anthropic. Uses your Claude Code login.",
    },
    Agent {
        name: "Codex",
        package: "@agentclientprotocol/codex-acp",
        command: &["codex-acp"],
        local: Some(("codex", "CODEX_PATH")),
        detail: "OpenAI. Uses your Codex login or API key.",
    },
    Agent {
        name: crate::copilot::AGENT,
        package: "@github/copilot-language-server",
        command: &["copilot-language-server", "--acp"],
        local: None,
        detail: "GitHub. Uses your Copilot account.",
    },
    Agent {
        name: "Gemini CLI",
        package: "@google/gemini-cli",
        command: &["gemini", "--acp"],
        local: None,
        detail: "Google. Uses your Gemini login or API key.",
    },
    Agent {
        name: "OpenCode",
        package: "opencode-ai",
        command: &["opencode", "acp"],
        local: None,
        detail: "Open source, works with many providers.",
    },
];

#[derive(Clone, PartialEq, Debug)]
pub enum Install {
    Missing,
    Running,
    Ready,
    Removing,
    Failed(String),
}

#[derive(Default)]
pub struct Installs(HashMap<String, Install>);

impl Global for Installs {}

fn known(name: &str) -> Option<&'static Agent> {
    AGENTS.iter().find(|agent| agent.name == name)
}

fn custom(name: &str, cx: &App) -> Option<Vec<String>> {
    lsp::strings(&settings::get("agents", cx)[name])
}

fn folder(agent: &Agent) -> PathBuf {
    settings::data_dir().join("agents").join(agent.command[0])
}

fn program(agent: &Agent, folder: &Path) -> Option<PathBuf> {
    let system = match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    };
    let chip = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        _ => "x64",
    };
    let modules = folder.join("node_modules");
    let native = modules.join(format!("{}-{system}-{chip}", agent.package));
    [modules.join(".bin"), native]
        .into_iter()
        .find_map(|place| runnable(place.join(agent.command[0])))
}

fn own_cli(agent: &Agent) -> Option<(&'static str, PathBuf)> {
    let (cli, variable) = agent.local?;
    Some((
        variable,
        on_path(cli)
            .filter(|path| !cfg!(windows) || path.extension().is_some_and(|end| end == "exe"))?,
    ))
}

fn speaks_acp(agent: &Agent) -> Option<PathBuf> {
    agent
        .local
        .is_none()
        .then(|| on_path(agent.command[0]))
        .flatten()
}

pub fn is_known(name: &str) -> bool {
    known(name).is_some()
}

pub fn names(cx: &App) -> Vec<String> {
    let mut names: Vec<String> = AGENTS.iter().map(|agent| agent.name.to_string()).collect();
    names.extend(catalog::own().iter().map(|own| own.name.clone()));
    if let Value::Object(entries) = settings::get("agents", cx) {
        names.extend(
            entries
                .into_iter()
                .map(|(name, _)| name)
                .filter(|name| known(name).is_none() && catalog::find(name).is_none()),
        );
    }
    names
}

pub fn is_managed(name: &str, cx: &App) -> bool {
    custom(name, cx).is_none()
        && known(name).map_or(catalog::find(name).is_some(), |agent| {
            speaks_acp(agent).is_none()
        })
}

pub fn describe(name: &str, cx: &App) -> String {
    if let Some(own) = catalog::find(name).filter(|_| custom(name, cx).is_none()) {
        return own.detail;
    }
    let Some(agent) = known(name).filter(|_| custom(name, cx).is_none()) else {
        return custom(name, cx).map_or("No command in settings.json".into(), |command| {
            command.join(" ")
        });
    };
    let own = speaks_acp(agent).or(own_cli(agent).map(|(_, path)| path));
    match own {
        Some(path) => format!("{} Runs {}.", agent.detail, path.display()),
        None => agent.detail.into(),
    }
}

pub fn needs_adapter(name: &str) -> bool {
    known(name).is_some_and(|agent| own_cli(agent).is_some())
}

pub fn command(name: &str, cx: &App) -> Option<Vec<String>> {
    custom(name, cx).or_else(|| {
        let Some(agent) = known(name) else {
            return Some(catalog::find(name)?.command);
        };
        let own = own_cli(agent);
        let program = speaks_acp(agent).or_else(|| {
            let complete = own.is_some() || !folder(agent).join(ADAPTER_ONLY).exists();
            program(agent, &folder(agent)).filter(|_| complete)
        })?;
        let mut command = own.map_or(Vec::new(), |(variable, path)| {
            vec!["env".into(), format!("{variable}={}", path.display())]
        });
        command.push(program.to_string_lossy().into_owned());
        command.extend(
            agent.command[1..]
                .iter()
                .map(|argument| argument.to_string()),
        );
        Some(command)
    })
}

pub fn state(name: &str, cx: &App) -> Install {
    let recorded = cx
        .try_global::<Installs>()
        .and_then(|installs| installs.0.get(name));
    match recorded {
        Some(state @ (Install::Running | Install::Removing | Install::Failed(_))) => state.clone(),
        _ if command(name, cx).is_some() => Install::Ready,
        _ => Install::Missing,
    }
}

pub fn is_busy(name: &str, cx: &App) -> bool {
    matches!(state(name, cx), Install::Running | Install::Removing)
}

pub fn is_downloaded(name: &str, cx: &App) -> bool {
    is_managed(name, cx) && place(name).is_some_and(|folder| folder.is_dir())
}

fn place(name: &str) -> Option<PathBuf> {
    known(name)
        .map(folder)
        .or_else(|| Some(catalog::find(name)?.folder))
}

pub fn ask_remove(name: String, window: &mut Window, cx: &mut App) {
    let detail = if name == crate::copilot::AGENT {
        "This signs you out, stops the suggestions and deletes the server that EditAR downloaded. Other editors that share this Copilot login may ask you to sign in again."
            .to_string()
    } else {
        format!(
            "This disconnects it and deletes what EditAR downloaded. Your {name} account and its own program stay as they are."
        )
    };
    let answer = window.prompt(
        PromptLevel::Warning,
        &format!("Remove {name} from EditAR?"),
        Some(&detail),
        &["Remove", "Cancel"],
        cx,
    );
    cx.spawn(async move |cx| {
        if answer.await == Ok(0) {
            cx.update(|cx| remove(name, cx)).ok();
        }
    })
    .detach();
}

fn remove(name: String, cx: &mut App) {
    let Some(folder) = place(&name).filter(|_| !is_busy(&name, cx)) else {
        return;
    };
    if known(&name).is_none() && settings::text("agent", cx) == name {
        settings::set("agent", AGENTS[0].name.into(), cx);
    }
    let leaving = (name == crate::copilot::AGENT).then(|| {
        settings::set("ai_completion", "Off".into(), cx);
        crate::copilot::shared(cx).update(cx, |copilot, cx| copilot.leave(cx))
    });
    cx.default_global::<Installs>()
        .0
        .insert(name.clone(), Install::Removing);
    cx.spawn(async move |cx| {
        if let Some(leaving) = leaving {
            leaving.await;
        }
        let mut removed = Ok(());
        for _ in 0..10 {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let folder = folder.clone();
            removed = cx
                .background_executor()
                .spawn(async move { std::fs::remove_dir_all(folder) })
                .await;
            if removed.is_ok() {
                break;
            }
        }
        catalog::forget();
        cx.update(|cx| {
            let installs = &mut cx.global_mut::<Installs>().0;
            match removed {
                Ok(()) => installs.remove(&name),
                Err(error) => installs.insert(name, Install::Failed(error.to_string())),
            }
        })
        .ok();
    })
    .detach();
}

pub fn install(name: &str, cx: &mut App) {
    if is_busy(name, cx) {
        return;
    }
    cx.default_global::<Installs>()
        .0
        .insert(name.into(), Install::Running);
    let (agent, name) = (known(name), name.to_string());
    let wanted = name.clone();
    let work = git::query(cx, move || match agent {
        Some(agent) => download(agent),
        None => catalog::download_agent(&wanted),
    });
    cx.spawn(async move |cx| {
        let state = match work.await {
            Ok(()) => Install::Ready,
            Err(error) => Install::Failed(error),
        };
        cx.update(|cx| {
            cx.global_mut::<Installs>().0.insert(name, state);
        })
        .ok();
    })
    .detach();
}

fn download(agent: &Agent) -> Result<(), String> {
    let fail = |error: std::io::Error| error.to_string();
    let target = folder(agent);
    let parent = target.parent().ok_or("no data folder")?;
    let staging = parent.join(format!(".{}-{}", agent.command[0], std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(fail)?;
    let slim = own_cli(agent).is_some();
    if slim {
        std::fs::write(staging.join(ADAPTER_ONLY), "").map_err(fail)?;
    }
    let finished =
        crate::language::packages::add(&staging, &[format!("{}@latest", agent.package)], slim)
            .and_then(|()| {
                program(agent, &staging)
                    .map(drop)
                    .ok_or("It was downloaded, but its program is missing.".into())
            });
    if let Err(error) = finished {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(error);
    }
    let old = parent.join(format!(".{}-old", agent.command[0]));
    let _ = std::fs::remove_dir_all(&old);
    if target.exists() {
        std::fs::rename(&target, &old).map_err(fail)?;
    }
    std::fs::rename(&staging, &target).map_err(fail)?;
    let _ = std::fs::remove_dir_all(&old);
    Ok(())
}
