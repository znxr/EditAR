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
        let root = self.root.as_deref().map(Path::to_path_buf);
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

    pub fn run_in_terminal(
        &mut self,
        name: Option<String>,
        command: String,
        cwd: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.bottom = true;
        self.on_problems = false;
        self.terminals.update(cx, |terminals, cx| {
            terminals.open(name, None, cwd, Some(command), window, cx)
        });
        cx.notify();
    }

    pub fn open_profile(&mut self, profile: Profile, window: &mut Window, cx: &mut Context<Self>) {
        self.bottom = true;
        self.on_problems = false;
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
        self.on_problems = false;
        self.terminals.update(cx, |terminals, cx| {
            terminals.open(None, None, Some(folder), None, window, cx)
        });
        cx.notify();
    }

    pub(super) fn find_runs(&mut self, cx: &App) {
        let path = self.active_path(cx);
        let found = self
            .active_editor()
            .and(self.active_actions(cx))
            .unwrap_or_default();
        self.runs = (path.clone(), Rc::new(found));
        let Some(root) = self.root.clone() else {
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

    pub(super) fn choices(&self, wanted: Wanted) -> Vec<(PathBuf, actions::FileAction)> {
        let pick = |all: &[actions::FileAction]| match wanted {
            Wanted::Run => actions::best(all).cloned(),
            Wanted::Build => actions::builder(all).cloned(),
            Wanted::Debug => all.iter().find(|one| one.debug).cloned(),
        };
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
        let found = self.choices(wanted);
        match found.as_slice() {
            [] => self.toast("Nothing here can do that", false, cx),
            [(_, action)] => self.run_file(action, window, cx),
            _ => {
                let root = self.root.clone();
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
