use std::path::{Path, PathBuf};

use gpui::{PromptLevel, Subscription};

use super::*;
use crate::{agent::Task as Job, tickets};

pub(super) struct Mate {
    pub panel: Entity<AgentPanel>,
    news: bool,
    brought: bool,
    _heard: [Subscription; 2],
}

pub fn place() -> PathBuf {
    settings::data_dir().join("tasks")
}

fn begin(repo: &Path, text: &str) -> Result<Job, String> {
    let title = text.lines().next().unwrap_or_default();
    let title: String = title.chars().take(60).collect();
    let mut slug = tickets::slug("", &title);
    if slug.is_empty() {
        slug = "task".into();
    }
    let base = git::run(repo, &["rev-parse", "HEAD"])
        .map_err(|_| "Parallel tasks start from your last commit, and there is none yet")?;
    let name = repo.file_name().unwrap_or_default();
    let folder = place().join(name);
    std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    let taken = |slug: &str| {
        let branch = format!("refs/heads/agent/{slug}");
        folder.join(slug).exists()
            || git::run(repo, &["rev-parse", "-q", "--verify", &branch]).is_ok()
    };
    let slug = std::iter::once(slug.clone())
        .chain((2..).map(|count| format!("{slug}-{count}")))
        .find(|slug| !taken(slug))
        .unwrap_or(slug);
    let (branch, path) = (format!("agent/{slug}"), folder.join(&slug));
    let base = base.trim().to_string();
    git::run(
        repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            &branch,
            &path.to_string_lossy(),
            &base,
        ],
    )?;
    for (key, value) in [("title", &title), ("base", &base)] {
        git::run(
            repo,
            &["config", &format!("branch.{branch}.editar-{key}"), value],
        )?;
    }
    Ok(Job {
        title,
        branch,
        base,
        path,
        repo: repo.into(),
    })
}

fn known(repo: &Path) -> Vec<Job> {
    let list = git::run(repo, &["worktree", "list", "--porcelain"]).unwrap_or_default();
    let place = place();
    let place = crate::os::real(&place).unwrap_or(place);
    list.split("\n\n")
        .filter_map(|block| {
            let field = |key: &str| block.lines().find_map(|line| line.strip_prefix(key));
            let path = PathBuf::from(field("worktree ")?);
            let real = crate::os::real(&path).unwrap_or(path.clone());
            let branch = field("branch refs/heads/")?.to_string();
            if !real.starts_with(&place) || !path.is_dir() {
                return None;
            }
            let kept = |key: &str| {
                let key = format!("branch.{branch}.editar-{key}");
                Some(git::run(repo, &["config", &key]).ok()?.trim().to_string())
            };
            Some(Job {
                title: kept("title")?,
                base: kept("base")?,
                repo: repo.into(),
                branch,
                path,
            })
        })
        .collect()
}

fn bring(job: &Job) -> Result<String, String> {
    git::run(&job.path, &["add", "-A"])?;
    let patch = std::env::temp_dir().join(format!("editar-{}.patch", std::process::id()));
    let out = format!("--output={}", patch.display());
    git::run(
        &job.path,
        &[
            "diff",
            "--cached",
            "--binary",
            "--no-ext-diff",
            "--no-color",
            &out,
            &job.base,
        ],
    )?;
    let place = patch.to_string_lossy();
    let done = if std::fs::metadata(&patch).is_ok_and(|meta| meta.len() == 0) {
        Err("This task has not changed anything yet".into())
    } else if git::run(&job.repo, &["apply", &place]).is_ok() {
        Ok("The changes are in your project, ready to review and commit".into())
    } else {
        match git::run(&job.repo, &["apply", "--3way", &place]) {
            Ok(_) => Ok("The changes are in your project, ready to review and commit".into()),
            Err(error) if error.contains("with conflicts") => {
                Ok("The changes are in your project. Some conflict with yours: solve them in Git".into())
            }
            Err(_) => Err("You changed the same lines and have not committed them. Commit your changes and try again".into()),
        }
    };
    std::fs::remove_file(&patch).ok();
    done
}

fn drop_task(job: &Job) -> Result<(), String> {
    git::run(
        &job.repo,
        &["worktree", "remove", "--force", &job.path.to_string_lossy()],
    )?;
    git::run(&job.repo, &["branch", "-D", &job.branch]).map(|_| ())
}

fn label(panel: &AgentPanel) -> String {
    let task = panel.task.as_ref().map(|task| task.title.clone());
    let title = task.or_else(|| panel.title().filter(|title| !title.is_empty()));
    title.unwrap_or_else(|| "Side chat".into())
}

impl Workspace {
    pub fn talker(&self) -> Entity<AgentPanel> {
        let mate = self.mate.and_then(|at| self.crew.get(at));
        mate.map_or(&self.agent, |mate| &mate.panel).clone()
    }

    pub fn agents_busy(&self, cx: &App) -> bool {
        let mut crew = self.crew.iter().map(|mate| &mate.panel);
        self.agent.read(cx).is_busy() || crew.any(|panel| panel.read(cx).is_busy())
    }

    pub(super) fn show_mate(
        &mut self,
        at: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let zoomed = self.talker().read(cx).zoomed;
        self.mate = at.filter(|at| *at < self.crew.len());
        if let Some(mate) = self.mate.and_then(|at| self.crew.get_mut(at)) {
            mate.news = false;
        }
        let panel = self.talker();
        panel.update(cx, |panel, cx| {
            panel.zoomed = zoomed;
            panel.opened(cx);
        });
        window.focus(&panel.focus_handle(cx));
        cx.notify();
    }

    pub(super) fn next_mate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.mate.map_or(0, |at| at + 1);
        if !self.right {
            self.toggle_agent(window, cx);
        }
        self.show_mate(Some(next), window, cx);
    }

    fn hire_for(&mut self, job: Job, window: &mut Window, cx: &mut Context<Self>) -> usize {
        let root: Arc<Path> = job.path.clone().into();
        let tests = cx.new(Tests::new);
        tests.update(cx, |tests, cx| {
            tests.set_folders(vec![(job.title.clone(), root.clone())], cx)
        });
        let at = self.hire(tests, root.clone(), vec![root], window, cx);
        let panel = self.crew[at].panel.clone();
        panel.update(cx, |panel, _| panel.task = Some(job));
        at
    }

    pub fn open_side(
        &mut self,
        from: Entity<AgentPanel>,
        quote: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<AgentPanel> {
        let (root, folders, seed) = from.read(cx).branch_off();
        let at = self.hire(self.tests.clone(), root, folders, window, cx);
        let panel = self.crew[at].panel.clone();
        panel.update(cx, |panel, cx| {
            panel.begin_aside(seed);
            if let Some(quote) = quote {
                panel.quote(&quote, window, cx);
            }
        });
        self.show_mate(Some(at), window, cx);
        panel
    }

    pub fn show_talker(
        &mut self,
        panel: Entity<AgentPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.right {
            self.toggle_agent(window, cx);
        }
        let known = self.crew.iter().position(|mate| mate.panel == panel);
        let at = known.or_else(|| (panel != self.agent).then(|| self.join(panel, cx)));
        self.show_mate(at, window, cx);
    }

    pub(super) fn close_side(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panel = self.talker();
        let watched = panel.read(cx).watched.as_ref();
        if let Some(parent) = watched.map(|own| own.parent.clone()) {
            self.crew.retain(|mate| mate.panel != panel);
            self.mate = None;
            let parent = parent.upgrade().unwrap_or(self.agent.clone());
            return self.show_talker(parent, window, cx);
        }
        if !panel.read(cx).side {
            return self.toast("This is not a side chat", false, cx);
        }
        panel.update(cx, |panel, cx| panel.reset(cx));
        self.crew.retain(|mate| mate.panel != panel);
        self.show_mate(None, window, cx);
    }

    fn hire(
        &mut self,
        tests: Entity<Tests>,
        root: Arc<Path>,
        folders: Vec<Arc<Path>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        let weak = cx.entity().downgrade();
        let panel = cx.new(|cx| AgentPanel::new(weak, tests, root, cx));
        panel.update(cx, |panel, cx| {
            panel.window = window.window_handle().downcast();
            panel.set_folders(folders, cx);
            panel.set_place(self.git.clone(), self.pulls.clone(), cx);
        });
        self.join(panel, cx)
    }

    fn join(&mut self, panel: Entity<AgentPanel>, cx: &mut Context<Self>) -> usize {
        let heard = cx.subscribe(&panel, |this, panel, event, cx| {
            let shown = this.right && this.talker() == panel;
            if shown {
                return;
            }
            if let Some(mate) = this.crew.iter_mut().find(|mate| mate.panel == panel) {
                mate.news = true;
            }
            if settings::flag("agent_notify", cx) {
                let title = label(panel.read(cx));
                let text = match event {
                    AgentEvent::Finished => format!("Finished: {title}"),
                    AgentEvent::NeedsApproval(_) => format!("Waiting for your approval: {title}"),
                };
                this.toast(text, false, cx);
            }
            cx.notify();
        });
        self.crew.push(Mate {
            _heard: [heard, cx.observe(&panel, |_, _, cx| cx.notify())],
            panel,
            news: false,
            brought: false,
        });
        self.crew.len() - 1
    }

    pub(super) fn find_crew(&mut self, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        (self.mate, self.crew) = (None, Vec::new());
        let own = root.clone();
        let jobs = git::query(cx, move || known(&own));
        cx.spawn_in(window, async move |this, cx| {
            let jobs = jobs.await;
            this.update_in(cx, |this, window, cx| {
                if this
                    .folders
                    .first()
                    .is_some_and(|folder| *folder.root == *root)
                {
                    for job in jobs {
                        this.hire_for(job, window, cx);
                    }
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn start_parallel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.far().is_some() {
            let text = "Parallel tasks work only with projects on this computer";
            return self.toast(text, true, cx);
        }
        if !self.right {
            self.toggle_agent(window, cx);
        }
        let panel = self.talker();
        let text = panel.read(cx).written(cx);
        if text.is_empty() {
            window.focus(&panel.focus_handle(cx));
            return self.toast(
                "Write what the agent should do, then start it in parallel",
                false,
                cx,
            );
        }
        let Some(repo) = self.folders.first().map(|folder| folder.root.to_path_buf()) else {
            return self.toast("Open a project first", true, cx);
        };
        if !crate::trust::allows(&repo) {
            return self.toast(crate::trust::BLOCKED, true, cx);
        }
        panel.update(cx, |panel, cx| panel.draft(String::new(), window, cx));
        let about = text.clone();
        let work = git::query(cx, move || begin(&repo, &about));
        cx.spawn_in(window, async move |this, cx| {
            let job = work.await;
            this.update_in(cx, |this, window, cx| match job {
                Ok(job) => {
                    let at = this.hire_for(job, window, cx);
                    this.show_mate(Some(at), window, cx);
                    this.talker().update(cx, |panel, cx| panel.ask(text, cx));
                }
                Err(error) => {
                    panel.update(cx, |panel, cx| panel.draft(text, window, cx));
                    this.toast(error, true, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn bring_home(&mut self, at: usize, cx: &mut Context<Self>) {
        let panel = self.crew[at].panel.clone();
        let Some(job) = panel.read(cx).task.clone() else {
            return;
        };
        let work = git::query(cx, move || bring(&job));
        cx.spawn(async move |this, cx| {
            let done = work.await;
            this.update(cx, |this, cx| {
                if let Some(mate) = this.crew.iter_mut().find(|mate| mate.panel == panel) {
                    mate.brought |= done.is_ok();
                }
                this.refresh_git(cx);
                match done {
                    Ok(text) => this.toast(text, false, cx),
                    Err(error) => this.toast(error, true, cx),
                }
            })
            .ok();
        })
        .detach();
    }

    fn let_go(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let mate = &self.crew[at];
        let panel = mate.panel.clone();
        let Some(job) = panel.read(cx).task.clone() else {
            return;
        };
        let detail = if mate.brought {
            "Its copy of the project and its branch are deleted. What you brought to your project stays."
        } else {
            "Its copy of the project, its branch and every change it made are deleted. This cannot be undone."
        };
        let title = format!("Delete “{}”?", job.title);
        let answer = window.prompt(
            PromptLevel::Warning,
            &title,
            Some(detail),
            &["Delete", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            let Ok(work) = this.update_in(cx, |this, window, cx| {
                panel.update(cx, |panel, cx| panel.reset(cx));
                this.crew.retain(|mate| mate.panel != panel);
                this.show_mate(None, window, cx);
                git::query(cx, move || drop_task(&job))
            }) else {
                return;
            };
            if let Err(error) = work.await {
                this.update(cx, |this, cx| this.toast(error, true, cx)).ok();
            }
        })
        .detach();
    }

    pub(super) fn render_crew(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.crew.is_empty() {
            return None;
        }
        let colors = cx.theme().colors;
        let chip = |id: usize, title: String, icon: IconName, color: Color, on: bool| {
            Button::new(("mate", id), title)
                .size(ButtonSize::Compact)
                .style(ButtonStyle::Ghost)
                .icon(icon)
                .icon_color(color)
                .selected(on)
        };
        let status = |panel: &AgentPanel, news: bool| {
            if panel.needs_approval() {
                (IconName::AlertTriangle, Color::Warning)
            } else if panel.is_busy() {
                (IconName::Loader, Color::Accent)
            } else if news {
                (IconName::CheckCircle, Color::Success)
            } else {
                (IconName::GitBranch, Color::Muted)
            }
        };
        let main = match status(self.agent.read(cx), false) {
            (IconName::GitBranch, color) => (IconName::Folder, color),
            other => other,
        };
        let chips = h_flex()
            .flex_wrap()
            .px_2()
            .py_1()
            .gap_1()
            .child(
                chip(
                    0,
                    "Your project".into(),
                    main.0,
                    main.1,
                    self.mate.is_none(),
                )
                .on_click(cx.listener(|this, _, window, cx| this.show_mate(None, window, cx))),
            )
            .children(self.crew.iter().enumerate().map(|(ix, mate)| {
                let panel = mate.panel.read(cx);
                let (icon, color) = match status(panel, mate.news) {
                    (IconName::GitBranch, color) if panel.side => (IconName::MessageSquare, color),
                    (IconName::GitBranch, color) if panel.watched.is_some() => {
                        (IconName::Bot, color)
                    }
                    other => other,
                };
                let title = label(panel);
                let short: String = title.chars().take(24).collect();
                let short = if short.len() < title.len() {
                    format!("{}…", short.trim_end())
                } else {
                    short
                };
                chip(ix + 1, short, icon, color, self.mate == Some(ix))
                    .tooltip(title)
                    .on_click(
                        cx.listener(move |this, _, window, cx| {
                            this.show_mate(Some(ix), window, cx)
                        }),
                    )
            }));
        let bar = self.mate.and_then(|at| {
            let panel = self.crew.get(at)?.panel.read(cx);
            let busy = panel.is_busy();
            let button = |id: &'static str, text: &'static str| {
                Button::new(id, text).size(ButtonSize::Compact)
            };
            let row = |text: &'static str| {
                h_flex().px_2().pb_1().gap_1().child(
                    div().flex_1().min_w_0().child(
                        Label::new(text)
                            .size(LabelSize::XSmall)
                            .color(Color::Muted)
                            .truncate(),
                    ),
                )
            };
            if panel.watched.is_some() {
                return Some(
                    row(if busy {
                        "A subagent, still working"
                    } else {
                        "A subagent, no longer working"
                    })
                    .child(
                        button("child-stop", "Stop")
                            .disabled(!busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.talker().update(cx, |panel, cx| panel.stop(cx))
                            })),
                    )
                    .child(
                        button("child-close", "Close")
                            .style(ButtonStyle::Ghost)
                            .tooltip("Closes this view. The subagent goes on")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.close_side(window, cx)),
                            ),
                    ),
                );
            }
            if panel.side {
                let known = if panel.recalls {
                    "Knows the chat so far"
                } else {
                    "Starts from zero"
                };
                let answered = panel.has_answer();
                return Some(
                    row(known)
                        .child(
                            button("side-quote", "Bring answer")
                                .disabled(busy || !answered)
                                .tooltip("Quotes its last answer in the chat of your project")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let side = this.talker();
                                    let messages = side.update(cx, |side, _| side.messages());
                                    let answer = messages.into_iter().find(|(_, yours, _)| !yours);
                                    if let Some((.., text)) = answer {
                                        this.show_mate(None, window, cx);
                                        this.agent
                                            .update(cx, |agent, cx| agent.quote(&text, window, cx));
                                    }
                                })),
                        )
                        .child(
                            button("side-close", "Close")
                                .style(ButtonStyle::Ghost)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.close_side(window, cx)),
                                ),
                        ),
                );
            }
            let path = panel.task.as_ref()?.path.clone();
            Some(
                row("Works in its own copy")
                    .child(
                        button("mate-bring", "Bring here")
                            .disabled(busy)
                            .tooltip("Adds its changes to your project, without committing them")
                            .on_click(cx.listener(move |this, _, _, cx| this.bring_home(at, cx))),
                    )
                    .child(
                        button("mate-open", "Open")
                            .style(ButtonStyle::Ghost)
                            .tooltip("Opens its copy in another window")
                            .on_click(move |_, _, cx| {
                                let path = path.clone();
                                cx.defer(move |cx| crate::open_window(Some(path), cx));
                            }),
                    )
                    .child(
                        button("mate-delete", "Delete")
                            .style(ButtonStyle::Ghost)
                            .on_click(
                                cx.listener(move |this, _, window, cx| this.let_go(at, window, cx)),
                            ),
                    ),
            )
        });
        Some(
            v_flex()
                .flex_none()
                .w_full()
                .border_b_1()
                .border_color(colors.border_variant)
                .child(chips)
                .children(bar)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brings_the_changes_back() {
        let home = std::env::temp_dir().join(format!("editar-crew-{}", std::process::id()));
        std::fs::remove_dir_all(&home).ok();
        let repo = home.join("shop");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| git::run(&repo, args).unwrap();
        git(&["init", "-q"]);
        git(&["config", "user.name", "Ana"]);
        git(&["config", "user.email", "ana@example.com"]);
        std::fs::write(repo.join("a.txt"), "one\ntwo\nthree\nfour\nfive\nsix\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-qm", "first"]);
        let path = home.join("copy");
        let base = git(&["rev-parse", "HEAD"]).trim().to_string();
        git(&[
            "worktree",
            "add",
            "-q",
            "-b",
            "agent/x",
            &path.to_string_lossy(),
        ]);
        let job = Job {
            title: "x".into(),
            branch: "agent/x".into(),
            base,
            path: path.clone(),
            repo: repo.clone(),
        };
        assert!(bring(&job).is_err());
        std::fs::write(path.join("a.txt"), "ONE\ntwo\nthree\nfour\nfive\nsix\n").unwrap();
        std::fs::write(path.join("b.txt"), "new\n").unwrap();
        std::fs::write(repo.join("a.txt"), "one\ntwo\nthree\nfour\nfive\nSIX\n").unwrap();
        bring(&job).unwrap();
        let text = std::fs::read_to_string(repo.join("a.txt")).unwrap();
        assert_eq!(
            text.lines().next().zip(text.lines().last()),
            Some(("ONE", "SIX"))
        );
        assert!(repo.join("b.txt").exists() && bring(&job).is_err());
        drop_task(&job).unwrap();
        assert!(!path.exists() && repo.join("b.txt").exists());
        std::fs::remove_dir_all(&home).ok();
    }
}
