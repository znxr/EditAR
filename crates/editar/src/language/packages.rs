use std::{ffi::OsString, path::Path, process::Command};

use gpui::App;
use serde_json::{Value, json};

use crate::{guard, language::lsp::on_path, settings};

pub const TOOLS: [&str; 5] = ["pnpm", "bun", "yarn", "deno", "npm"];
const LOCKS: [(&str, &str); 6] = [
    ("pnpm-lock.yaml", "pnpm"),
    ("bun.lock", "bun"),
    ("bun.lockb", "bun"),
    ("yarn.lock", "yarn"),
    ("deno.lock", "deno"),
    ("package-lock.json", "npm"),
];

fn known(name: &str) -> Option<&'static str> {
    TOOLS.into_iter().find(|tool| *tool == name)
}

pub fn installed() -> Vec<&'static str> {
    TOOLS
        .into_iter()
        .filter(|tool| on_path(tool).is_some())
        .collect()
}

pub fn lock(folder: &Path) -> Option<&'static str> {
    folder.ancestors().take(5).find_map(|folder| {
        let package = std::fs::read_to_string(folder.join("package.json"))
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .unwrap_or_default();
        let named = package["packageManager"]
            .as_str()
            .and_then(|name| known(name.split('@').next().unwrap_or_default()));
        named.or_else(|| {
            LOCKS
                .iter()
                .find(|(file, _)| folder.join(file).is_file())
                .map(|(_, tool)| *tool)
        })
    })
}

fn decide(
    project: Option<&'static str>,
    lock: Option<&'static str>,
    usual: Option<&'static str>,
    installed: &[&'static str],
) -> Option<&'static str> {
    let others: Vec<_> = installed
        .iter()
        .copied()
        .filter(|tool| !["npm", "deno"].contains(tool))
        .collect();
    project
        .or(lock.filter(|tool| *tool != "npm"))
        .or(usual)
        .or(match (lock, &others[..]) {
            (_, []) => Some("npm"),
            (None, [only]) => Some(only),
            _ => None,
        })
}

pub fn tool(folder: &Path, root: &Path, cx: &App) -> Option<&'static str> {
    let own = settings::in_project(root, "package_manager", cx)
        .then(|| known(settings::of(root, "package_manager", cx).as_str()?))
        .flatten();
    decide(
        own,
        lock(folder),
        known(
            settings::user(cx)["package_manager"]
                .as_str()
                .unwrap_or_default(),
        ),
        &installed(),
    )
}

pub fn choose(root: &Path, tool: &str, cx: &mut App) {
    settings::store(
        Some(&root.to_string_lossy()),
        "package_manager",
        Some(json!(tool)),
        cx,
    );
}

pub fn line(tool: &str, step: &str) -> String {
    match (tool, step) {
        ("yarn", "update") => "yarn upgrade".into(),
        ("deno", "update") => "deno outdated --update".into(),
        ("deno", "run") => "deno task".into(),
        _ => format!("{tool} {step}"),
    }
}

fn usual() -> &'static str {
    let saved = std::fs::read_to_string(settings::settings_path())
        .ok()
        .and_then(|text| settings::parse(&text).ok())
        .unwrap_or_default();
    let have = installed();
    known(saved["package_manager"].as_str().unwrap_or_default())
        .filter(|tool| have.contains(tool))
        .or(have.first().copied())
        .unwrap_or("npm")
}

pub fn once() -> &'static str {
    match usual() {
        "pnpm" => "pnpm dlx",
        "bun" => "bunx",
        "deno" => "deno run -A npm:",
        _ => "npx --yes",
    }
}

pub fn run_once(package: &str) -> String {
    let start = once();
    if start.ends_with(':') {
        format!("{start}{package}")
    } else {
        format!("{start} {package}")
    }
}

pub fn add(folder: &Path, packages: &[String], slim: bool) -> Result<(), String> {
    let old = folder.join("node_modules/.package-lock.json").is_file() && on_path("npm").is_some();
    let have = installed();
    let tool = [usual(), "pnpm", "bun", "npm"]
        .into_iter()
        .find(|tool| ["pnpm", "bun", "npm"].contains(tool) && have.contains(tool))
        .filter(|_| !old)
        .or(old.then_some("npm"));
    let tool = tool.ok_or("It needs pnpm, bun or npm. Install one of them and try again.")?;
    let names = packages.iter().map(|package| {
        package
            .rfind('@')
            .filter(|at| *at > 0)
            .map_or(package.as_str(), |at| &package[..at])
    });
    let mut args: Vec<OsString> = Vec::new();
    let mut put = |text: &str| args.push(text.into());
    match tool {
        "pnpm" => {
            [
                "add",
                "--config.node-linker=hoisted",
                "--config.strict-dep-builds=false",
                "--reporter=append-only",
            ]
            .into_iter()
            .for_each(&mut put);
            names.for_each(|name| put(&format!("--allow-build={name}")));
            if slim {
                std::fs::write(
                    folder.join("pnpm-workspace.yaml"),
                    "ignoredOptionalDependencies:\n  - \"*\"\n",
                )
                .map_err(|error| error.to_string())?;
            } else {
                put("--ignore-workspace");
            }
            put("--dir");
        }
        "bun" => {
            ["add", "--trust"].into_iter().for_each(&mut put);
            if slim {
                put("--omit=optional");
            }
            put("--cwd");
        }
        _ => {
            ["install", "--no-audit", "--no-fund", "--loglevel=error"]
                .into_iter()
                .for_each(&mut put);
            if slim {
                put("--omit=optional");
            }
            put("--prefix");
        }
    }
    args.push(folder.into());
    args.extend(packages.iter().map(OsString::from));
    let mut command: Command = guard::command(tool);
    let output = command
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| format!("{tool} could not run: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let reason = text
        .lines()
        .rev()
        .find(|line| line.contains("ERR"))
        .or(text.lines().rev().find(|line| !line.trim().is_empty()))
        .unwrap_or("it stopped without a message");
    Err(format!("{tool}: {}", reason.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decides() {
        let all = ["pnpm", "bun", "npm"];
        assert_eq!(decide(None, Some("npm"), None, &all), None);
        assert_eq!(decide(None, Some("yarn"), Some("bun"), &all), Some("yarn"));
        assert_eq!(decide(None, Some("npm"), Some("bun"), &all), Some("bun"));
        assert_eq!(
            decide(Some("npm"), Some("pnpm"), Some("bun"), &all),
            Some("npm")
        );
        assert_eq!(decide(None, None, None, &["pnpm", "npm"]), Some("pnpm"));
        assert_eq!(decide(None, None, None, &all), None);
        assert_eq!(decide(None, Some("npm"), None, &["npm"]), Some("npm"));
    }

    #[test]
    fn reads_the_project() {
        let root = std::env::temp_dir().join(format!("editar-packages-{}", std::process::id()));
        std::fs::create_dir_all(root.join("app")).unwrap();
        std::fs::write(root.join("yarn.lock"), "").unwrap();
        assert_eq!(lock(&root.join("app")), Some("yarn"));
        std::fs::write(
            root.join("app/package.json"),
            r#"{"packageManager":"pnpm@9.1.0"}"#,
        )
        .unwrap();
        assert_eq!(lock(&root.join("app")), Some("pnpm"));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
