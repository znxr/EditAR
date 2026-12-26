use std::{collections::HashSet, ops::Range};

use gpui::{ClipboardItem, FocusHandle, Focusable, PromptLevel, Subscription, uniform_list};
use serde_json::json;
use ui::{
    CountBadge, EmptyState, ListItem, SectionHeader, WithBar, deploy_context_menu, prelude::*,
};

use crate::{
    explorer::{file_icon, status_mark},
    git::commit_card::CommitCard,
    git::diff::Side,
    git::writer,
    git::{self, Commit, Entry, Git, GitEvent},
    settings,
    workspace::{self, Workspace, act},
};

gpui::actions!(git_panel, [CommitChanges]);

#[derive(Clone, Copy, PartialEq)]
pub enum Job {
    Commit,
    CommitAndPush,
    Amend,
    Write,
    Split,
    Push,
    Pull,
    Fetch,
    Stash,
    UndoCommit,
    StageAll,
    UnstageAll,
    StageFile,
    UnstageFile,
    DiscardFile,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Section {
    Conflicts,
    Staged,
    Changes,
    Stashes,
    Recent,
}

impl Section {
    fn title(self) -> &'static str {
        match self {
            Self::Conflicts => "Conflicts",
            Self::Staged => "Staged",
            Self::Changes => "Changes",
            Self::Stashes => "Stashes",
            Self::Recent => "Recent commits",
        }
    }
}

#[derive(Clone)]
enum Row {
    Header(Section, usize),
    Folder(Section, String),
    File(Section, Entry, usize),
    Stash(String, String),
    Commit(Commit),
}

#[derive(Clone, Copy, PartialEq)]
enum After {
    Nothing,
    Push,
    Sync,
}

struct Planned {
    message: Entity<TextInput>,
    suggested: String,
    files: Vec<Entry>,
}

pub struct GitPanel {
    pub place: Option<SharedString>,
    pub repos: Option<(SharedString, usize)>,
    git: Entity<Git>,
    message: Entity<TextInput>,
    rows: Vec<Row>,
    closed: HashSet<Section>,
    folded: HashSet<(Section, String)>,
    amend: bool,
    writing: Option<(bool, gpui::Task<()>)>,
    written: Option<(SharedString, String)>,
    plan: Vec<Planned>,
    plan_staged: bool,
    suggested: String,
    scroll: gpui::UniformListScrollHandle,
    _subscriptions: [Subscription; 3],
}

impl Focusable for GitPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.message.focus_handle(cx)
    }
}

impl GitPanel {
    pub fn new(git: Entity<Git>, cx: &mut Context<Self>) -> Self {
        let message = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("Commit message")
                .multiline(8)
        });
        let subscriptions = [
            cx.subscribe(&git, |this, _, event, cx| {
                if matches!(event, GitEvent::Changed) {
                    this.load(cx);
                }
            }),
            cx.observe(&git, |_, _, cx| cx.notify()),
            cx.observe_global::<settings::Settings>(|this, cx| this.load(cx)),
        ];
        let mut this = Self {
            place: None,
            repos: None,
            git,
            message,
            rows: Vec::new(),
            closed: HashSet::from([Section::Stashes]),
            folded: HashSet::new(),
            amend: false,
            writing: None,
            written: None,
            plan: Vec::new(),
            plan_staged: false,
            suggested: String::new(),
            scroll: gpui::UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let tree = settings::flag("git_tree", cx);
        let git = self.git.read(cx);
        let mut rows = Vec::new();
        for section in [Section::Conflicts, Section::Staged, Section::Changes] {
            let mut files: Vec<_> = git
                .status
                .entries
                .iter()
                .filter(|entry| match section {
                    Section::Conflicts => entry.conflict,
                    Section::Staged => entry.staged.is_some(),
                    _ => entry.unstaged.is_some() && !entry.conflict,
                })
                .cloned()
                .collect();
            if files.is_empty() {
                continue;
            }
            rows.push(Row::Header(section, files.len()));
            if self.closed.contains(&section) {
                continue;
            }
            if !tree {
                rows.extend(files.into_iter().map(|entry| Row::File(section, entry, 0)));
                continue;
            }
            files.sort_by(|a, b| a.path.cmp(&b.path));
            let mut current = None;
            for entry in files {
                let folder = entry
                    .path
                    .rsplit_once('/')
                    .map(|(folder, _)| folder.to_string());
                if folder != current {
                    if let Some(folder) = &folder {
                        rows.push(Row::Folder(section, folder.clone()));
                    }
                    current = folder.clone();
                }
                match folder {
                    Some(folder) if self.folded.contains(&(section, folder.clone())) => {}
                    folder => rows.push(Row::File(section, entry, folder.is_some() as usize)),
                }
            }
        }
        if !git.stashes.is_empty() {
            rows.push(Row::Header(Section::Stashes, git.stashes.len()));
            if !self.closed.contains(&Section::Stashes) {
                rows.extend(
                    git.stashes
                        .iter()
                        .map(|(name, text)| Row::Stash(name.clone(), text.clone())),
                );
            }
        }
        if !git.recent.is_empty() {
            rows.push(Row::Header(Section::Recent, 0));
            if !self.closed.contains(&Section::Recent) {
                rows.extend(git.recent.iter().cloned().map(Row::Commit));
            }
        }
        self.rows = rows;
        cx.notify();
    }

    fn act(&self, label: &str, commands: &[&[&str]], cx: &mut App) {
        let commands = commands.iter().map(|command| git::args(command)).collect();
        self.git.update(cx, |git, cx| git.act(label, commands, cx));
    }

    fn has(&self, section: Section) -> bool {
        self.rows
            .iter()
            .any(|row| matches!(row, Row::Header(found, _) if *found == section))
    }

    fn can_commit(&self, cx: &App) -> bool {
        let files = self.has(Section::Staged) || self.has(Section::Changes);
        self.git.read(cx).busy.is_none()
            && !self.has(Section::Conflicts)
            && (self.amend || (files && !self.message.read(cx).is_empty()))
    }

    pub fn set_message(&mut self, text: &str, cx: &mut Context<Self>) {
        self.message
            .update(cx, |message, cx| message.set_text(text, cx));
        cx.notify();
    }

    fn commit(&mut self, after: After, cx: &mut Context<Self>) {
        if !self.can_commit(cx) {
            return;
        }
        let message = self.message.read(cx).text().trim().to_string();
        let mut commands = Vec::new();
        if !self.has(Section::Staged) && !self.amend {
            commands.push(git::args(&["add", "-A"]));
        }
        let mut commit = git::args(&["commit", "--quiet"]);
        if self.amend {
            commit.push("--amend".into());
        }
        let chosen = message.clone();
        commit.push(if message.is_empty() {
            "--no-edit".into()
        } else {
            format!("--message={message}")
        });
        commands.push(commit);
        let status = &self.git.read(cx).status;
        let push = match &status.upstream {
            Some(_) => git::args(&["push"]),
            None => git::args(&["push", "--set-upstream", "origin", &status.branch]),
        };
        if after == After::Sync && status.upstream.is_some() {
            commands.push(git::args(&["pull", "--rebase"]));
        }
        if after != After::Nothing {
            commands.push(push);
        }
        let label = if after == After::Nothing {
            "Committed"
        } else {
            "Committed and pushed"
        };
        let panel = cx.entity().downgrade();
        let then = Box::new(move |cx: &mut gpui::AsyncApp| {
            panel
                .update(cx, |this, cx| {
                    this.amend = false;
                    if this.written.take().is_some()
                        && let Some(root) = &this.git.read(cx).root
                    {
                        writer::learn(root, &this.suggested, &chosen);
                    }
                    this.message.update(cx, |input, cx| input.clear(cx));
                    cx.notify();
                })
                .ok();
        });
        self.git
            .update(cx, |git, cx| git.act_with(label, commands, Some(then), cx));
    }

    pub fn run(
        &mut self,
        job: Job,
        path: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        let git = self.git.read(cx);
        if git.root.is_none() {
            return Err("Choose a repository first");
        }
        if git.busy.is_some() {
            return Err("Git is still working on the last step");
        }
        let entry = path.and_then(|path| {
            let mut entries = git.status.entries.iter();
            entries.find(|entry| entry.path == path).cloned()
        });
        let alone = matches!(job, Job::StageFile | Job::UnstageFile | Job::DiscardFile);
        if alone && entry.is_none() {
            return Err("This file has no changes");
        }
        let entry = entry.unwrap_or_default();
        match job {
            Job::Commit | Job::CommitAndPush if !self.can_commit(cx) => {
                return Err(if self.has(Section::Conflicts) {
                    "Solve the conflicts first"
                } else if self.has(Section::Staged) || self.has(Section::Changes) {
                    "Write the commit message first"
                } else {
                    "Nothing to commit"
                });
            }
            Job::Commit => self.commit(After::Nothing, cx),
            Job::CommitAndPush => self.commit(After::Push, cx),
            Job::Amend => self.toggle_amend(cx),
            Job::Write | Job::Split => self.write(job == Job::Split, None, window, cx),
            Job::Push => match &git.status.upstream {
                Some(_) => self.act("Pushed", &[&["push"]], cx),
                None => {
                    let branch = git.status.branch.clone();
                    self.act(
                        "Published",
                        &[&["push", "--set-upstream", "origin", &branch]],
                        cx,
                    )
                }
            },
            Job::Pull => self.act("Pulled", &[&["pull", "--ff-only"]], cx),
            Job::Fetch => self.git.update(cx, |git, cx| git.fetch(cx)),
            Job::Stash => self.act("Stashed", &[&["stash", "push", "--include-untracked"]], cx),
            Job::UndoCommit if git.recent.len() < 2 => {
                return Err("There is no earlier commit to go back to");
            }
            Job::UndoCommit => self.act(
                "Last commit undone, its changes are staged",
                &[&["reset", "--soft", "HEAD~1"]],
                cx,
            ),
            Job::StageAll => self.act("Staged", &[&["add", "-A"]], cx),
            Job::UnstageAll => self.act("Unstaged", &[&["reset", "--quiet"]], cx),
            Job::StageFile => self.act("Staged", &[&["add", "-A", "--", &entry.path]], cx),
            Job::UnstageFile => self.unstage(&[&entry.path], cx),
            Job::DiscardFile if entry.unstaged.is_none() => {
                return Err("Everything in this file is staged");
            }
            Job::DiscardFile => self.discard(&entry, window, cx),
        }
        Ok(())
    }

    fn files(&self, staged: bool, cx: &App) -> Vec<Entry> {
        let entries = &self.git.read(cx).status.entries;
        entries
            .iter()
            .filter(|entry| !entry.conflict && if staged { entry.staged.is_some() } else { true })
            .cloned()
            .collect()
    }

    fn write(
        &mut self,
        split: bool,
        staged: Option<bool>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let agent = settings::text("agent", cx);
        if crate::agent::agents::state(&agent, cx) != crate::agent::agents::Install::Ready {
            return act(window, cx, move |workspace, window, cx| {
                workspace.toast(format!("{agent} is not installed yet"), true, cx);
                workspace.show_settings(crate::settings::view::Section::Agent, window, cx);
            });
        }
        let staged = staged.unwrap_or(self.has(Section::Staged));
        let mut files = self.files(staged, cx);
        if split {
            files.retain(|file| file.unstaged != Some('U') || !writer::is_secret(&file.path));
        }
        let Some(root) = self
            .git
            .read(cx)
            .root
            .clone()
            .filter(|_| !files.is_empty() && self.writing.is_none())
        else {
            return;
        };
        let before = match self.written.take() {
            Some((_, before)) => before,
            None => self.message.read(cx).text().to_string(),
        };
        let wish = writer::Wish {
            split,
            staged,
            files: files.clone(),
            draft: before.trim().into(),
            style: settings::text("commit_style", cx),
            details: settings::flag("commit_details", cx),
            language: settings::text("commit_language", cx),
            notes: settings::text("commit_notes", cx),
        };
        let prompt = git::query(cx, move || writer::prompt(&root, &wish));
        let task = cx.spawn(async move |this, cx| {
            let prompt = prompt.await;
            let live = this.clone();
            let told = move |text: &str, cx: &mut gpui::AsyncApp| {
                if !split {
                    live.update(cx, |this, cx| this.set_message(&writer::tidy(text), cx))
                        .ok();
                }
            };
            let outcome = writer::ask(prompt, told, cx).await;
            this.update(cx, |this, cx| {
                this.writing = None;
                cx.notify();
                let text = match outcome {
                    Ok(text) => text,
                    Err(error) => {
                        this.set_message(&before, cx);
                        return this
                            .git
                            .update(cx, |_, cx| cx.emit(GitEvent::Failed(error)));
                    }
                };
                if !split {
                    this.suggested = writer::tidy(&text);
                    this.set_message(&writer::tidy(&text), cx);
                    let count = files.len();
                    this.written = Some((
                        format!(
                            "From {count} {}{}",
                            if staged { "staged " } else { "changed " },
                            if count == 1 { "file" } else { "files" }
                        )
                        .into(),
                        before,
                    ));
                    return;
                }
                let Some(plan) = writer::plan(&text, &files) else {
                    return this.git.update(cx, |_, cx| {
                        cx.emit(GitEvent::Failed(
                            "The agent did not return a valid plan. Try again.".into(),
                        ))
                    });
                };
                this.plan_staged = staged;
                this.plan = plan
                    .into_iter()
                    .map(|(message, files)| Planned {
                        suggested: message.clone(),
                        message: cx.new(|cx| {
                            TextInput::new(cx)
                                .placeholder("Commit message")
                                .multiline(8)
                                .with_text(message)
                        }),
                        files,
                    })
                    .collect();
            })
            .ok();
        });
        self.writing = Some((split, task));
        cx.notify();
    }

    fn cancel_writing(&mut self, cx: &mut Context<Self>) {
        self.writing = None;
        cx.notify();
    }

    fn commit_planned(&mut self, ix: usize, all: bool, cx: &mut Context<Self>) {
        let Some(planned) = self
            .plan
            .get(ix)
            .filter(|_| self.git.read(cx).busy.is_none())
        else {
            return;
        };
        let message = planned.message.read(cx).text().trim().to_string();
        if message.is_empty() {
            return self.git.update(cx, |_, cx| {
                cx.emit(GitEvent::Failed("That commit has no message".into()))
            });
        }
        let files: Vec<String> = planned
            .files
            .iter()
            .flat_map(|file| file.original.iter().chain([&file.path]))
            .cloned()
            .collect();
        let (staged, id) = (self.plan_staged, planned.message.entity_id());
        let label = format!("Committed “{}”", message.lines().next().unwrap_or_default());
        let panel = cx.entity().downgrade();
        let (suggested, chosen) = (planned.suggested.clone(), message.clone());
        let then = Box::new(move |cx: &mut gpui::AsyncApp| {
            panel
                .update(cx, |this, cx| {
                    if let Some(root) = &this.git.read(cx).root {
                        writer::learn(root, &suggested, &chosen);
                    }
                    this.plan
                        .retain(|planned| planned.message.entity_id() != id);
                    if all {
                        this.commit_planned(0, true, cx);
                    }
                    cx.notify();
                })
                .ok();
        });
        self.git.update(cx, |git, cx| {
            git.job(
                &label,
                move |root| git::commit_files(root, &message, &files, staged),
                Some(then),
                cx,
            )
        });
    }

    fn move_planned(&mut self, from: usize, path: &str, to: Option<usize>, cx: &mut Context<Self>) {
        let Some(at) = self
            .plan
            .get(from)
            .and_then(|planned| planned.files.iter().position(|file| file.path == path))
        else {
            return;
        };
        let file = self.plan[from].files.remove(at);
        match to {
            Some(to) if to < self.plan.len() => self.plan[to].files.push(file),
            Some(_) => self.plan.push(Planned {
                suggested: String::new(),
                message: cx.new(|cx| {
                    TextInput::new(cx)
                        .placeholder("Commit message")
                        .multiline(8)
                }),
                files: vec![file],
            }),
            None => {}
        }
        self.plan.retain(|planned| !planned.files.is_empty());
        cx.notify();
    }

    fn writer_menu(
        &self,
        position: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let weak = cx.entity().downgrade();
        let (staged, every) = (self.files(true, cx).len(), self.files(false, cx).len());
        deploy_context_menu(position, window, cx, move |menu, _, cx| {
            let run = |split: bool, from_staged: bool, count: usize| {
                let weak = weak.clone();
                let label = if from_staged {
                    "Staged files"
                } else {
                    "Every change"
                };
                ContextMenuItem::new(label)
                    .detail(count.to_string())
                    .disabled(count == 0)
                    .on_click(move |window, cx| {
                        weak.update(cx, |this, cx| {
                            this.write(split, Some(from_staged), window, cx)
                        })
                        .ok();
                    })
            };
            let pick = |menu: ContextMenu,
                        title: &'static str,
                        icon: IconName,
                        key: &'static str,
                        options: Vec<(String, String)>| {
                menu.submenu(title, Some(icon), move |menu, _, cx| {
                    let current = settings::text(key, cx);
                    options.iter().fold(menu, |menu, (value, label)| {
                        let picked = value.clone();
                        menu.item(
                            ContextMenuItem::new(label.clone())
                                .checked(*value == current)
                                .on_click(move |_, cx| settings::set(key, json!(picked), cx)),
                        )
                    })
                })
            };
            let plain = |names: &[&str]| {
                names
                    .iter()
                    .map(|name| (name.to_string(), name.to_string()))
                    .collect::<Vec<_>>()
            };
            let mut models = vec![(String::new(), "The agent’s default".to_string())];
            models.extend(
                cx.try_global::<writer::Models>()
                    .map(|models| models.0.clone())
                    .unwrap_or_default(),
            );
            let menu = menu
                .header("Write one message from")
                .item(run(false, true, staged))
                .item(run(false, false, every));
            let menu = menu
                .separator()
                .header("Split into commits")
                .item(run(true, true, staged))
                .item(run(true, false, every))
                .separator();
            let menu = pick(
                menu,
                "Style",
                IconName::Type,
                "commit_style",
                plain(&["Like this repository", "Conventional", "Plain"]),
            );
            let menu = pick(
                menu,
                "Language",
                IconName::Globe,
                "commit_language",
                plain(&[
                    "Automatic",
                    "English",
                    "Spanish",
                    "Portuguese",
                    "French",
                    "German",
                    "Italian",
                ]),
            );
            let menu = if models.len() > 1 {
                pick(menu, "Model", IconName::Cpu, "commit_model", models)
            } else {
                menu
            };
            menu.item(
                ContextMenuItem::new("Add details below the title")
                    .checked(settings::flag("commit_details", cx))
                    .on_click(|_, cx| settings::toggle("commit_details", cx)),
            )
            .entry(
                "Extra instructions…",
                Some(IconName::Pencil),
                |window, cx| {
                    act(window, cx, |workspace, window, cx| {
                        let now = settings::text("commit_notes", cx);
                        let saved =
                            move |text: String,
                                  _: &mut Workspace,
                                  _: &mut Window,
                                  cx: &mut Context<Workspace>| {
                                settings::set(
                                    "commit_notes",
                                    json!(if text == "-" { String::new() } else { text }),
                                    cx,
                                )
                            };
                        workspace.ask(
                            "For example: mention the ticket. Write - to remove them",
                            &now,
                            window,
                            cx,
                            saved,
                        )
                    })
                },
            )
        });
    }

    fn render_doing(&self, cx: &mut Context<Self>) -> Option<Div> {
        let git = self.git.read(cx);
        let doing = git.doing?;
        let left = git.status.entries.iter().filter(|one| one.conflict).count();
        let title = match doing {
            "rebase" => "Rebasing",
            "merge" => "Merging",
            "revert" => "Reverting",
            _ => "Cherry-picking",
        };
        let state = match left {
            0 => "ready".to_string(),
            _ => format!("{left} left"),
        };
        Some(
            h_flex()
                .flex_none()
                .mx_2()
                .mb_2()
                .px_2()
                .py_1()
                .gap_1()
                .rounded_md()
                .bg(cx.theme().colors.element)
                .child(
                    div().flex_1().min_w_0().child(
                        Label::new(format!("{title}, {state}"))
                            .size(LabelSize::XSmall)
                            .truncate(),
                    ),
                )
                .child(
                    Button::new("git-abort", "Abort")
                        .size(ButtonSize::Compact)
                        .style(ButtonStyle::Ghost)
                        .disabled(git.busy.is_some())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.confirm(
                                format!("Abort the {doing}? What you resolved so far is lost."),
                                "Abort",
                                "Aborted",
                                git::args(&[doing, "--abort"]),
                                window,
                                cx,
                            )
                        })),
                )
                .child(
                    Button::new("git-continue", "Continue")
                        .size(ButtonSize::Compact)
                        .style(ButtonStyle::Filled)
                        .disabled(left > 0 || git.busy.is_some())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.act(
                                "Done",
                                &[&["-c", "core.editor=true", doing, "--continue"]],
                                cx,
                            )
                        })),
                ),
        )
    }

    fn take_side(&self, current: bool, entry: &Entry, cx: &mut Context<Self>) {
        let path = entry.path.clone();
        let side = if current { "--ours" } else { "--theirs" };
        self.git.update(cx, |git, cx| {
            git.job(
                "Conflict resolved",
                move |root| {
                    let stage = if current { ":2:" } else { ":3:" };
                    let there = git::run(root, &["cat-file", "-e", &format!("{stage}{path}")]);
                    if there.is_err() {
                        return git::run(root, &["rm", "--quiet", "--", &path]).map(drop);
                    }
                    git::run(root, &["checkout", side, "--", &path])?;
                    git::run(root, &["add", "--", &path]).map(drop)
                },
                None,
                cx,
            )
        });
    }

    fn render_writer(&self, cx: &mut Context<Self>) -> Option<Div> {
        let any = self.has(Section::Staged) || self.has(Section::Changes);
        if !settings::flag("ai", cx) || !any && self.writing.is_none() {
            return None;
        }
        let small =
            |text: SharedString| Label::new(text).size(LabelSize::XSmall).color(Color::Muted);
        let row = h_flex().w_full().gap_1();
        if let Some((split, _)) = self.writing {
            return Some(
                row.pl_1()
                    .gap_2()
                    .child(Spinner::new().id("commit-writing").size(IconSize::XSmall))
                    .child(
                        div().flex_1().child(small(
                            if split {
                                "Grouping the changes…"
                            } else {
                                "Writing the message…"
                            }
                            .into(),
                        )),
                    )
                    .child(
                        Button::new("commit-cancel", "Cancel")
                            .size(ButtonSize::Compact)
                            .style(ButtonStyle::Ghost)
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_writing(cx))),
                    ),
            );
        }
        let source = if self.has(Section::Staged) {
            "staged files"
        } else {
            "every change"
        };
        let more = IconButton::new("commit-options", IconName::Ellipsis)
            .size(ButtonSize::Compact)
            .tooltip("What to use, style, language and model")
            .on_click(cx.listener(|this, event: &gpui::ClickEvent, window, cx| {
                this.writer_menu(event.position(), window, cx)
            }));
        if let Some((note, _)) = &self.written {
            return Some(
                row.pl_1()
                    .child(
                        Icon::new(IconName::Sparkles)
                            .size(IconSize::XSmall)
                            .color(Color::Accent),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(small(note.clone()).truncate()),
                    )
                    .child(
                        IconButton::new("commit-again", IconName::Refresh)
                            .size(ButtonSize::Compact)
                            .tooltip("Write another one")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.write(false, None, window, cx)
                            })),
                    )
                    .child(
                        IconButton::new("commit-back", IconName::Undo)
                            .size(ButtonSize::Compact)
                            .tooltip("Go back to what was here")
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some((_, before)) = this.written.take() {
                                    this.set_message(&before, cx);
                                }
                            })),
                    )
                    .child(more),
            );
        }
        Some(
            row.child(
                Button::new("commit-write", "Write")
                    .icon(IconName::Sparkles)
                    .size(ButtonSize::Compact)
                    .tooltip(format!("Write the message from {source}"))
                    .on_click(
                        cx.listener(|this, _, window, cx| this.write(false, None, window, cx)),
                    ),
            )
            .child(
                Button::new("commit-split", "Split")
                    .icon(IconName::Layers)
                    .size(ButtonSize::Compact)
                    .tooltip(format!(
                        "Suggest several commits from {source}. You review them first"
                    ))
                    .on_click(
                        cx.listener(|this, _, window, cx| this.write(true, None, window, cx)),
                    ),
            )
            .child(div().flex_1())
            .child(more),
        )
    }

    fn render_plan(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        let busy = self.git.read(cx).busy.is_some();
        let total = self.plan.len();
        let cards: Vec<_> = self
            .plan
            .iter()
            .enumerate()
            .map(|(ix, planned)| {
                let files = planned.files.iter().enumerate().map(|(at, file)| {
                    let (folder, name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
                    let (icon, color) = file_icon(name);
                    let (opened, path, weak) =
                        (file.clone(), file.path.clone(), cx.entity().downgrade());
                    let section = if self.plan_staged {
                        Section::Staged
                    } else {
                        Section::Changes
                    };
                    let group = SharedString::from(format!("planned-{ix}-{at}"));
                    let options = move |position: gpui::Point<gpui::Pixels>,
                                        window: &mut Window,
                                        cx: &mut App| {
                        let (weak, path) = (weak.clone(), path.clone());
                        deploy_context_menu(position, window, cx, move |menu, _, _| {
                            let go = |to: Option<usize>| {
                                let (weak, path) = (weak.clone(), path.clone());
                                move |_: &mut Window, cx: &mut App| {
                                    weak.update(cx, |this, cx| {
                                        this.move_planned(ix, &path, to, cx)
                                    })
                                    .ok();
                                }
                            };
                            let menu = (0..total).filter(|to| *to != ix).fold(menu, |menu, to| {
                                menu.entry(
                                    format!("Move to commit {}", to + 1),
                                    Some(IconName::ArrowRight),
                                    go(Some(to)),
                                )
                            });
                            menu.entry(
                                "Move to a new commit",
                                Some(IconName::Plus),
                                go(Some(total)),
                            )
                            .separator()
                            .entry(
                                "Leave it out",
                                Some(IconName::Close),
                                go(None),
                            )
                        })
                    };
                    let menu = options.clone();
                    h_flex()
                        .id(group.clone())
                        .group(group.clone())
                        .w_full()
                        .h(ui::fit(24., 21.))
                        .px_1()
                        .gap_1p5()
                        .rounded_md()
                        .cursor_pointer()
                        .hover(|style| style.bg(colors.element_hover))
                        .child(Icon::new(icon).size(IconSize::XSmall).color(color))
                        .child(
                            div().flex_none().max_w_full().child(
                                Label::new(name.to_string())
                                    .size(LabelSize::Small)
                                    .truncate(),
                            ),
                        )
                        .child(
                            div().flex_1().min_w_0().child(
                                Label::new(folder.to_string())
                                    .size(LabelSize::XSmall)
                                    .color(Color::Placeholder)
                                    .truncate(),
                            ),
                        )
                        .child(
                            div()
                                .invisible()
                                .group_hover(group, |style| style.visible())
                                .child(
                                    IconButton::new(
                                        SharedString::from(format!("planned-more-{ix}-{at}")),
                                        IconName::Ellipsis,
                                    )
                                    .size(ButtonSize::Compact)
                                    .icon_size(IconSize::XSmall)
                                    .tooltip("Move or leave out")
                                    .on_click(
                                        move |event, window, cx| {
                                            cx.stop_propagation();
                                            options(event.position(), window, cx)
                                        },
                                    ),
                                ),
                        )
                        .on_mouse_down(gpui::MouseButton::Right, move |event, window, cx| {
                            menu(event.position, window, cx)
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open(
                                if opened.staged.is_some() && opened.unstaged.is_none() {
                                    Section::Staged
                                } else {
                                    section
                                },
                                &opened,
                                window,
                                cx,
                            )
                        }))
                });
                let files: Vec<_> = files.collect();
                v_flex()
                    .w_full()
                    .p_2()
                    .gap_1p5()
                    .rounded_lg()
                    .border_1()
                    .border_color(colors.border_variant)
                    .bg(colors.element.opacity(0.4))
                    .child(
                        h_flex()
                            .w_full()
                            .gap_1()
                            .child(
                                div().flex_1().child(
                                    Label::new(format!("Commit {}", ix + 1))
                                        .size(LabelSize::Small)
                                        .semibold()
                                        .color(Color::Muted),
                                ),
                            )
                            .child(
                                Button::new(("planned-commit", ix), "Commit")
                                    .icon(IconName::Check)
                                    .size(ButtonSize::Compact)
                                    .disabled(busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.commit_planned(ix, false, cx)
                                    })),
                            )
                            .child(
                                IconButton::new(("planned-drop", ix), IconName::Close)
                                    .size(ButtonSize::Compact)
                                    .tooltip("Remove from the plan. The files stay as they are")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.plan.remove(ix);
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(planned.message.clone())
                    .children(files)
            })
            .collect();
        v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(
                h_flex()
                    .flex_none()
                    .px_3()
                    .pb_2()
                    .gap_2()
                    .child(
                        Icon::new(IconName::Sparkles)
                            .size(IconSize::Small)
                            .color(Color::Accent),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            Label::new(if total == 1 {
                                "1 suggested commit".into()
                            } else {
                                format!("{total} suggested commits")
                            })
                            .size(LabelSize::Small)
                            .semibold()
                            .truncate(),
                        ),
                    ),
            )
            .child(
                ui::Faded::new(
                    "commit-plan",
                    div()
                        .size_full()
                        .child(v_flex().w_full().px_2().pb_2().gap_2().children(cards)),
                )
                .color(cx.theme().colors.surface)
                .flex_1()
                .min_h_0()
                .w_full(),
            )
            .child(
                h_flex()
                    .flex_none()
                    .w_full()
                    .p_2()
                    .gap_1()
                    .border_t_1()
                    .border_color(colors.border_variant)
                    .child(
                        div().flex_1().min_w_0().child(
                            Button::new(
                                "plan-commit",
                                if total == 1 {
                                    "Commit it".into()
                                } else {
                                    format!("Commit all {total}")
                                },
                            )
                            .icon(IconName::Check)
                            .style(ButtonStyle::Filled)
                            .full_width()
                            .disabled(busy)
                            .on_click(
                                cx.listener(|this, _, _, cx| this.commit_planned(0, true, cx)),
                            ),
                        ),
                    )
                    .child(
                        Button::new("plan-discard", "Discard")
                            .style(ButtonStyle::Subtle)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.plan.clear();
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }

    fn toggle_amend(&mut self, cx: &mut Context<Self>) {
        self.amend = !self.amend;
        let root = self.git.read(cx).root.clone();
        if let Some(root) = root.filter(|_| self.amend && self.message.read(cx).is_empty()) {
            let last = git::query(cx, move || git::run(&root, &["log", "-1", "--format=%B"]));
            cx.spawn(async move |this, cx| {
                let last = last.await.unwrap_or_default();
                this.update(cx, |this, cx| {
                    if this.amend && this.message.read(cx).is_empty() {
                        this.message
                            .update(cx, |input, cx| input.set_text(last.trim(), cx));
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
        cx.notify();
    }

    fn confirm(
        &self,
        question: String,
        answer: &'static str,
        label: &'static str,
        command: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let reply = window.prompt(
            PromptLevel::Warning,
            &question,
            Some("This cannot be undone."),
            &[answer, "Cancel"],
            cx,
        );
        let git = self.git.clone();
        cx.spawn(async move |_, cx| {
            if reply.await == Ok(0) {
                git.update(cx, |git, cx| git.act(label, vec![command], cx))
                    .ok();
            }
        })
        .detach();
    }

    fn discard(&self, entry: &Entry, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.git.read(cx).root.clone() else {
            return;
        };
        if entry.unstaged == Some('U') {
            crate::explorer::trash(root.join(&entry.path), window, cx);
            return;
        }
        let question = format!("Discard the changes in “{}”?", entry.path);
        self.confirm(
            question,
            "Discard changes",
            "Changes discarded",
            git::args(&["restore", "--", &entry.path]),
            window,
            cx,
        );
    }

    fn open(&self, section: Section, entry: &Entry, window: &mut Window, cx: &mut App) {
        let Some(root) = self.git.read(cx).root.clone() else {
            return;
        };
        let path = root.join(&entry.path);
        if section == Section::Conflicts {
            act(window, cx, move |workspace, window, cx| {
                workspace.open(path, None, window, cx)
            });
            return;
        }
        let old = entry.original.as_ref().unwrap_or(&entry.path);
        let (left, right, note) = if section == Section::Staged {
            let left = if entry.staged == Some('A') {
                Side::Empty
            } else {
                Side::Object(format!("HEAD:{old}"))
            };
            let gone = entry.staged == Some('D');
            (
                left,
                if gone {
                    Side::Empty
                } else {
                    Side::Object(format!(":{}", entry.path))
                },
                "staged",
            )
        } else {
            let left = if entry.unstaged == Some('U') {
                Side::Empty
            } else {
                Side::Object(format!(":{}", entry.path))
            };
            (left, Side::Disk(path.clone()), "changes")
        };
        act(window, cx, move |workspace, window, cx| {
            workspace.open_diff(path, note, left, right, window, cx)
        });
    }

    fn unstage(&self, paths: &[&str], cx: &mut App) {
        let mut command = vec!["reset", "--quiet", "--"];
        command.extend(paths);
        self.act("Unstaged", &[&command], cx);
    }

    fn render_rows(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        range
            .filter_map(|ix| {
                Some(match self.rows.get(ix)?.clone() {
                    Row::Header(section, count) => self.render_header(ix, section, count, cx),
                    Row::Folder(section, folder) => self.render_folder(ix, section, folder, cx),
                    Row::File(section, entry, depth) => {
                        self.render_file(ix, section, entry, depth, cx)
                    }
                    Row::Stash(name, text) => self.render_stash(ix, name, text, cx),
                    Row::Commit(commit) => self.render_commit(ix, commit, cx),
                })
            })
            .collect()
    }

    fn button(id: &'static str, ix: usize, icon: IconName, tip: &'static str) -> IconButton {
        IconButton::new((id, ix), icon)
            .size(ButtonSize::Compact)
            .icon_size(IconSize::XSmall)
            .tooltip(tip)
    }

    fn render_header(
        &self,
        ix: usize,
        section: Section,
        count: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors;
        let open = !self.closed.contains(&section);
        h_flex()
            .id(("git-section", ix))
            .w_full()
            .h(ui::list_row_height(cx))
            .pl_1p5()
            .pr_1()
            .gap_1p5()
            .rounded_md()
            .cursor_pointer()
            .hover(|style| style.bg(colors.element_hover))
            .child(
                Icon::new(if open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .size(IconSize::XSmall),
            )
            .child(
                Label::new(section.title())
                    .size(LabelSize::Small)
                    .semibold()
                    .color(Color::Muted),
            )
            .when(count > 0, |this| {
                this.child(CountBadge::new(count).color(Color::Muted))
            })
            .child(div().flex_1())
            .when(section == Section::Staged, |this| {
                this.child(
                    Self::button("unstage-all", ix, IconName::Minus, "Unstage all").on_click(
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.act("Unstaged", &[&["reset", "--quiet"]], cx)
                        }),
                    ),
                )
            })
            .when(section == Section::Changes, |this| {
                this.child(
                    Self::button("discard-all", ix, IconName::Undo, "Discard all changes")
                        .on_click(cx.listener(|this, _, window, cx| {
                            cx.stop_propagation();
                            let question =
                                "Discard every unstaged change in tracked files?".to_string();
                            this.confirm(
                                question,
                                "Discard all",
                                "Changes discarded",
                                git::args(&["restore", "."]),
                                window,
                                cx,
                            )
                        })),
                )
                .child(
                    Self::button("stage-all", ix, IconName::Plus, "Stage all").on_click(
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.act("Staged", &[&["add", "-A"]], cx)
                        }),
                    ),
                )
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.closed.remove(&section) {
                    this.closed.insert(section);
                }
                this.load(cx);
            }))
            .into_any_element()
    }

    fn render_folder(
        &self,
        ix: usize,
        section: Section,
        folder: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = (section, folder.clone());
        let open = !self.folded.contains(&key);
        ListItem::new(("git-folder", ix))
            .toggle(Some(open))
            .start_slot(
                Icon::new(if open {
                    IconName::FolderOpen
                } else {
                    IconName::Folder
                })
                .size(IconSize::Small),
            )
            .child(Label::new(folder).color(Color::Muted).truncate())
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.folded.remove(&key) {
                    this.folded.insert(key.clone());
                }
                this.load(cx);
            }))
            .into_any_element()
    }

    fn render_file(
        &self,
        ix: usize,
        section: Section,
        entry: Entry,
        depth: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors;
        let (folder, name) = entry.path.rsplit_once('/').unwrap_or(("", &entry.path));
        let (icon, color) = file_icon(name);
        let staged = section == Section::Staged;
        let single = Entry {
            unstaged: entry.unstaged.filter(|_| !staged),
            ..entry.clone()
        };
        let (code, mark) = status_mark(&single);
        let stats = self
            .git
            .read(cx)
            .stats
            .get(&(staged, entry.path.clone()))
            .copied();
        let group = SharedString::from(format!("git-row-{ix}"));
        let (opened, discarded, menu_entry, moved) =
            (entry.clone(), entry.clone(), entry.clone(), entry.clone());
        let weak = cx.entity().downgrade();
        let small = |text: String, color: Color| {
            Label::new(text).size(LabelSize::XSmall).color(color).mono()
        };
        let item = ListItem::new(("git-file", ix))
            .depth(depth)
            .start_slot(Icon::new(icon).size(IconSize::Small).color(color))
            .child(Label::new(name.to_string()).color(if code == 'D' {
                Color::Muted
            } else {
                Color::Default
            }))
            .child(
                Label::new(if depth > 0 {
                    String::new()
                } else {
                    folder.to_string()
                })
                .size(LabelSize::XSmall)
                .color(Color::Placeholder)
                .truncate(),
            )
            .end_slot(
                h_flex()
                    .gap_1()
                    .group_hover(group.clone(), |style| style.invisible())
                    .children(
                        stats
                            .filter(|(added, _)| *added > 0)
                            .map(|(added, _)| small(format!("+{added}"), Color::Success)),
                    )
                    .children(
                        stats
                            .filter(|(_, removed)| *removed > 0)
                            .map(|(_, removed)| small(format!("−{removed}"), Color::Danger)),
                    )
                    .child(div().w(px(10.)).child(small(code.to_string(), mark))),
            )
            .on_click(
                cx.listener(move |this, _, window, cx| this.open(section, &opened, window, cx)),
            )
            .context_menu(move |menu, _, _| {
                file_menu(menu, section, menu_entry.clone(), weak.clone())
            });
        let actions = h_flex()
            .absolute()
            .right_1()
            .top_0()
            .bottom_0()
            .my(px(2.))
            .invisible()
            .group_hover(group.clone(), |style| style.visible())
            .bg(colors.elevated)
            .border_1()
            .border_color(colors.border_variant)
            .rounded_md()
            .when(section == Section::Changes, |this| {
                this.child(
                    Self::button("discard", ix, IconName::Undo, "Discard changes").on_click(
                        cx.listener(move |this, _, window, cx| {
                            this.discard(&discarded, window, cx)
                        }),
                    ),
                )
            })
            .child(if staged {
                Self::button("unstage", ix, IconName::Minus, "Unstage").on_click(cx.listener(
                    move |this, _, _, cx| {
                        let paths: Vec<&str> = std::iter::once(moved.path.as_str())
                            .chain(moved.original.as_deref())
                            .collect();
                        this.unstage(&paths, cx)
                    },
                ))
            } else {
                Self::button("stage", ix, IconName::Plus, "Stage").on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.act("Staged", &[&["add", "-A", "--", &moved.path]], cx)
                    },
                ))
            });
        div()
            .id(("git-slot", ix))
            .w_full()
            .group(group)
            .relative()
            .child(item)
            .child(actions)
            .into_any_element()
    }

    fn render_stash(
        &self,
        ix: usize,
        name: String,
        text: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let group = SharedString::from(format!("git-row-{ix}"));
        let (applied, dropped, titled) = (name.clone(), name.clone(), text.clone());
        div()
            .group(group.clone())
            .relative()
            .child(
                ListItem::new(("git-stash", ix))
                    .start_slot(Icon::new(IconName::Layers).size(IconSize::Small))
                    .child(Label::new(text).truncate()),
            )
            .child(
                h_flex()
                    .absolute()
                    .right_1()
                    .top_0()
                    .h_full()
                    .invisible()
                    .group_hover(group, |style| style.visible())
                    .bg(cx.theme().colors.elevated)
                    .rounded_md()
                    .child(
                        Self::button("stash-pop", ix, IconName::Upload, "Apply and remove")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.act("Stash applied", &[&["stash", "pop", &applied]], cx)
                            })),
                    )
                    .child(
                        Self::button("stash-drop", ix, IconName::Trash, "Delete stash").on_click(
                            cx.listener(move |this, _, window, cx| {
                                let command = git::args(&["stash", "drop", &dropped]);
                                this.confirm(
                                    format!("Delete “{titled}”?"),
                                    "Delete stash",
                                    "Stash deleted",
                                    command,
                                    window,
                                    cx,
                                )
                            }),
                        ),
                    ),
            )
            .into_any_element()
    }

    fn render_commit(&self, ix: usize, commit: Commit, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        let ahead = self.git.read(cx).status.ahead;
        let start = self
            .rows
            .iter()
            .position(|row| matches!(row, Row::Commit(_)))
            .unwrap_or(ix);
        let outgoing = ix - start < ahead;
        let hash = commit.hash.clone();
        h_flex()
            .id(("git-recent", ix))
            .w_full()
            .h(ui::list_row_height(cx))
            .px_2()
            .gap_2()
            .rounded_md()
            .cursor_pointer()
            .hover(|style| style.bg(colors.element_hover))
            .child(
                div()
                    .flex_none()
                    .size(px(7.))
                    .rounded_full()
                    .border_1()
                    .border_color(colors.accent)
                    .when(!outgoing, |this| this.bg(colors.accent)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Label::new(commit.subject.clone()).truncate()),
            )
            .when(outgoing, |this| {
                this.child(
                    Icon::new(IconName::ArrowUp)
                        .size(IconSize::XSmall)
                        .color(Color::Accent),
                )
            })
            .child(
                Label::new(git::ago(commit.time).replace(" ago", ""))
                    .size(LabelSize::XSmall)
                    .color(Color::Placeholder),
            )
            .hoverable_tooltip(CommitCard::build(self.git.downgrade(), commit.hash, None))
            .on_click(move |_, window, cx| {
                let hash = hash.clone();
                act(window, cx, move |workspace, window, cx| {
                    workspace.reveal_commit(hash, window, cx)
                });
            })
            .into_any_element()
    }

    fn render_branch(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let git = self.git.read(cx);
        let status = git.status.clone();
        let busy = git.busy.is_some();
        let remote = git.web.is_some() || status.upstream.is_some();
        let publish = status.upstream.is_none();
        let branch = status.branch.clone();
        let count = |label: String, id: &'static str, icon: IconName, tip: String| {
            Button::new(id, label)
                .icon(icon)
                .size(ButtonSize::Compact)
                .style(ButtonStyle::Ghost)
                .disabled(busy)
                .tooltip(tip)
        };
        h_flex()
            .px_2()
            .pb_2()
            .gap_0p5()
            .child(
                h_flex().flex_1().min_w_0().overflow_hidden().child(
                    Button::new("git-branch", status.branch.clone())
                        .icon(IconName::GitBranch)
                        .end_icon(IconName::ChevronDown)
                        .style(ButtonStyle::Ghost)
                        .size(ButtonSize::Compact)
                        .tooltip("Switch or create a branch")
                        .on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(workspace::SwitchBranch), cx)
                        }),
                ),
            )
            .when(busy, |this| {
                this.child(
                    div()
                        .px_1()
                        .child(Spinner::new().id("git-panel-busy").size(IconSize::XSmall)),
                )
            })
            .when(remote && !publish, |this| {
                this.child(
                    count(
                        status.behind.to_string(),
                        "git-pull",
                        IconName::ArrowDown,
                        "Pull".into(),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.act("Pulled", &[&["pull", "--ff-only"]], cx)
                    })),
                )
                .child(
                    count(
                        status.ahead.to_string(),
                        "git-push",
                        IconName::ArrowUp,
                        "Push".into(),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.act("Pushed", &[&["push"]], cx))),
                )
            })
            .when(remote && publish && !status.branch.is_empty(), |this| {
                this.child(
                    count(
                        "Publish".into(),
                        "git-publish",
                        IconName::Upload,
                        "Push this branch for the first time".into(),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.act(
                            "Published",
                            &[&["push", "--set-upstream", "origin", &branch]],
                            cx,
                        )
                    })),
                )
            })
            .when(remote, |this| {
                this.child(
                    IconButton::new("git-fetch", IconName::Refresh)
                        .size(ButtonSize::Compact)
                        .disabled(busy)
                        .tooltip("Fetch")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.git.update(cx, |git, cx| git.fetch(cx))
                        })),
                )
            })
    }
}

fn file_menu(
    menu: ContextMenu,
    section: Section,
    entry: Entry,
    panel: gpui::WeakEntity<GitPanel>,
) -> ContextMenu {
    type Run = fn(&mut GitPanel, Section, &Entry, &mut Window, &mut Context<GitPanel>);
    let run = |run: Run| {
        let (panel, entry) = (panel.clone(), entry.clone());
        move |window: &mut Window, cx: &mut App| {
            panel
                .update(cx, |this, cx| run(this, section, &entry, window, cx))
                .ok();
        }
    };
    let menu = menu
        .entry(
            "Open changes",
            Some(IconName::GitCompare),
            run(|this, section, entry, window, cx| this.open(section, entry, window, cx)),
        )
        .entry(
            "Open file",
            Some(IconName::FileCode),
            run(|this, _, entry, window, cx| {
                if let Some(path) = this
                    .git
                    .read(cx)
                    .root
                    .as_ref()
                    .map(|root| root.join(&entry.path))
                {
                    act(window, cx, move |workspace, window, cx| {
                        workspace.open(path, None, window, cx)
                    });
                }
            }),
        )
        .entry(
            "File history",
            Some(IconName::History),
            run(|this, _, entry, window, cx| {
                if let Some(path) = this
                    .git
                    .read(cx)
                    .root
                    .as_ref()
                    .map(|root| root.join(&entry.path))
                {
                    act(window, cx, move |workspace, window, cx| {
                        workspace.open_graph(Some(path), window, cx)
                    });
                }
            }),
        )
        .separator();
    let menu = if section == Section::Conflicts {
        menu.entry(
            "Use the whole current version",
            Some(IconName::Check),
            run(|this, _, entry, _, cx| this.take_side(true, entry, cx)),
        )
        .entry(
            "Use the whole incoming version",
            Some(IconName::Check),
            run(|this, _, entry, _, cx| this.take_side(false, entry, cx)),
        )
        .entry(
            "Mark as resolved",
            Some(IconName::CheckCircle),
            run(|this, _, entry, _, cx| {
                this.act(
                    "Marked as resolved",
                    &[&["add", "-A", "--", &entry.path]],
                    cx,
                )
            }),
        )
    } else if section == Section::Staged {
        menu.entry(
            "Unstage",
            Some(IconName::Minus),
            run(|this, _, entry, _, cx| this.unstage(&[&entry.path], cx)),
        )
    } else {
        menu.entry(
            "Stage",
            Some(IconName::Plus),
            run(|this, _, entry, _, cx| {
                this.act("Staged", &[&["add", "-A", "--", &entry.path]], cx)
            }),
        )
    };
    let menu = menu.entry(
        "Copy path",
        Some(IconName::Copy),
        run(|_, _, entry, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(entry.path.clone()))
        }),
    );
    let menu = if entry.unstaged == Some('U') {
        menu.entry(
            "Add to .gitignore",
            Some(IconName::EyeOff),
            run(|this, _, entry, _, cx| {
                let Some(file) = this
                    .git
                    .read(cx)
                    .root
                    .as_ref()
                    .map(|root| root.join(".gitignore"))
                else {
                    return;
                };
                let old = std::fs::read_to_string(&file).unwrap_or_default();
                let gap = if old.is_empty() || old.ends_with('\n') {
                    ""
                } else {
                    "\n"
                };
                let outcome = std::fs::write(&file, format!("{old}{gap}/{}\n", entry.path));
                this.git.update(cx, |git, cx| {
                    if let Err(error) = outcome {
                        cx.emit(GitEvent::Failed(error.to_string()));
                    }
                    git.refresh(cx);
                });
            }),
        )
    } else {
        menu
    };
    if section != Section::Changes {
        return menu;
    }
    menu.separator().item(
        ContextMenuItem::new("Discard changes")
            .icon(IconName::Undo)
            .danger()
            .on_click(run(|this, _, entry, window, cx| {
                this.discard(entry, window, cx)
            })),
    )
}

fn more_menu(menu: ContextMenu, git: &Entity<Git>) -> ContextMenu {
    let item = |menu: ContextMenu,
                label: &'static str,
                icon: IconName,
                done: &'static str,
                command: &'static [&'static str]| {
        let git = git.clone();
        menu.entry(label, Some(icon), move |_, cx| {
            git.update(cx, |git, cx| git.act(done, vec![git::args(command)], cx))
        })
    };
    let menu = item(
        menu,
        "Pull with rebase",
        IconName::ArrowDown,
        "Pulled",
        &["pull", "--rebase"],
    );
    let menu = item(
        menu,
        "Pull with merge",
        IconName::ArrowDown,
        "Pulled",
        &["pull", "--no-rebase", "--no-edit"],
    )
    .separator();
    let menu = item(
        menu,
        "Stash changes",
        IconName::Layers,
        "Stashed",
        &["stash", "push", "--include-untracked"],
    );
    let menu = item(
        menu,
        "Undo last commit",
        IconName::Undo,
        "Last commit undone, its changes are staged",
        &["reset", "--soft", "HEAD~1"],
    )
    .separator();
    menu.item(
        ContextMenuItem::new("Show as tree")
            .icon(IconName::ListTree)
            .on_click(|_, cx| settings::toggle("git_tree", cx)),
    )
    .action(
        "Git graph",
        Some(IconName::Workflow),
        Box::new(workspace::OpenGraph),
    )
    .entry("Git settings", Some(IconName::Settings), |window, cx| {
        act(window, cx, |workspace, window, cx| {
            workspace.show_settings(crate::settings::view::Section::Git, window, cx)
        })
    })
}

impl Render for GitPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let choice = self
            .repos
            .clone()
            .map(|(name, others)| workspace::RepoChoice { name, others });
        if self.git.read(cx).root.is_none() {
            let empty = EmptyState::new(
                IconName::GitBranch,
                "No repository",
                self.place.as_ref().map_or(
                    "Open a folder inside a Git repository.".to_string(),
                    |place| format!("{place} does not use Git yet."),
                ),
            )
            .action(
                Button::new("git-init", "Initialize repository")
                    .icon(IconName::Plus)
                    .on_click(|_, window, cx| {
                        act(window, cx, |workspace: &mut Workspace, _, cx| {
                            workspace.init_repository(cx)
                        })
                    }),
            );
            return v_flex()
                .size_full()
                .when(choice.is_some(), |this| {
                    this.child(SectionHeader::new("").lead(choice))
                })
                .child(div().flex_1().min_h_0().child(empty))
                .into_any_element();
        }
        let label = match (self.amend, self.has(Section::Staged)) {
            (true, _) => "Amend commit",
            (_, true) => "Commit staged",
            _ => "Commit all",
        };
        let label = match &self.place {
            Some(place) => format!("{label} in {place}"),
            None => label.into(),
        };
        let ready = self.can_commit(cx);
        let known = !self.git.read(cx).status.branch.is_empty();
        let clean = known
            && !(self.has(Section::Staged)
                || self.has(Section::Changes)
                || self.has(Section::Conflicts));
        let menu_git = self.git.clone();
        let weak = cx.entity().downgrade();
        let count = self.rows.len();
        v_flex()
            .size_full()
            .child(
                SectionHeader::new("SOURCE CONTROL")
                    .lead(choice)
                    .action(
                        IconButton::new("git-tree", IconName::ListTree)
                            .size(ButtonSize::Compact)
                            .selected(settings::flag("git_tree", cx))
                            .tooltip("Group by folder")
                            .on_click(|_, _, cx| settings::toggle("git_tree", cx)),
                    )
                    .action(
                        IconButton::new("git-graph", IconName::Workflow)
                            .size(ButtonSize::Compact)
                            .tooltip_with_action("Git graph", &workspace::OpenGraph, cx)
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(workspace::OpenGraph), cx)
                            }),
                    )
                    .action(
                        IconButton::new("git-more", IconName::Ellipsis)
                            .size(ButtonSize::Compact)
                            .tooltip("More actions")
                            .on_click(move |event, window, cx| {
                                let git = menu_git.clone();
                                deploy_context_menu(
                                    event.position(),
                                    window,
                                    cx,
                                    move |menu, _, _| more_menu(menu, &git),
                                );
                            }),
                    ),
            )
            .child(self.render_branch(cx))
            .children(self.render_doing(cx))
            .child(
                v_flex()
                    .flex_none()
                    .key_context("CommitMessage")
                    .when(!self.plan.is_empty(), |this| this.hidden())
                    .on_action(
                        cx.listener(|this, _: &CommitChanges, _, cx| {
                            this.commit(After::Nothing, cx)
                        }),
                    )
                    .px_2()
                    .pb_2()
                    .gap_1p5()
                    .child(self.message.clone())
                    .children(self.render_writer(cx))
                    .child(
                        h_flex()
                            .gap_1()
                            .child(
                                div().flex_1().min_w_0().child(
                                    Button::new("git-commit", label)
                                        .icon(IconName::Check)
                                        .style(ButtonStyle::Filled)
                                        .full_width()
                                        .disabled(!ready)
                                        .tooltip(if cfg!(target_os = "macos") {
                                            "⌘ Enter"
                                        } else {
                                            "Ctrl Enter"
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.commit(After::Nothing, cx)
                                        })),
                                ),
                            )
                            .child(
                                IconButton::new("git-commit-more", IconName::ChevronDown)
                                    .style(ButtonStyle::Subtle)
                                    .tooltip("More ways to commit")
                                    .on_click(move |event, window, cx| {
                                        let weak = weak.clone();
                                        deploy_context_menu(
                                            event.position(),
                                            window,
                                            cx,
                                            move |menu, _, cx| {
                                                let amend = weak
                                                    .upgrade()
                                                    .is_some_and(|panel| panel.read(cx).amend);
                                                let commit = |after: After| {
                                                    let weak = weak.clone();
                                                    move |_: &mut Window, cx: &mut App| {
                                                        weak.update(cx, |this, cx| {
                                                            this.commit(after, cx)
                                                        })
                                                        .ok();
                                                    }
                                                };
                                                let toggled = weak.clone();
                                                menu.item(
                                                    ContextMenuItem::new("Commit and push")
                                                        .icon(IconName::Upload)
                                                        .disabled(!ready)
                                                        .on_click(commit(After::Push)),
                                                )
                                                .item(
                                                    ContextMenuItem::new("Commit, pull and push")
                                                        .icon(IconName::RefreshCcw)
                                                        .disabled(!ready)
                                                        .on_click(commit(After::Sync)),
                                                )
                                                .separator()
                                                .item(
                                                    ContextMenuItem::new("Amend the last commit")
                                                        .checked(amend)
                                                        .on_click(move |_, cx| {
                                                            toggled
                                                                .update(cx, |this, cx| {
                                                                    this.toggle_amend(cx)
                                                                })
                                                                .ok();
                                                        }),
                                                )
                                            },
                                        );
                                    }),
                            ),
                    ),
            )
            .when(clean, |this| {
                this.child(
                    h_flex()
                        .px_3()
                        .pb_2()
                        .gap_2()
                        .child(
                            Icon::new(IconName::CheckCircle)
                                .size(IconSize::Small)
                                .color(Color::Success),
                        )
                        .child(
                            Label::new("Nothing to commit")
                                .size(LabelSize::Small)
                                .color(Color::Muted),
                        ),
                )
            })
            .child(if self.plan.is_empty() {
                uniform_list(
                    "git-rows",
                    count,
                    cx.processor(|this, range: Range<usize>, _, cx| this.render_rows(range, cx)),
                )
                .track_scroll(self.scroll.clone())
                .size_full()
                .px_1p5()
                .pb_2()
                .into_any_element()
                .with_bar("git-bar", &self.scroll)
                .into_any_element()
            } else {
                self.render_plan(cx)
            })
            .into_any_element()
    }
}
