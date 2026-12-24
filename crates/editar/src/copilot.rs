use std::time::Duration;

use futures::{StreamExt, channel::mpsc::UnboundedReceiver};
use gpui::{
    AnyElement, App, AppContext, AsyncApp, ClipboardItem, Context, Entity, Global, Task, WeakEntity,
};
use ropey::Rope;
use serde_json::{Value, json};
use ui::prelude::*;

use crate::{
    agent::agents::{self, Install},
    language::rpc::{Framing, Incoming, Rpc},
    settings,
};

pub const AGENT: &str = "GitHub Copilot";
const KEEP: usize = 20;

#[derive(Clone, PartialEq, Debug)]
pub enum State {
    Off,
    Starting,
    SignedOut,
    Waiting(SharedString),
    Ready(SharedString),
    Failed(SharedString),
}

pub struct Copilot {
    rpc: Option<Rpc>,
    pub state: State,
    open: Vec<(String, usize)>,
    quota: Value,
    pub installed: bool,
    pub last: SharedString,
}

struct Shared(Entity<Copilot>);

impl Global for Shared {}

pub fn shared(cx: &mut App) -> Entity<Copilot> {
    if let Some(shared) = cx.try_global::<Shared>() {
        return shared.0.clone();
    }
    let entity = cx.new(|cx| {
        cx.observe_global::<agents::Installs>(|this: &mut Copilot, cx| {
            this.installed = agents::command(AGENT, cx).is_some();
            cx.notify();
        })
        .detach();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            this.update(cx, |this: &mut Copilot, cx| {
                if is_on(cx) {
                    this.start(cx);
                }
            })
            .ok();
        })
        .detach();
        Copilot {
            rpc: None,
            state: State::Off,
            open: Vec::new(),
            quota: Value::Null,
            installed: agents::command(AGENT, cx).is_some(),
            last: "Nothing asked yet".into(),
        }
    });
    cx.set_global(Shared(entity.clone()));
    entity
}

pub fn is_on(cx: &App) -> bool {
    settings::flag("ai", cx) && settings::text("ai_completion", cx) != "Off"
}

impl Copilot {
    pub fn start(&mut self, cx: &mut Context<Self>) {
        if self.rpc.is_some() || self.state == State::Starting {
            return;
        }
        let Some(mut command) = agents::command(AGENT, cx) else {
            return;
        };
        for part in &mut command {
            if part == "--acp" {
                *part = "--stdio".into();
            }
        }
        self.state = State::Starting;
        self.open.clear();
        cx.notify();
        match Rpc::spawn(&command, &crate::os::home(), Framing::Header) {
            Ok((rpc, events)) => {
                self.rpc = Some(rpc.clone());
                Self::listen(events, rpc.clone(), cx);
                Self::greet(rpc, cx);
            }
            Err(error) => self.state = State::Failed(error.to_string().into()),
        }
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        (self.rpc, self.state, self.quota) = (None, State::Off, Value::Null);
        self.open.clear();
        cx.notify();
    }

    fn greet(rpc: Rpc, cx: &mut Context<Self>) {
        let about = json!({ "name": "EditAR", "version": env!("CARGO_PKG_VERSION") });
        let hello = rpc.request(
            "initialize",
            json!({
                "processId": std::process::id(),
                "workspaceFolders": [],
                "capabilities": { "workspace": { "workspaceFolders": true }, "window": { "showDocument": { "support": true } } },
                "initializationOptions": { "editorInfo": about, "editorPluginInfo": about },
            }),
        );
        cx.spawn(async move |this, cx| {
            if hello.await.is_err() {
                return;
            }
            rpc.notify("initialized", json!({}));
            rpc.notify(
                "workspace/didChangeConfiguration",
                json!({ "settings": { "telemetry": { "telemetryLevel": "off" } } }),
            );
            Self::check(&this, &rpc, cx).await;
        })
        .detach();
    }

    async fn check(this: &WeakEntity<Self>, rpc: &Rpc, cx: &mut AsyncApp) {
        let found = rpc.request("checkStatus", json!({})).await;
        this.update(cx, |this, cx| {
            this.learn(&found.unwrap_or_default());
            this.count(cx);
            cx.notify();
        })
        .ok();
    }

    pub fn count(&mut self, cx: &mut Context<Self>) {
        let Some(rpc) = self
            .rpc
            .clone()
            .filter(|_| matches!(self.state, State::Ready(_)))
        else {
            return;
        };
        cx.spawn(async move |this, cx| {
            if let Ok(found) = rpc.request("checkQuota", json!({})).await {
                this.update(cx, |this, cx| {
                    this.quota = found;
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    pub fn about(&self) -> String {
        match &self.state {
            _ if !self.installed => "Not installed".into(),
            State::Off => "Not connected".into(),
            State::Starting => "Connecting…".into(),
            State::SignedOut => "Signed out".into(),
            State::Waiting(code) => format!("Waiting for the code {code}"),
            State::Ready(user) => {
                let plan = match self.quota["copilotPlan"].as_str().unwrap_or_default() {
                    "free" => "Free plan",
                    "individual" => "Pro plan",
                    "individual_pro" => "Pro+ plan",
                    "business" => "Business plan",
                    "enterprise" => "Enterprise plan",
                    _ => "",
                };
                [user.as_ref(), plan]
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ")
            }
            State::Failed(error) => error.to_string(),
        }
    }

    pub fn usage(&self) -> Vec<(&'static str, String)> {
        let mut rows: Vec<_> = [
            ("Code suggestions", "completions"),
            ("Chat", "chat"),
            ("Premium requests", "premiumInteractions"),
        ]
        .into_iter()
        .filter_map(|(label, key)| {
            let one = &self.quota[key];
            let left = one["percentRemaining"].as_f64()?;
            let used = if one["unlimited"] == true {
                "Unlimited".into()
            } else {
                format!("{:.0}% used", (100. - left).clamp(0., 100.))
            };
            Some((label, used))
        })
        .collect();
        let reset = self.quota["resetDate"].as_str().unwrap_or_default();
        if let Some(day) = reset.get(..10).filter(|_| !rows.is_empty()) {
            rows.push(("Resets on", day.into()));
        }
        rows
    }

    fn learn(&mut self, found: &Value) {
        let user = found["user"].as_str().unwrap_or_default().to_string();
        self.state = match found["status"].as_str().unwrap_or_default() {
            "OK" | "MaybeOk" | "AlreadySignedIn" => State::Ready(user.into()),
            "NotAuthorized" => State::Failed("This account has no access to Copilot.".into()),
            _ if matches!(self.state, State::Waiting(_)) => return,
            _ => State::SignedOut,
        };
    }

    fn listen(mut events: UnboundedReceiver<Incoming>, rpc: Rpc, cx: &mut Context<Self>) {
        let weak = rpc.downgrade();
        drop(rpc);
        cx.spawn(async move |this, cx| {
            while let Some(event) = events.next().await {
                let Ok(rpc) =
                    this.read_with(cx, |this, _| this.rpc.clone().filter(|rpc| rpc.is(&weak)))
                else {
                    return;
                };
                let Some(rpc) = rpc else {
                    return;
                };
                match event {
                    Incoming::Request { id, method, params } => {
                        if method == "window/showDocument" {
                            let url = params["uri"].as_str().unwrap_or_default().to_string();
                            cx.update(|cx| crate::os::browse(&url, cx)).ok();
                        }
                        let wanted = params["items"].as_array().map_or(0, Vec::len);
                        rpc.respond(
                            id,
                            Ok(match method.as_str() {
                                "window/showDocument" => json!({ "success": true }),
                                "workspace/configuration" => json!(vec![Value::Null; wanted]),
                                _ => Value::Null,
                            }),
                        );
                    }
                    Incoming::Notification { method, .. } if method == "didChangeStatus" => {
                        Self::check(&this, &rpc, cx).await;
                    }
                    Incoming::Notification { method, params }
                        if method == "copilot/quotaChange" =>
                    {
                        this.update(cx, |this, cx| {
                            for (from, to) in [
                                ("completions", "completions"),
                                ("chat", "chat"),
                                ("premium_interactions", "premiumInteractions"),
                            ] {
                                if this.quota.is_object() && params[from].is_object() {
                                    this.quota[to] = params[from].clone();
                                }
                            }
                            cx.notify();
                        })
                        .ok();
                    }
                    Incoming::Closed(errors) => {
                        let last = errors.trim().lines().last().unwrap_or("It stopped");
                        let last = SharedString::from(last.to_string());
                        this.update(cx, |this, cx| {
                            (this.rpc, this.state) = (None, State::Failed(last));
                            cx.notify();
                        })
                        .ok();
                    }
                    _ => {}
                }
            }
        })
        .detach();
    }

    pub fn sign_in(&mut self, cx: &mut Context<Self>) {
        let Some(rpc) = self.rpc.clone() else {
            return self.start(cx);
        };
        cx.spawn(async move |this, cx| {
            let found = rpc.request("signIn", json!({})).await;
            let code = found
                .as_ref()
                .ok()
                .and_then(|found| found["userCode"].as_str());
            let command = found.as_ref().map(|found| found["command"].clone());
            this.update(cx, |this, cx| {
                match (&found, code) {
                    (_, Some(code)) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(code.into()));
                        this.state = State::Waiting(code.to_string().into());
                    }
                    (Ok(found), None) => this.learn(found),
                    (Err(error), None) => this.state = State::Failed(error.clone().into()),
                }
                cx.notify();
            })
            .ok();
            if let (Some(_), Ok(command)) = (code, command) {
                let ended = rpc.request("workspace/executeCommand", command).await;
                if ended.is_err() {
                    this.update(cx, |this, _| this.state = State::SignedOut)
                        .ok();
                }
                Self::check(&this, &rpc, cx).await;
            }
        })
        .detach();
    }

    pub fn sign_out(&mut self, cx: &mut Context<Self>) {
        if let Some(rpc) = &self.rpc {
            let done = rpc.request("signOut", json!({}));
            cx.spawn(async move |this, cx| {
                let _ = done.await;
                this.update(cx, |this, cx| {
                    (this.state, this.quota) = (State::SignedOut, Value::Null);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    pub fn leave(&mut self, cx: &mut Context<Self>) -> Task<()> {
        self.start(cx);
        cx.spawn(async move |this, cx| {
            let wait = |tenths: u64| {
                cx.background_executor()
                    .timer(Duration::from_millis(100 * tenths))
            };
            for _ in 0..100 {
                let starting = this.read_with(cx, |this, _| this.state == State::Starting);
                if !starting.unwrap_or(false) {
                    break;
                }
                wait(1).await;
            }
            let rpc = this.read_with(cx, |this, _| this.rpc.clone());
            if let Ok(Some(rpc)) = rpc {
                let done = rpc.request("signOut", json!({}));
                futures::future::select(std::pin::pin!(done), std::pin::pin!(wait(50))).await;
            }
            this.update(cx, |this, cx| this.stop(cx)).ok();
        })
    }

    pub fn notify(&self, method: &str, params: Value) {
        if let Some(rpc) = &self.rpc {
            rpc.notify(method, params);
        }
    }

    pub fn run(&self, command: &Value) {
        if let Some(rpc) = self.rpc.as_ref().filter(|_| command.is_object()) {
            drop(rpc.request("workspace/executeCommand", command.clone()));
        }
    }

    pub fn suggest(
        &mut self,
        (uri, language): (String, &str),
        (rope, version): (&Rope, usize),
        mut params: Value,
        cx: &mut Context<Self>,
    ) -> Option<impl Future<Output = Result<Value, String>> + use<>> {
        self.start(cx);
        let rpc = self
            .rpc
            .clone()
            .filter(|_| matches!(self.state, State::Ready(_)))?;
        let close = |uri: &str| {
            rpc.notify(
                "textDocument/didClose",
                json!({ "textDocument": { "uri": uri } }),
            )
        };
        let at = self.open.iter().position(|(open, _)| *open == uri);
        let known = at.map(|at| self.open.remove(at).1);
        match known {
            Some(known) if known == version => {}
            Some(known) if known < version => rpc.notify(
                "textDocument/didChange",
                json!({ "textDocument": { "uri": uri, "version": version }, "contentChanges": [{ "text": rope.to_string() }] }),
            ),
            _ => {
                if known.is_some() {
                    close(&uri);
                }
                rpc.notify(
                    "textDocument/didOpen",
                    json!({ "textDocument": { "uri": uri, "languageId": language, "version": version, "text": rope.to_string() } }),
                );
            }
        }
        self.open.push((uri.clone(), version));
        if self.open.len() > KEEP {
            close(&self.open.remove(0).0);
        }
        params["textDocument"] = json!({ "uri": uri, "version": version });
        let reply = rpc.request("textDocument/inlineCompletion", params);
        let timer = cx.background_executor().timer(Duration::from_secs(10));
        Some(async move {
            let (reply, timer) = (std::pin::pin!(reply), std::pin::pin!(timer));
            match futures::future::select(reply, timer).await {
                futures::future::Either::Left((reply, _)) => reply,
                _ => Err("It took too long".into()),
            }
        })
    }
}

pub fn render(cx: &mut App) -> (String, AnyElement) {
    let copilot = shared(cx);
    let install = agents::state(AGENT, cx);
    let button =
        |id: &'static str, text: &'static str| Button::new(id, text).size(ButtonSize::Compact);
    let own = |change: fn(&mut Copilot, &mut Context<Copilot>)| {
        let copilot = copilot.clone();
        move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| copilot.update(cx, change)
    };
    let (detail, control) = match (&install, copilot.read(cx).state.clone()) {
        (Install::Removing, _) => ("Signing out and removing it…".into(), None),
        (Install::Running, _) => ("Installing the official server of GitHub…".into(), None),
        (Install::Failed(error), _) if agents::command(AGENT, cx).is_none() => (
            error.lines().last().unwrap_or_default().to_string(),
            Some(
                button("copilot-install", "Try again")
                    .on_click(|_, _, cx| agents::install(AGENT, cx))
                    .into_any_element(),
            ),
        ),
        (Install::Missing, _) => (
            "Uses your Copilot account, also the free one. EditAR downloads the official server of GitHub once, about 95 MB.".into(),
            Some(
                button("copilot-install", "Install")
                    .style(ButtonStyle::Filled)
                    .icon(IconName::Download)
                    .on_click(|_, _, cx| agents::install(AGENT, cx))
                    .into_any_element(),
            ),
        ),
        (_, State::Off) => (
            "Installed. Connect to sign in.".into(),
            Some(button("copilot-start", "Connect").on_click(own(Copilot::start)).into_any_element()),
        ),
        (_, State::Starting) => ("Connecting…".into(), None),
        (_, State::SignedOut) => (
            "Sign in with your GitHub account. EditAR never sees your password.".into(),
            Some(
                button("copilot-in", "Sign in")
                    .style(ButtonStyle::Filled)
                    .on_click(own(Copilot::sign_in))
                    .into_any_element(),
            ),
        ),
        (_, State::Waiting(code)) => (
            "Paste this code in the page that opened. It is already copied.".into(),
            Some(
                h_flex()
                    .gap_3()
                    .child(Label::new(code).mono().semibold().color(Color::Accent))
                    .child(button("copilot-again", "Open again").on_click(own(Copilot::sign_in)))
                    .into_any_element(),
            ),
        ),
        (_, State::Ready(user)) => (
            if user.is_empty() {
                "Signed in.".into()
            } else {
                format!("Signed in as {user}.")
            },
            Some(button("copilot-out", "Sign out").on_click(own(Copilot::sign_out)).into_any_element()),
        ),
        (_, State::Failed(error)) => (
            error.to_string(),
            Some(
                button("copilot-retry", "Try again")
                    .on_click(own(|this, cx| {
                        this.stop(cx);
                        this.start(cx);
                    }))
                    .into_any_element(),
            ),
        ),
    };
    (detail, control.unwrap_or_else(|| div().into_any_element()))
}
