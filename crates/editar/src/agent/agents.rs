use std::{collections::HashMap, path::PathBuf};

use gpui::{App, Global};
use serde_json::Value;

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

fn program(agent: &Agent) -> PathBuf {
    folder(agent)
        .join("node_modules/.bin")
        .join(agent.command[0])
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

pub fn names(cx: &App) -> Vec<String> {
    let mut names: Vec<String> = AGENTS.iter().map(|agent| agent.name.to_string()).collect();
    if let Value::Object(entries) = settings::get("agents", cx) {
        names.extend(
            entries
                .into_iter()
                .map(|(name, _)| name)
                .filter(|name| known(name).is_none()),
        );
    }
    names
}

pub fn is_managed(name: &str, cx: &App) -> bool {
    custom(name, cx).is_none() && known(name).is_some_and(|agent| speaks_acp(agent).is_none())
}

pub fn describe(name: &str, cx: &App) -> String {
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
        let agent = known(name)?;
        let own = own_cli(agent);
        let program = speaks_acp(agent).or_else(|| {
            let complete = own.is_some() || !folder(agent).join(ADAPTER_ONLY).exists();
            runnable(program(agent)).filter(|_| complete)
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
        Some(state @ (Install::Running | Install::Failed(_))) => state.clone(),
        _ if command(name, cx).is_some() => Install::Ready,
        _ => Install::Missing,
    }
}

pub fn install(name: &str, cx: &mut App) {
    let Some(agent) = known(name) else {
        return;
    };
    if state(name, cx) == Install::Running {
        return;
    }
    cx.default_global::<Installs>()
        .0
        .insert(name.into(), Install::Running);
    let work = git::query(cx, move || download(agent));
    let name = name.to_string();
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
        crate::language::packages::add(&staging, &[format!("{}@latest", agent.package)], slim);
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
