use std::{path::PathBuf, time::Duration};

use gpui::{App, AppContext, Context, Entity, Task, Window};
use serde_json::{Value, json};

use super::{Debugger, Phase, launch};
use crate::{actions, language::rpc::Rpc, workspace::Workspace};

const STEPS: [(&str, &str); 4] = [
    ("continue", "continue"),
    ("over", "next"),
    ("into", "stepIn"),
    ("out", "stepOut"),
];
const LIMIT: usize = 120;

type Done = Result<String, String>;

enum At {
    Busy(&'static str),
    Running,
    Stopped(String, Rpc, u64),
    Ended,
}

impl Debugger {
    fn turn(&self) -> usize {
        self.session.as_ref().map_or(0, |session| session.turn)
    }

    fn at(&self) -> At {
        let Some(session) = &self.session else {
            return At::Ended;
        };
        match &session.phase {
            Phase::Starting(what) => At::Busy(what),
            Phase::Running => At::Running,
            Phase::Stopped(why) => match session.links.get(session.active) {
                Some(link) => At::Stopped(why.to_string(), link.rpc.clone(), session.thread),
                None => At::Running,
            },
        }
    }

    fn printed(&self) -> String {
        let from = self.lines.len().saturating_sub(40);
        let lines = self.lines.iter().skip(from);
        let lines: Vec<_> = lines.map(|line| line.text.to_string()).collect();
        lines.join("\n")
    }

    fn listed(&self) -> String {
        let all = self.breaks.iter().flat_map(|(path, list)| {
            list.iter().map(move |one| {
                let more = [("if", &one.condition), ("log", &one.log)];
                let more = more.iter().filter(|(_, text)| !text.is_empty());
                let more: String = more.map(|(word, text)| format!(" {word} {text}")).collect();
                let refused = if one.refused { " (not reachable)" } else { "" };
                format!("{}:{}{more}{refused}", path.display(), one.line + 1)
            })
        });
        all.collect::<Vec<_>>().join("\n")
    }
}

async fn describe(rpc: Rpc, thread: u64) -> String {
    let params = json!({ "threadId": thread, "startFrame": 0, "levels": 20 });
    let stack = rpc.request("stackTrace", params).await.unwrap_or_default();
    let frames = stack["stackFrames"].as_array().cloned().unwrap_or_default();
    let mut out = String::from("Stack:\n");
    for frame in &frames {
        let path = frame["source"]["path"].as_str().unwrap_or("?");
        let name = frame["name"].as_str().unwrap_or("?");
        out.push_str(&format!("  {name} at {path}:{}\n", frame["line"]));
    }
    let known = |frame: &&Value| {
        let path = frame["source"]["path"].as_str();
        path.is_some_and(|path| PathBuf::from(path).is_file())
    };
    let Some(frame) = frames.iter().find(known).or(frames.first()) else {
        return out;
    };
    let scopes = rpc.request("scopes", json!({ "frameId": frame["id"] }));
    let scopes = scopes.await.unwrap_or_default();
    for scope in scopes["scopes"].as_array().into_iter().flatten() {
        if scope["expensive"] == true || scope["name"] == "Registers" {
            continue;
        }
        out.push_str(&format!(
            "{}:\n",
            scope["name"].as_str().unwrap_or("Values")
        ));
        let params = json!({ "variablesReference": scope["variablesReference"] });
        let values = rpc.request("variables", params).await.unwrap_or_default();
        for value in values["variables"]
            .as_array()
            .into_iter()
            .flatten()
            .take(60)
        {
            let text: String = value["value"]
                .as_str()
                .unwrap_or_default()
                .chars()
                .take(300)
                .collect();
            out.push_str(&format!(
                "  {} = {text}\n",
                value["name"].as_str().unwrap_or("?")
            ));
        }
    }
    out
}

fn report(debugger: Entity<Debugger>, after: Option<usize>, cx: &mut App) -> Task<Done> {
    cx.spawn(async move |cx| {
        let read = |cx: &mut gpui::AsyncApp| {
            debugger.update(cx, |debugger, _| {
                (debugger.at(), debugger.turn(), debugger.printed(), debugger.listed())
            })
        };
        let mut tries = 0;
        loop {
            let (at, turn, printed, listed) = read(cx).map_err(|error| error.to_string())?;
            let settled = match &at {
                At::Stopped(..) => after.is_none_or(|after| turn != after),
                At::Ended => tries > 3 || after.is_none(),
                _ => after.is_none(),
            };
            tries += 1;
            if !settled && tries < LIMIT * 5 {
                cx.background_executor().timer(Duration::from_millis(200)).await;
                continue;
            }
            let status = match at {
                At::Busy(what) => format!("Starting: {what}"),
                At::Running => "The program is running and has not stopped at a breakpoint. Use debug_state later, or pause it.".into(),
                At::Ended => "No program is being debugged. If you just started one, it has ended.".into(),
                At::Stopped(why, rpc, thread) => format!("{why}\n{}", describe(rpc, thread).await),
            };
            let none = |text: String| if text.is_empty() { "none".into() } else { text };
            return Ok(format!(
                "{status}\n\nBreakpoints:\n{}\n\nLast output:\n{}",
                none(listed),
                none(printed)
            ));
        }
    })
}

impl Workspace {
    pub fn use_debugger(
        &mut self,
        name: &str,
        args: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Done> {
        let debugger = self.debugger.clone();
        let line = args["line"].as_u64().unwrap_or(0) as usize;
        let text = |key: &str| {
            args[key]
                .as_str()
                .filter(|text| !text.is_empty())
                .map(str::to_string)
        };
        let path = text("path").map(|path| self.locate(&path));
        if let Some(path) = path.as_ref().filter(|path| !path.is_file()) {
            return Task::ready(Err(format!("{} does not exist", path.display())));
        }
        match name {
            "debug_state" => report(debugger, None, cx),
            "debug_breakpoint" => {
                let (Some(path), 1..) = (path, line) else {
                    return Task::ready(Err("path and line are required".into()));
                };
                if !super::can_break(&path) {
                    return Task::ready(Err("EditAR cannot debug this kind of file".into()));
                }
                debugger.update(cx, |debugger, cx| {
                    let line = line - 1;
                    let known = debugger.breaks_in(&path).iter().any(|one| one.line == line);
                    if args["remove"] == true {
                        if known {
                            debugger.toggle_break(&path, line, cx);
                        }
                        return;
                    }
                    let (condition, log) = (text("condition"), text("log"));
                    debugger.change_break(
                        &path,
                        line,
                        |one| {
                            one.condition = condition.unwrap_or_default();
                            one.log = log.unwrap_or_default();
                            one.off = false;
                        },
                        cx,
                    );
                });
                Task::ready(Ok(format!("Breakpoints:\n{}", debugger.read(cx).listed())))
            }
            "debug_start" => {
                if debugger.read(cx).is_active() {
                    return Task::ready(Err(
                        "A program is already being debugged. Stop it first with debug_step."
                            .into(),
                    ));
                }
                let after = debugger.read(cx).turn();
                if let Err(issue) =
                    self.debug_for_agent(path, text("test"), text("configuration"), window, cx)
                {
                    return Task::ready(Err(issue));
                }
                report(debugger, Some(after), cx)
            }
            "debug_step" => {
                let action = text("action").unwrap_or_default();
                let after = debugger.read(cx).turn();
                let stopped = debugger.read(cx).is_stopped();
                let step = STEPS.iter().find(|(name, _)| *name == action);
                match (action.as_str(), step) {
                    ("stop", _) => {
                        debugger.update(cx, |debugger, cx| debugger.close(cx));
                        return Task::ready(Ok("Stopped".into()));
                    }
                    ("pause", _) => debugger.update(cx, |debugger, cx| debugger.pause(cx)),
                    ("to", _) if stopped && line > 0 && path.is_some() => {
                        let path = path.unwrap_or_default();
                        debugger.update(cx, |debugger, cx| debugger.run_to(&path, line - 1, cx))
                    }
                    (_, Some((_, step))) if stopped => {
                        debugger.update(cx, |debugger, cx| debugger.go(step, cx))
                    }
                    (_, Some(_)) => return Task::ready(Err("The program is not paused".into())),
                    _ => {
                        return Task::ready(Err(
                            "Unknown action, or path and line are missing".into()
                        ));
                    }
                }
                report(debugger, Some(after), cx)
            }
            _ => {
                let expression = text("expression").unwrap_or_default();
                let here = debugger
                    .read(cx)
                    .here()
                    .filter(|_| debugger.read(cx).is_stopped());
                let Some((rpc, frame)) = here else {
                    return Task::ready(Err("The program is not paused".into()));
                };
                cx.background_spawn(async move {
                    let params =
                        json!({ "expression": expression, "frameId": frame, "context": "watch" });
                    let reply = rpc.request("evaluate", params).await?;
                    Ok(reply["result"].as_str().unwrap_or_default().to_string())
                })
            }
        }
    }

    fn debug_for_agent(
        &mut self,
        path: Option<PathBuf>,
        test: Option<String>,
        configuration: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let root = self.root.clone().ok_or("No project is open")?;
        if !crate::trust::allows(&root) {
            return Err(crate::trust::BLOCKED.into());
        }
        if let Some(name) = configuration {
            let launch = launch::configured(&root, &name, path.as_deref())?;
            self.debug(launch, cx);
            return Ok(());
        }
        if let (Some(path), Some(test)) = (&path, test) {
            let text = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
            let mut found = crate::tests::find::read(path, &text).into_iter();
            let found = found
                .find(|one| one.name == test)
                .ok_or("There is no test with that name in that file")?;
            self.tests.update(cx, |tests, cx| {
                tests.launch(path, &found.group, &found.name, cx)
            });
            return Ok(());
        }
        let actions = match &path {
            Some(path) => actions::for_file(path, &root, cx),
            None => {
                let all = actions::project(&root, None, cx).into_iter();
                all.flat_map(|(_, actions)| actions).collect()
            }
        };
        match actions.iter().find(|action| action.debug) {
            Some(action) => action.start(window, cx),
            None => {
                let names = launch::names(&root).join(", ");
                return Err(format!(
                    "Nothing to debug there. Give a path, a path and a test, or a configuration of launch.json: {names}"
                ));
            }
        }
        Ok(())
    }
}
