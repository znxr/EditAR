use gpui::PromptLevel;

use super::*;

pub(super) const ONLY_THE_USER: &[&str] = &[
    "Git: Commit",
    "Git: Commit and push",
    "Git: Amend the last commit",
    "Git: Write the commit message with AI",
    "Git: Split the changes into several commits with AI",
    "Git: Push",
    "Git: Pull",
    "Git: Stash changes",
    "Git: Apply a stash",
    "Git: Delete a stash",
    "Git: Undo the last commit",
    "Git: Discard the changes of this file",
    "Move this file to the trash",
    "Agent: New chat",
    "Agent: Switch chat",
    "Agent: Reply to a message",
    "Agent: Ask in a side chat",
    "Agent: Close the side chat",
    "Agent: Go back to a message",
    "Agent: Continue from a message in another chat",
    "Agent: Undo going back",
    "Agent: Stop",
    "Trust this project",
    "Update EditAR and restart",
    "Quit",
];

pub(super) fn agents_can(run: &str, known: &[Entry]) -> bool {
    let mut lines = run.lines().map(str::trim).filter(|line| !line.is_empty());
    lines.all(|line| {
        known
            .iter()
            .find(|entry| entry.title.eq_ignore_ascii_case(line))
            .is_some_and(|entry| !ONLY_THE_USER.contains(&entry.title.as_ref()))
    })
}

impl Workspace {
    pub(super) fn git_job(&mut self, job: Job, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.active_path(cx);
        let path = open
            .as_ref()
            .and_then(|path| self.git.read(cx).relative(path));
        let alone = [Job::StageFile, Job::UnstageFile, Job::DiscardFile].contains(&job);
        if alone && path.is_none() {
            let reason = match open {
                Some(_) => "This file is in another repository",
                None => "Open a file first",
            };
            return self.toast(reason, false, cx);
        }
        let done = self
            .git_panel
            .update(cx, |panel, cx| panel.run(job, path, window, cx));
        if let Err(reason) = done {
            self.toast(reason, false, cx);
        }
        let seen = [Job::Commit, Job::CommitAndPush];
        if done.is_err() && seen.contains(&job)
            || [Job::Amend, Job::Write, Job::Split].contains(&job)
        {
            self.reveal_panel(Panel::Git, window, cx);
        }
    }

    pub(super) fn pick_stash(&mut self, delete: bool, window: &mut Window, cx: &mut Context<Self>) {
        let stashes = self.git.read(cx).stashes.clone();
        if stashes.is_empty() {
            return self.toast("There are no stashes", false, cx);
        }
        let entries = stashes.into_iter().map(|(name, text)| {
            let title = text.clone();
            Entry::new(
                IconName::Layers,
                text,
                name.clone(),
                move |this, window, cx| {
                    let git = this.git.clone();
                    let (done, step) = if delete {
                        ("Stash deleted", "drop")
                    } else {
                        ("Stash applied", "pop")
                    };
                    let command = vec![git::args(&["stash", step, &name])];
                    if !delete {
                        return git.update(cx, |git, cx| git.act(done, command, cx));
                    }
                    let answer = window.prompt(
                        PromptLevel::Warning,
                        &format!("Delete “{title}”?"),
                        Some("This cannot be undone."),
                        &["Delete stash", "Cancel"],
                        cx,
                    );
                    cx.spawn(async move |_, cx| {
                        if answer.await == Ok(0) {
                            git.update(cx, |git, cx| git.act(done, command, cx)).ok();
                        }
                    })
                    .detach();
                },
            )
        });
        let label = if delete {
            "Delete which stash?"
        } else {
            "Apply which stash?"
        };
        self.pick(label.into(), entries.collect(), window, cx);
    }

    pub(super) fn near_file(
        &mut self,
        run: impl FnOnce(PathBuf, &mut Window, &mut App),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.active_path(cx) {
            Some(path) => run(path, window, cx),
            None => self.toast("Open a file first", false, cx),
        }
    }

    pub(super) fn new_pull(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reveal_panel(Panel::Pulls, window, cx);
        self.pulls.update(cx, |pulls, cx| pulls.make(window, cx));
    }

    pub(super) fn show_agent(
        &mut self,
        run: impl FnOnce(&mut AgentPanel, &mut Window, &mut Context<AgentPanel>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.right {
            self.toggle_agent(window, cx);
        }
        if self.right {
            let agent = self.talker();
            window.focus(&agent.focus_handle(cx));
            agent.update(cx, |agent, cx| run(agent, window, cx));
        }
    }

    pub(super) fn pick_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chats = self.talker().read(cx).chats();
        if chats.is_empty() {
            return self.toast("There are no earlier chats yet", false, cx);
        }
        let entries = chats.into_iter().map(|(id, title, when)| {
            Entry::new(
                IconName::MessageSquare,
                title,
                when,
                move |this, window, cx| {
                    let id = id.clone();
                    this.show_agent(|agent, _, cx| agent.resume(id, cx), window, cx)
                },
            )
        });
        self.pick("Go to which chat?".into(), entries.collect(), window, cx);
    }

    pub(super) fn pick_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let messages = self.talker().update(cx, |agent, _| agent.messages());
        if messages.is_empty() {
            return self.toast("There are no messages yet", false, cx);
        }
        let entries = messages.into_iter().map(|(ix, yours, text)| {
            let first: String = text.lines().next().unwrap_or_default().into();
            let (icon, who) = if yours {
                (IconName::MessageSquare, "You")
            } else {
                (IconName::Bot, "Agent")
            };
            Entry::new(icon, first, who, move |this, window, cx| {
                this.show_agent(|agent, window, cx| agent.reply(ix, window, cx), window, cx)
            })
        });
        self.pick(
            "Reply to which message?".into(),
            entries.collect(),
            window,
            cx,
        );
    }

    pub(super) fn pick_point(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let points = self.talker().update(cx, |agent, _| {
            let mut points = agent.messages();
            points.retain(|(ix, ..)| {
                if back {
                    agent.can_go_back(*ix)
                } else {
                    agent.can_branch(*ix)
                }
            });
            points
        });
        if points.is_empty() {
            let text = "There is no message to do it from, or this agent does not allow it";
            return self.toast(text, false, cx);
        }
        let entries = points.into_iter().map(|(ix, yours, text)| {
            let first: String = text.lines().next().unwrap_or_default().into();
            let who = if yours { "You" } else { "Agent" };
            let icon = if back {
                IconName::History
            } else {
                IconName::GitBranch
            };
            Entry::new(icon, first, who, move |this, window, cx| {
                this.show_agent(
                    |agent, window, cx| {
                        if back {
                            agent.go_back(ix, window, cx)
                        } else {
                            agent.branch(ix, window, cx)
                        }
                    },
                    window,
                    cx,
                )
            })
        });
        let label = if back {
            "Go back to before which message?"
        } else {
            "Continue from which message?"
        };
        self.pick(label.into(), entries.collect(), window, cx);
    }

    pub(super) fn pick_child(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let talker = self.talker();
        let children = &talker.read(cx).children;
        if children.is_empty() {
            return self.toast("This chat has no subagents", false, cx);
        }
        let entries = children.iter().map(|child| {
            let (icon, _, state) = child.look();
            let panel = child.panel.clone();
            Entry::new(icon, child.title.clone(), state, move |this, window, cx| {
                this.show_talker(panel.clone(), window, cx)
            })
        });
        self.pick(
            "Look at which subagent?".into(),
            entries.collect(),
            window,
            cx,
        );
    }

    pub(super) fn open_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editor = self
            .active_editor()
            .filter(|editor| editor.read(cx).focus.is_focused(window));
        let this = cx.entity();
        window.defer(cx, move |window, cx| {
            if let Some(editor) = editor {
                let at = editor::view::caret_point(&editor, cx);
                ui::deploy_context_menu(at, window, cx, |menu, window, cx| {
                    editor::view::code_menu(&editor, menu, window, cx)
                });
            } else if !ui::open_focused_menu(window, cx) {
                this.update(cx, |this, cx| {
                    this.toast("What is selected has no menu", false, cx)
                });
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_cannot_hide_a_command_inside_another() {
        let known = ["Git: Push", "Git: Fetch"]
            .map(|title| Entry::new(IconName::Check, title, "", |_, _, _| {}));
        assert!(agents_can("git: fetch\n", &known));
        assert!(!agents_can("Git: Fetch\n  git: push", &known));
        assert!(!agents_can("Git: {selection}", &known));
    }

    #[test]
    fn what_agents_cannot_run_exists() {
        let all = include_str!("../workspace.rs");
        for title in super::ONLY_THE_USER {
            assert!(all.contains(&format!("\"{title}\", ")), "{title}");
        }
    }
}
