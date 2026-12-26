use super::*;

impl Workspace {
    pub fn run_custom(&mut self, custom: Custom, window: &mut Window, cx: &mut Context<Self>) {
        if custom.confirm {
            let answer = window.prompt(
                PromptLevel::Info,
                &format!("Run “{}”?", custom.name),
                Some(&custom.run),
                &["Run", "Cancel"],
                cx,
            );
            return cx
                .spawn_in(window, async move |this, cx| {
                    if answer.await == Ok(0) {
                        this.update_in(cx, |this, window, cx| this.run_now(custom, window, cx))
                            .ok();
                    }
                })
                .detach();
        }
        self.run_now(custom, window, cx);
    }

    pub(super) fn run_now(&mut self, custom: Custom, window: &mut Window, cx: &mut Context<Self>) {
        let editor = self.active_editor();
        let path = self.active_path(cx);
        let root = self.near_root().map(|root| root.to_path_buf());
        let selection = editor
            .as_ref()
            .and_then(|editor| editor.read(cx).selected_text());
        let shown = |path: Option<&Path>| path.map(|path| path.to_string_lossy().into_owned());
        let slots = [
            ("{file}", shown(path.as_deref()), "Open a file first"),
            (
                "{name}",
                path.as_deref()
                    .and_then(Path::file_name)
                    .map(|name| name.to_string_lossy().into_owned()),
                "Open a file first",
            ),
            (
                "{folder}",
                shown(path.as_deref().and_then(Path::parent)),
                "Open a file first",
            ),
            ("{project}", shown(root.as_deref()), "Open a project first"),
            (
                "{line}",
                editor
                    .as_ref()
                    .map(|editor| editor.read(cx).position().0.to_string()),
                "Open a file first",
            ),
            ("{selection}", selection, "Select some text first"),
            (
                "{branch}",
                Some(self.git.read(cx).status.branch.clone()).filter(|branch| !branch.is_empty()),
                "This project has no Git branch",
            ),
        ];
        if let Some((.., issue)) = slots
            .iter()
            .find(|(name, value, _)| custom.run.contains(name) && value.is_none())
        {
            return self.toast(
                format!("{}: {}", custom.name, issue.to_lowercase()),
                true,
                cx,
            );
        }
        let slots: Vec<_> = slots
            .into_iter()
            .map(|(name, value, _)| (name, value.unwrap_or_default()))
            .collect();
        let text = match commands::fill(&custom.run, &custom.kind, &slots) {
            Ok(text) => text,
            Err(issue) => return self.toast(format!("{}: {issue}", custom.name), true, cx),
        };
        let text = match root.as_deref() {
            Some(root) if ["terminal", "background"].contains(&custom.kind.as_str()) => {
                commands::from_here(text, root)
            }
            _ => text,
        };
        match custom.kind.as_str() {
            "terminal" => self.run_in_terminal(Some(custom.name), text, root, window, cx),
            "agent" => {
                if !self.right {
                    self.toggle_agent(window, cx);
                }
                if self.right {
                    self.agent.update(cx, |agent, cx| agent.ask(text, cx));
                }
            }
            "open" if text.contains("://") => cx.open_url(&text),
            "open" => {
                let path = root.unwrap_or_default().join(text);
                if path.is_file() {
                    self.open(path, None, window, cx)
                } else {
                    self.toast(format!("{} does not exist", path.display()), true, cx)
                }
            }
            "editar" => {
                let known = self.built_in(cx);
                for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
                    match known
                        .iter()
                        .find(|entry| entry.title.eq_ignore_ascii_case(line))
                    {
                        Some(entry) => (entry.run)(self, window, cx),
                        None => {
                            return self.toast(
                                format!("There is no command called “{line}”"),
                                true,
                                cx,
                            );
                        }
                    }
                }
            }
            _ => {
                let name = custom.name;
                let work = git::query(cx, move || {
                    let script = crate::os::script(&text);
                    crate::guard::command(script[0])
                        .args(&script[1..])
                        .current_dir(root.unwrap_or_else(|| "/".into()))
                        .stdin(std::process::Stdio::null())
                        .output()
                });
                cx.spawn(async move |this, cx| {
                    let outcome = work.await;
                    this.update(cx, |this, cx| {
                        let (good, text) = match outcome {
                            Ok(output) => (
                                output.status.success(),
                                String::from_utf8_lossy(
                                    if output.status.success() || output.stderr.is_empty() {
                                        &output.stdout
                                    } else {
                                        &output.stderr
                                    },
                                )
                                .into_owned(),
                            ),
                            Err(error) => (false, error.to_string()),
                        };
                        let last = text
                            .lines()
                            .rev()
                            .find(|line| !line.trim().is_empty())
                            .map(|line| line.trim().chars().take(200).collect::<String>());
                        this.toast(
                            format!(
                                "{name}: {}",
                                last.unwrap_or(if good {
                                    "done".into()
                                } else {
                                    "it failed".into()
                                })
                            ),
                            !good,
                            cx,
                        );
                    })
                    .ok();
                })
                .detach();
            }
        }
    }

    pub fn ask_agent(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.right {
            self.toggle_agent(window, cx);
        }
        self.mate = None;
        self.agent.update(cx, |agent, cx| agent.ask(text, cx));
    }

    pub fn open_hunt(
        &mut self,
        folder: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<HuntView> {
        let mut items = self.items.iter().enumerate();
        let known = items.find_map(|(ix, item)| match item {
            Item::Hunt(view) if view.read(cx).folder == folder => Some((ix, view.clone())),
            _ => None,
        });
        if let Some((ix, view)) = known {
            self.activate(ix, window, cx);
            return view;
        }
        let view = cx.new(|cx| HuntView::new(folder, cx));
        self.add(Item::Hunt(view.clone()), window, cx);
        view
    }

    pub fn run_in_terminal(
        &mut self,
        name: Option<String>,
        command: String,
        cwd: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.bottom = true;
        self.dock = Dock::Terminal;
        self.terminals.update(cx, |terminals, cx| {
            terminals.open(name, None, cwd, Some(command), window, cx)
        });
        cx.notify();
    }

    pub fn sign_in_agent(
        &mut self,
        name: String,
        mut line: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.bottom = true;
        self.dock = Dock::Terminal;
        let profile = Profile {
            name: format!("Sign in to {name}"),
            program: line.remove(0),
            args: line,
        };
        let view = self.terminals.update(cx, |terminals, cx| {
            let (title, home) = (Some(profile.name.clone()), Some(crate::os::home()));
            terminals.open(title, Some(profile), home, None, window, cx)
        });
        if let Some(view) = view {
            cx.subscribe(&view, |this, _, event, cx| {
                if matches!(event, TerminalEvent::Closed) {
                    this.agent.update(cx, |agent, cx| agent.signed_in(cx));
                }
            })
            .detach();
        }
        cx.notify();
    }

    pub fn open_profile(&mut self, profile: Profile, window: &mut Window, cx: &mut Context<Self>) {
        self.bottom = true;
        self.dock = Dock::Terminal;
        self.terminals.update(cx, |terminals, cx| {
            terminals.open(
                Some(profile.name.clone()),
                Some(profile),
                None,
                None,
                window,
                cx,
            )
        });
        cx.notify();
    }

    pub fn open_terminal_at(
        &mut self,
        folder: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.bottom = true;
        self.dock = Dock::Terminal;
        self.terminals.update(cx, |terminals, cx| {
            terminals.open(None, None, Some(folder), None, window, cx)
        });
        cx.notify();
    }

    pub(super) fn find_assigned(&mut self, cx: &App) {
        self.assigned = commands::all(self.root.as_deref(), cx)
            .iter()
            .filter(|(one, _)| !one.button.is_empty())
            .map(|(one, _)| actions::assigned(one))
            .collect();
    }

    pub(super) fn find_runs(&mut self, cx: &App) {
        self.find_assigned(cx);
        let path = self.active_path(cx);
        let found = self
            .active_editor()
            .and(self.active_actions(cx))
            .unwrap_or_default();
        self.runs = (path.clone(), Rc::new(found));
        let near = self
            .near_root()
            .filter(|root| path.as_ref().is_none_or(|path| path.starts_with(root)));
        let Some(root) = near.or(self.root.clone()) else {
            self.project_runs = Rc::default();
            return;
        };
        let found = actions::project(&root, path.as_deref(), cx);
        self.scattered = found.len() > 1
            && !found.iter().any(|(place, _)| {
                **place == *root || path.as_ref().is_some_and(|path| path.starts_with(place))
            });
        self.project_runs = Rc::new(found);
    }

    pub(super) fn run_file(
        &mut self,
        action: &actions::FileAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(editor) = self
            .active_editor()
            .filter(|editor| editor.read(cx).path.is_some() && editor.read(cx).buffer.is_dirty())
        {
            if editor.read(cx).changed_on_disk() {
                return self.save(&editor, window, cx);
            }
            editor.update(cx, |editor, cx| editor.write(cx));
        }
        action.start(window, cx);
    }

    pub fn debug(&mut self, launch: debug::Launch, cx: &mut Context<Self>) {
        if !crate::trust::allows(&launch.cwd) {
            return self.toast(crate::trust::BLOCKED, true, cx);
        }
        self.debugger
            .update(cx, |debugger, cx| debugger.start(launch, cx));
    }

    pub(super) fn debug_or_go_on(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let debugger = self.debugger.read(cx);
        if debugger.is_active() {
            let stopped = debugger.is_stopped();
            return self.debugger.update(cx, |debugger, cx| {
                if stopped {
                    debugger.go("continue", cx)
                } else {
                    debugger.pause(cx)
                }
            });
        }
        let Some(root) = self.near_root() else {
            return self.start(Wanted::Debug, window, cx);
        };
        let mut names = debug::names(&root);
        if let Some(last) = &debugger.chosen {
            names.sort_by_key(|name| name != last);
        }
        match names.as_slice() {
            [] => self.start(Wanted::Debug, window, cx),
            [name] => self.debug_configured(&root, name, cx),
            _ => {
                let entries = names.into_iter().map(|name| {
                    let root = root.clone();
                    Entry::new(
                        IconName::Bug,
                        name.clone(),
                        "launch.json",
                        move |this, _, cx| this.debug_configured(&root, &name, cx),
                    )
                });
                self.pick("What to debug".into(), entries.collect(), window, cx)
            }
        }
    }

    fn debug_configured(&mut self, root: &Path, name: &str, cx: &mut Context<Self>) {
        let file = self.active_path(cx);
        self.debugger
            .update(cx, |debugger, _| debugger.chosen = Some(name.into()));
        match debug::configured(root, name, file.as_deref()) {
            Ok(launch) => self.debug(launch, cx),
            Err(issue) => self.toast(format!("{name}: {issue}"), true, cx),
        }
    }

    pub(super) fn run_tests(
        &mut self,
        scope: impl FnOnce(&Self, &App) -> Option<Scope>,
        cover: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(scope) = scope(self, cx) else {
            return self.toast("There is no test here", false, cx);
        };
        let dirty = self.active_editor().filter(|editor| {
            let editor = editor.read(cx);
            editor.path.is_some() && editor.buffer.is_dirty() && !editor.changed_on_disk()
        });
        if let Some(editor) = dirty {
            editor.update(cx, |editor, cx| editor.write(cx));
        }
        self.tests
            .update(cx, |tests, cx| tests.start(scope, cover, cx));
    }

    pub(super) fn nearest_test(&self, cx: &App) -> Option<Scope> {
        let editor = self.active_editor()?;
        let editor = editor.read(cx);
        let text = editor.buffer.rope.to_string();
        let line = editor.position().0 - 1;
        self.tests
            .read(cx)
            .nearest(editor.path.as_ref()?, &text, line)
    }

    pub(super) fn on_tests(
        &mut self,
        _: &Entity<Tests>,
        event: &TestEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TestEvent::Started => {
                self.bottom = true;
                self.dock = Dock::Tests;
                cx.notify();
            }
            TestEvent::Message(text, error) => self.toast(text.clone(), *error, cx),
            TestEvent::Hunt(folder, command, kept) => {
                let view = self.open_hunt(folder.clone(), window, cx);
                view.update(cx, |view, cx| {
                    view.prepare(command.clone(), kept.as_deref(), cx)
                });
            }
            TestEvent::Debug(launch) => self.debug(launch.clone(), cx),
        }
    }

    pub(super) fn edit_breakpoint(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, line, _)) = self.spot(cx).filter(|(path, ..)| debug::can_break(path))
        else {
            return;
        };
        let known = self.debugger.read(cx).breaks_in(&path).iter();
        let text = known
            .filter(|one| one.line == line - 1)
            .map(|one| one.condition.clone())
            .next()
            .unwrap_or_default();
        self.ask(
            "Stop only when this is true",
            &text,
            window,
            cx,
            move |text, this, _, cx| {
                this.debugger.update(cx, |debugger, cx| {
                    debugger.change_break(&path, line - 1, |one| one.condition = text, cx)
                })
            },
        );
    }

    pub(super) fn on_debug(
        &mut self,
        debugger: &Entity<Debugger>,
        event: &DebugEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            DebugEvent::Started => {
                self.bottom = true;
                self.dock = Dock::Debug;
            }
            DebugEvent::Halted(path, line) => {
                self.bottom = true;
                self.dock = Dock::Debug;
                let held = window
                    .focused(cx)
                    .filter(|held| debugger.read(cx).focus.iter().any(|focus| focus == held));
                self.open(path.clone(), Some(Target::Line(*line, 1)), window, cx);
                if let Some(held) = held {
                    window.focus(&held);
                }
                if !window.is_window_active() {
                    window.activate_window();
                }
            }
            DebugEvent::Ended => {}
            DebugEvent::Message(text, error) => self.toast(text.clone(), *error, cx),
            DebugEvent::Terminal(name, folder, command) => self.run_in_terminal(
                Some(name.clone()),
                command.clone(),
                Some(folder.clone()),
                window,
                cx,
            ),
            DebugEvent::Choose(launch, programs) => {
                let entries = programs.iter().map(|program| {
                    let name = program.file_name().unwrap_or_default().to_string_lossy();
                    let mut launch = launch.clone();
                    launch.config["program"] = json!(program);
                    Entry::new(IconName::Bug, name.into_owned(), "", move |this, _, cx| {
                        this.debug(launch.clone(), cx)
                    })
                });
                self.pick("Which program?".into(), entries.collect(), window, cx)
            }
            DebugEvent::Missing(launch) => {
                let (launch, name) = (launch.clone(), launch.adapter.registry());
                let answer = window.prompt(
                    PromptLevel::Info,
                    &format!("Install {name}?"),
                    Some(&format!(
                        "EditAR needs it to debug {}. It is downloaded from its official project.",
                        launch.adapter.language()
                    )),
                    &["Install", "Cancel"],
                    cx,
                );
                cx.spawn_in(window, async move |this, cx| {
                    if answer.await != Ok(0) {
                        return;
                    }
                    this.update(cx, |this, cx| {
                        this.toast(format!("Installing {name}…"), false, cx)
                    })
                    .ok();
                    let done = cx
                        .background_spawn(
                            async move { crate::language::store::install_named(name) },
                        )
                        .await;
                    this.update(cx, |this, cx| match done {
                        Ok(()) => this.debug(launch, cx),
                        Err(issue) => {
                            this.toast(format!("{name} could not be installed: {issue}"), true, cx)
                        }
                    })
                    .ok();
                })
                .detach();
            }
        }
        cx.notify();
    }

    pub(super) fn choices(&self, wanted: Wanted) -> Vec<(PathBuf, actions::FileAction)> {
        let pick = |all: &[actions::FileAction]| match wanted {
            Wanted::Run => actions::best(all).cloned(),
            Wanted::Build => actions::builder(all).cloned(),
            Wanted::Debug => all.iter().find(|one| one.debug).cloned(),
        };
        if let Some(own) = pick(&self.assigned) {
            return vec![(self.root.as_deref().unwrap_or(Path::new("")).into(), own)];
        }
        if let Some(mine) = pick(&self.runs.1) {
            return vec![(self.runs.0.clone().unwrap_or_default(), mine)];
        }
        let places = self
            .project_runs
            .iter()
            .filter_map(|(place, all)| Some((place.clone(), pick(all)?)));
        places
            .take(if self.scattered { usize::MAX } else { 1 })
            .collect()
    }

    pub(super) fn start(&mut self, wanted: Wanted, window: &mut Window, cx: &mut Context<Self>) {
        self.catch_up(cx);
        let found = self.choices(wanted);
        match found.as_slice() {
            [] if wanted == Wanted::Debug => self.toast("Nothing here can do that", false, cx),
            [] => self.toast(
                "Nothing to start here. Open the command palette and use “Change what Run does”",
                false,
                cx,
            ),
            [(_, action)] => self.run_file(action, window, cx),
            _ => {
                let root = self.near_root();
                let entries = found.into_iter().map(|(place, action)| {
                    let name = root
                        .as_deref()
                        .and_then(|root| place.strip_prefix(root).ok())
                        .unwrap_or(&place)
                        .to_string_lossy()
                        .into_owned();
                    Entry::new(
                        action.icon,
                        name,
                        action.title(),
                        move |this, window, cx| this.run_file(&action, window, cx),
                    )
                });
                self.pick("Which project?".into(), entries.collect(), window, cx)
            }
        }
    }
}
