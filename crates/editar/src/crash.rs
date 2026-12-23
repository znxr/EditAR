use std::path::PathBuf;

use gpui::{Context, PromptLevel, Window};
use regex::Regex;
use serde_json::{Value, json};

use crate::{avatar::encode, os, settings, workspace::Workspace, workspace::updates::PAGE};

fn place() -> PathBuf {
    settings::cache_dir().join("crash.json")
}

fn cleaned(text: &str) -> String {
    let home = os::home().to_string_lossy().into_owned();
    let text = if home.len() > 1 {
        text.replace(&home, "~")
    } else {
        text.to_string()
    };
    let quoted = Regex::new(r#"(?s)`.*`|".*"|'.*'"#).expect("valid pattern");
    let text = quoted.replace_all(&text, "…");
    text.chars().take(300).collect()
}

pub fn watch() {
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        usual(info);
        let message = info.payload_as_str().unwrap_or("no message");
        let at = info.location().map(|at| {
            let file = at.file().replace('\\', "/");
            let from = file.find("crates/").or(file.find("gpui-")).unwrap_or(0);
            format!("{}:{}", cleaned(&file[from..]), at.line())
        });
        let report = json!({ "message": cleaned(message), "at": at, "version": env!("CARGO_PKG_VERSION"), "pid": std::process::id() });
        std::fs::create_dir_all(settings::cache_dir()).ok();
        std::fs::write(place(), report.to_string()).ok();
    }));
}

pub fn left_well() {
    let own = read().is_some_and(|report| report["pid"] == std::process::id());
    if own {
        std::fs::remove_file(place()).ok();
    }
}

fn read() -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(place()).ok()?).ok()
}

fn written(report: &Value) -> String {
    format!(
        "EditAR {} on {} {} closed on its own.\n\n{}\nat {}\n\nWhat I was doing: ",
        report["version"].as_str().unwrap_or("?"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        report["message"].as_str().unwrap_or("?"),
        report["at"].as_str().unwrap_or("?"),
    )
}

impl Workspace {
    pub fn ask_about_crash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(report) = read() else {
            return;
        };
        std::fs::remove_file(place()).ok();
        if !settings::flag("crash_reports", cx) {
            return;
        }
        let text = written(&report);
        let about = format!(
            "You can tell the developers what happened. This is all it would say, and nothing is sent until you press Submit on GitHub:\n\n{}",
            text.trim_end_matches("\n\nWhat I was doing: ")
        );
        let answer = window.prompt(
            PromptLevel::Info,
            "EditAR closed unexpectedly last time",
            Some(&about),
            &["Open on GitHub", "Not now", "Don't ask again"],
            cx,
        );
        cx.spawn(async move |_, cx| {
            let answer = answer.await;
            cx.update(|cx| match answer {
                Ok(0) => {
                    let title = encode(&format!(
                        "Crash at {}",
                        report["at"].as_str().unwrap_or("?")
                    ));
                    cx.open_url(&format!(
                        "{PAGE}/issues/new?title={title}&body={}",
                        encode(&text)
                    ));
                }
                Ok(2) => settings::set("crash_reports", json!(false), cx),
                _ => {}
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_tells_what_you_write() {
        let text =
            "byte index 3 is not a char boundary; it is inside 'é' of `my secret\nand `more` text`";
        let clean = cleaned(text);
        assert!(
            clean.starts_with("byte index 3")
                && !clean.contains("secret")
                && !clean.contains("more")
        );
        let home = os::home().join("work").to_string_lossy().into_owned();
        assert_eq!(
            cleaned(&home),
            "~/work".replace('/', std::path::MAIN_SEPARATOR_STR)
        );
        assert!(!cleaned("left: \"my password\"").contains("password"));
    }
}
