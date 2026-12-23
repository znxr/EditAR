use std::path::{Path, PathBuf};

use gpui::{FocusHandle, Focusable, ObjectFit, PathPromptOptions, ScrollHandle, Subscription, img};
use ui::{EmptyState, Switch, prelude::*};

use super::{
    Account, Found, Link, Move, Source, Ticket,
    composer::{Composer, ComposerEvent},
};
use crate::{
    agent::prose::Weave,
    git::{self, Git, pulls::view::PullView},
    palette::Item as Entry,
    settings,
    viewer::markdown::{self, Segment},
    workspace::act,
};

struct Start {
    branch: Entity<TextInput>,
    base: Option<String>,
    clean: bool,
    to: Option<Move>,
    hand: bool,
}

pub struct TicketView {
    pub git: Entity<Git>,
    pub ticket: Ticket,
    found: Option<Result<Found, SharedString>>,
    prose: (Vec<Segment>, Vec<Vec<Segment>>),
    images: Vec<PathBuf>,
    start: Option<Start>,
    comment: Entity<Composer>,
    links: Option<Vec<Link>>,
    choosing: Option<After>,
    waiting: Option<After>,
    busy: bool,
    issue: Option<SharedString>,
    scroll: ScrollHandle,
    focus: FocusHandle,
    _subscriptions: [Subscription; 2],
}

#[derive(Clone, Copy, PartialEq)]
enum After {
    Start,
    Hand,
}

impl Focusable for TicketView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TicketView {
    pub fn new(git: Entity<Git>, ticket: Ticket, cx: &mut Context<Self>) -> Self {
        let hint = "Write a comment… @ mentions someone";
        let comment = cx.new(|cx| Composer::new(hint, 10, cx));
        let mut this = Self {
            _subscriptions: [
                cx.subscribe(&comment, |this, _, event, cx| match event {
                    ComposerEvent::Changed => cx.notify(),
                    ComposerEvent::Wanted => this.meet(cx),
                    ComposerEvent::Send => this.send_comment(cx),
                }),
                Self::follow(&git, cx),
            ],
            git,
            ticket,
            found: None,
            prose: Default::default(),
            images: Vec::new(),
            start: None,
            comment,
            links: None,
            choosing: None,
            waiting: None,
            busy: false,
            issue: None,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle().tab_stop(true),
        };
        this.refresh(cx);
        this
    }

    fn follow(git: &Entity<Git>, cx: &mut Context<Self>) -> Subscription {
        cx.subscribe(git, |this, _, event, cx| {
            if matches!(event, git::GitEvent::Changed) {
                if this.git.read(cx).root.is_some() {
                    this.load_links(cx);
                } else if let Some(after) = this.waiting.take() {
                    this.choosing = Some(after);
                    this.issue = Some(
                        "That folder is not a Git repository, so it cannot have a branch for the ticket. Choose another one.".into(),
                    );
                }
                cx.notify();
            }
        })
    }

    fn load_links(&mut self, cx: &mut Context<Self>) {
        let Some(Ok(found)) = &self.found else {
            return;
        };
        let ids = (found.uid.clone(), self.ticket.key.clone());
        let git = self.git.read(cx);
        let (root, web) = (git.root.clone(), git.web.clone());
        let account = Account::load(self.ticket.source, web.clone(), cx);
        cx.spawn(async move |this, cx| {
            let Some(account) = account.await else {
                return;
            };
            let work = move || account.links(&ids, root.as_deref(), web.as_deref());
            let Ok(work) = cx.update(|cx| git::query(cx, work)) else {
                return;
            };
            let links = work.await;
            this.update(cx, |this, cx| {
                this.links = Some(links);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn meet(&mut self, cx: &mut Context<Self>) {
        let id = self.ticket.id.clone();
        self.work(
            move |account| Ok(account.people(&id, false)),
            |this, found, cx| {
                let found = found.map_err(Into::into);
                this.comment.update(cx, |input, cx| input.meet(found, cx));
            },
            cx,
        );
    }

    fn choose_person(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.ticket.id.clone();
        let handle = window.window_handle();
        self.work(
            move |account| account.people(&id, false),
            move |_, people, cx| {
                let weak = cx.weak_entity();
                let entry = move |icon, name: String, detail: &'static str, id: Option<String>| {
                    let weak = weak.clone();
                    Entry::new(icon, name, detail, move |_, _, cx| {
                        let id = id.clone();
                        weak.update(cx, |this, cx| this.assign(id, cx)).ok();
                    })
                };
                let mut all: Vec<_> = people
                    .into_iter()
                    .map(|one| {
                        let you = if one.me { "you" } else { "" };
                        entry(IconName::User, one.name, you, Some(one.id))
                    })
                    .collect();
                all.push(entry(IconName::Minus, "No one".into(), "", None));
                cx.defer(move |cx| {
                    handle
                        .update(cx, |_, window, cx| {
                            act(window, cx, |workspace, window, cx| {
                                workspace.pick("Assign it to…".into(), all, window, cx)
                            })
                        })
                        .ok();
                });
            },
            cx,
        );
    }

    fn assign(&mut self, who: Option<String>, cx: &mut Context<Self>) {
        let id = self.ticket.id.clone();
        self.work(
            move |account| account.assign(&id, who.as_deref()),
            |this, (), cx| this.refresh(cx),
            cx,
        );
    }

    fn bring(&mut self, root: PathBuf, after: After, window: &mut Window, cx: &mut Context<Self>) {
        (self.choosing, self.start, self.issue) = (None, None, None);
        self.waiting = Some(after);
        let view = cx.entity();
        act(window, cx, move |workspace, window, cx| {
            workspace.add_folder(root, window, cx);
            let git = workspace.git.clone();
            view.update(cx, |this, cx| {
                this._subscriptions[1] = Self::follow(&git, cx);
                this.git = git;
                cx.notify();
            });
            workspace.open_ticket(view, window, cx);
        });
    }

    fn want(&mut self, after: After, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(root) = &self.git.read(cx).root {
            self.ticket.keep_project(root);
            return match after {
                After::Start => self.prepare(window, cx),
                After::Hand => self.hand(window, cx),
            };
        }
        match self.ticket.project() {
            Some(root) if self.waiting.is_none() => self.bring(root, after, window, cx),
            _ => {
                (self.choosing, self.waiting) = (Some(after), None);
                cx.notify();
            }
        }
    }

    fn visit(&mut self, link: &Link, window: &mut Window, cx: &mut Context<Self>) {
        let git = self.git.read(cx);
        if let Some(number) = link.pull {
            let web = git.web.clone();
            let ours = web.filter(|web| link.url.starts_with(&format!("{web}/pull/")));
            let (Some(web), Some(number)) = (ours, number) else {
                return crate::os::browse(&link.url, cx);
            };
            let git = self.git.clone();
            let view = cx.new(|cx| PullView::new(git, web, number, cx));
            return act(window, cx, move |workspace, window, cx| {
                workspace.open_pull(view, window, cx)
            });
        }
        if link.here.is_none() {
            return crate::os::browse(&link.url, cx);
        }
        let switch = vec![git::args(&["switch", &link.name])];
        self.git
            .update(cx, |git, cx| git.act("Switch branch", switch, cx));
    }

    pub fn title(&self) -> SharedString {
        format!("{} {}", self.ticket.key, self.ticket.title).into()
    }

    fn work<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(Account) -> Result<T, String> + Send + 'static,
        then: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.busy = true;
        self.issue = None;
        let web = self.git.read(cx).web.clone();
        let account = Account::load(self.ticket.source, web, cx);
        cx.spawn(async move |this, cx| {
            let done = match account.await {
                Some(account) => {
                    let Ok(task) = cx.update(|cx| git::query(cx, move || work(account))) else {
                        return;
                    };
                    task.await
                }
                None => Err("This service is not connected any more.".into()),
            };
            this.update(cx, |this, cx| {
                this.busy = false;
                match done {
                    Ok(done) => then(this, done, cx),
                    Err(error) if this.found.is_none() => this.found = Some(Err(error.into())),
                    Err(error) => this.issue = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let id = self.ticket.id.clone();
        self.work(
            move |account| {
                let found = account.find(&id)?;
                let images = account.pictures(&found);
                Ok((found, images))
            },
            |this, (found, images), cx| {
                let place = std::mem::take(&mut this.ticket.place);
                this.ticket = found.ticket.clone();
                if this.ticket.place.is_empty() {
                    this.ticket.place = place;
                }
                this.prose = (
                    markdown::segments(&found.body),
                    found
                        .talk
                        .iter()
                        .map(|one| markdown::segments(&one.text))
                        .collect(),
                );
                this.images = images;
                this.found = Some(Ok(found));
                this.load_links(cx);
            },
            cx,
        );
    }

    fn shift(&mut self, to: String, cx: &mut Context<Self>) {
        let id = self.ticket.id.clone();
        self.work(
            move |account| account.shift(&id, &to),
            |this, (), cx| this.refresh(cx),
            cx,
        );
    }

    fn send_comment(&mut self, cx: &mut Context<Self>) {
        let (id, text) = (self.ticket.id.clone(), self.comment.read(cx).text(cx));
        if self.busy || text.is_empty() {
            return;
        }
        self.work(
            move |account| account.comment(&id, &text),
            |this, (), cx| {
                let input = this.comment.read(cx).input.clone();
                input.update(cx, |input, cx| input.clear(cx));
                this.refresh(cx)
            },
            cx,
        );
    }

    fn hand(&self, window: &mut Window, cx: &mut App) {
        if let Some(Ok(found)) = &self.found {
            let text = found.brief(&self.images);
            act(window, cx, |workspace, window, cx| {
                workspace.draft_for_agent(text, window, cx)
            });
        }
    }

    fn prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Ok(found)) = &self.found else {
            return;
        };
        let known = self.links.iter().flatten().find(|one| one.here.is_some());
        let name = known.map_or(self.ticket.branch(), |one| one.name.clone());
        let branch = cx.new(|cx| TextInput::new(cx).mono().with_text(name));
        branch.read(cx).focus(window);
        let git = self.git.read(cx);
        let head = git
            .root
            .as_ref()
            .and_then(|root| git::run(root, &["rev-parse", "--abbrev-ref", "origin/HEAD"]).ok());
        let base = head
            .map(|head| head.trim().to_string())
            .filter(|head| head.starts_with("origin/") && *head != "origin/HEAD");
        self.start = Some(Start {
            branch,
            clean: base.is_some() && git.status.entries.is_empty(),
            base,
            to: found.moves.iter().find(|one| one.doing).cloned(),
            hand: false,
        });
        cx.notify();
    }

    fn begin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(start) = &self.start else {
            return;
        };
        let branch = start.branch.read(cx).text().trim().replace(' ', "-");
        let Some(root) = self.git.read(cx).root.clone() else {
            return;
        };
        if git::run(&root, &["check-ref-format", "--branch", &branch]).is_err() {
            self.issue = Some("That is not a valid name for a branch.".into());
            return cx.notify();
        }
        let local = format!("refs/heads/{branch}");
        let mut links = self.links.iter().flatten();
        let exists = links.any(|one| one.here.is_some() && one.name == branch)
            || git::run(&root, &["show-ref", "--verify", "--quiet", &local]).is_ok();
        let switch = match &start.base {
            _ if exists => git::args(&["switch", &branch]),
            Some(base) if start.clean => git::args(&["switch", "--no-track", "-c", &branch, base]),
            _ => git::args(&["switch", "-c", &branch]),
        };
        let note = format!("branch.{branch}.editar-ticket");
        let commands = vec![
            switch,
            git::args(&["config", &note, &self.ticket.mention()]),
        ];
        let (to, hand) = (start.to.clone(), start.hand);
        let weak = cx.weak_entity();
        let handle = window.window_handle();
        let then = move |cx: &mut gpui::AsyncApp| {
            handle
                .update(cx, |_, window, cx| {
                    weak.update(cx, |this, cx| {
                        this.start = None;
                        window.focus(&this.focus);
                        if hand {
                            this.hand(window, cx);
                        }
                        if let Some(to) = to {
                            this.shift(to.id, cx);
                        }
                        cx.notify();
                    })
                    .ok();
                })
                .ok();
        };
        self.git.update(cx, |git, cx| {
            git.act_with("Start branch", commands, Some(Box::new(then)), cx)
        });
    }

    fn render_start(&self, start: &Start, found: &Found, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        let row = |label: &'static str| {
            h_flex().w_full().gap_3().child(
                div()
                    .w(rems_from_px(90.))
                    .flex_none()
                    .child(Label::new(label).size(LabelSize::Small).color(Color::Muted)),
            )
        };
        let weak = cx.entity().downgrade();
        let set = move |change: fn(&mut Start, Option<Move>), to: Option<Move>| {
            let weak = weak.clone();
            move |_: &mut Window, cx: &mut App| {
                let to = to.clone();
                weak.update(cx, |this, cx| {
                    if let Some(start) = &mut this.start {
                        change(start, to);
                    }
                    cx.notify();
                })
                .ok();
            }
        };
        let current = self.git.read(cx).status.branch.clone();
        let root = self.git.read(cx).root.clone();
        let project = root.as_deref().and_then(Path::file_name);
        let project = project.unwrap_or_default().to_string_lossy().into_owned();
        let clean = start.base.clone().filter(|_| start.clean);
        let choose = start.to.as_ref().map(|one| &one.id);
        let goal =
            |one: Option<&Move>| one.map_or("Leave it as it is".into(), |one| one.name.clone());
        v_flex()
            .w_full()
            .p_4()
            .gap_3()
            .rounded_lg()
            .border_1()
            .border_color(colors.border)
            .bg(colors.surface)
            .child(
                row("Project")
                    .child(Label::new(project).size(LabelSize::Small).medium())
                    .child(
                        Button::new("start-project", "Change")
                            .style(ButtonStyle::Ghost)
                            .size(ButtonSize::Compact)
                            .on_click(cx.listener(|this, _, _, cx| {
                                (this.start, this.choosing) = (None, Some(After::Start));
                                cx.notify();
                            })),
                    ),
            )
            .child(row("Branch").child(div().flex_1().min_w_0().child(start.branch.clone())))
            .child(
                row("From").child(
                    Select::new("start-base", clean.unwrap_or(current.clone()))
                        .size(ButtonSize::Compact)
                        .options(start.base.iter().map(|base| {
                            SelectOption::new(base.clone())
                                .selected(start.clean)
                                .on_select(set(|start, _| start.clean = true, None))
                        }))
                        .option(
                            SelectOption::new(current)
                                .detail("where you are now")
                                .selected(!start.clean)
                                .on_select(set(|start, _| start.clean = false, None)),
                        ),
                ),
            )
            .when(!found.moves.is_empty(), |this| {
                this.child(
                    row("Ticket").child(
                        Select::new("start-move", goal(start.to.as_ref()))
                            .size(ButtonSize::Compact)
                            .option(
                                SelectOption::new(goal(None))
                                    .selected(choose.is_none())
                                    .on_select(set(|start, to| start.to = to, None)),
                            )
                            .options(found.moves.iter().map(|one| {
                                SelectOption::new(one.name.clone())
                                    .selected(choose == Some(&one.id))
                                    .on_select(set(|start, to| start.to = to, Some(one.clone())))
                            })),
                    ),
                )
            })
            .when(settings::flag("ai", cx), |this| {
                this.child(
                    row("Agent")
                        .child(Switch::new("start-hand", start.hand).on_click(cx.listener(
                            |this, _, _, cx| {
                                if let Some(start) = &mut this.start {
                                    start.hand = !start.hand;
                                }
                                cx.notify();
                            },
                        )))
                        .child(Label::new("Write the ticket in the chat").size(LabelSize::Small)),
                )
            })
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("start-go", "Start")
                            .style(ButtonStyle::Filled)
                            .disabled(self.busy || self.git.read(cx).busy.is_some())
                            .on_click(cx.listener(|this, _, window, cx| this.begin(window, cx))),
                    )
                    .child(
                        Button::new("start-cancel", "Cancel")
                            .style(ButtonStyle::Ghost)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.start = None;
                                window.focus(&this.focus);
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_projects(&self, after: After, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        let state = settings::state();
        let recents = state["recents"].as_array().into_iter().flatten();
        let mut all: Vec<PathBuf> = self.ticket.project().into_iter().collect();
        for path in recents.filter_map(|one| one.as_str()).map(PathBuf::from) {
            if !all.contains(&path) && path.is_dir() {
                all.push(path);
            }
        }
        all.truncate(8);
        v_flex()
            .w_full()
            .p_4()
            .gap_1()
            .rounded_lg()
            .border_1()
            .border_color(colors.border)
            .bg(colors.surface)
            .child(Label::new("In which project is this done?").semibold())
            .child(
                div().pb_2().child(
                    Label::new(format!(
                        "EditAR opens it and remembers it for {}.",
                        if self.ticket.place.is_empty() {
                            "these tickets"
                        } else {
                            &self.ticket.place
                        }
                    ))
                    .size(LabelSize::Small)
                    .color(Color::Muted),
                ),
            )
            .children(all.into_iter().enumerate().map(|(ix, path)| {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                ui::ListItem::new(("ticket-project", ix))
                    .start_slot(Icon::new(IconName::Folder).size(IconSize::Small))
                    .child(Label::new(name.into_owned()))
                    .child(
                        div().flex_1().min_w_0().child(
                            Label::new(path.to_string_lossy().into_owned())
                                .size(LabelSize::XSmall)
                                .color(Color::Placeholder)
                                .truncate(),
                        ),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.bring(path.clone(), after, window, cx)
                    }))
            }))
            .child(
                h_flex()
                    .pt_2()
                    .gap_2()
                    .child(
                        Button::new("project-other", "Another folder…")
                            .icon(IconName::FolderOpen)
                            .on_click(cx.listener(move |_, _, window, cx| {
                                let picked = cx.prompt_for_paths(PathPromptOptions {
                                    files: false,
                                    directories: true,
                                    multiple: false,
                                    prompt: None,
                                });
                                cx.spawn_in(window, async move |this, cx| {
                                    let Ok(Ok(Some(mut paths))) = picked.await else {
                                        return;
                                    };
                                    let Some(path) = paths.pop() else {
                                        return;
                                    };
                                    this.update_in(cx, |this, window, cx| {
                                        this.bring(path, after, window, cx)
                                    })
                                    .ok();
                                })
                                .detach();
                            })),
                    )
                    .child(
                        Button::new("project-cancel", "Cancel")
                            .style(ButtonStyle::Ghost)
                            .on_click(cx.listener(|this, _, _, cx| {
                                (this.choosing, this.issue) = (None, None);
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_links(&self, cx: &mut Context<Self>) -> AnyElement {
        let git = self.git.read(cx);
        let (current, open) = (git.status.branch.clone(), git.root.is_some());
        let note = match &self.links {
            None => "Looking for them…",
            Some(links) if !links.is_empty() => "",
            _ if open => "None yet.",
            _ => "None yet. Open the project of this ticket to look for its branches too.",
        };
        v_flex()
            .w_full()
            .gap_1()
            .child(Label::new("Branches and pull requests").semibold())
            .when(!note.is_empty(), |this| {
                this.child(
                    Label::new(note)
                        .size(LabelSize::Small)
                        .color(Color::Placeholder),
                )
            })
            .children(self.links.iter().flatten().enumerate().map(|(ix, link)| {
                let here = link.here.is_some() && link.name == current;
                let (text, color) = match link.state.as_str() {
                    "merged" => ("Merged", Color::Accent),
                    "open" => ("Open", Color::Success),
                    "draft" => ("Draft", Color::Muted),
                    "closed" | "declined" => ("Closed", Color::Danger),
                    _ if here => ("You are here", Color::Success),
                    _ if link.here == Some(false) => ("Only on the server", Color::Muted),
                    _ => ("", Color::Muted),
                };
                let icon = match link.pull {
                    Some(_) => IconName::GitPullRequest,
                    None => IconName::GitBranch,
                };
                let number = link.pull.flatten().map(|number| format!("#{number}"));
                let own = link.clone();
                ui::ListItem::new(("ticket-link", ix))
                    .start_slot(Icon::new(icon).size(IconSize::Small).color(color))
                    .children(number.map(|number| {
                        Label::new(number)
                            .size(LabelSize::Small)
                            .color(Color::Muted)
                            .mono()
                    }))
                    .child(
                        div().flex_1().min_w_0().child(
                            Label::new(link.name.clone())
                                .size(LabelSize::Small)
                                .truncate(),
                        ),
                    )
                    .when(!text.is_empty(), |this| {
                        this.end_slot(Label::new(text).size(LabelSize::XSmall).color(color))
                    })
                    .when(link.here.is_some() && !here, |this| {
                        this.end_slot(
                            Label::new("Switch to it")
                                .size(LabelSize::XSmall)
                                .color(Color::Accent),
                        )
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if !here {
                            this.visit(&own, window, cx)
                        }
                    }))
            }))
            .into_any_element()
    }
}

impl Render for TicketView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let git = self.git.read(cx);
        let ready = git.root.is_some() && !git.status.branch.is_empty();
        if let Some(after) = self.waiting.filter(|_| ready) {
            self.waiting = None;
            let weak = cx.weak_entity();
            window.defer(cx, move |window, cx| {
                weak.update(cx, |this, cx| this.want(after, window, cx))
                    .ok();
            });
        }
        let root = v_flex()
            .size_full()
            .relative()
            .key_context("TicketView")
            .track_focus(&self.focus)
            .bg(cx.theme().colors.editor);
        let found = match &self.found {
            Some(Ok(found)) => found,
            other => {
                let (title, detail) = match other {
                    Some(Err(error)) => ("The ticket could not be read", error.clone()),
                    _ => ("Loading…", "".into()),
                };
                return root.child(EmptyState::new(IconName::Ticket, title, detail));
            }
        };
        let ticket = &self.ticket;
        let small = |text: String, color| Label::new(text).size(LabelSize::Small).color(color);
        let weak = cx.entity().downgrade();
        let url = ticket.url.clone();
        let mut weave = Weave::loose(window);
        let quiet = self.comment.read(cx).text(cx).is_empty();
        let going = self.links.iter().flatten().any(|one| one.here.is_some());
        let who = match ticket.who.as_str() {
            "" => "No one".to_string(),
            who => who.to_string(),
        };
        let github = ticket.source == Source::GitHub;
        let moves = found.moves.iter().filter(move |one| !github || !one.doing);
        let page = v_flex()
            .flex_none()
            .w_full()
            .max_w(rems_from_px(920.))
            .px_6()
            .py_6()
            .gap_6()
            .child(
                v_flex()
                    .w_full()
                    .gap_3()
                    .child(
                        div()
                            .text_size(rems_from_px(22.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(ticket.title.clone()),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(small(ticket.key.clone(), Color::Default).mono())
                            .child(
                                Icon::new(ticket.source.icon())
                                    .size(IconSize::Small)
                                    .color(ticket.source.color()),
                            )
                            .child(small(ticket.source.name().into(), Color::Muted))
                            .child(small(ticket.place.clone(), Color::Muted))
                            .child(small(git::ago(ticket.time), Color::Placeholder)),
                    )
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                Button::new(
                                    "ticket-start",
                                    if going {
                                        "Continue working"
                                    } else {
                                        "Start working"
                                    },
                                )
                                .style(ButtonStyle::Filled)
                                .icon(IconName::GitBranch)
                                .size(ButtonSize::Compact)
                                .disabled(self.start.is_some() || self.choosing.is_some())
                                .on_click(cx.listener(
                                    |this, _, window, cx| this.want(After::Start, window, cx),
                                )),
                            )
                            .when(settings::flag("ai", cx), |this| {
                                this.child(
                                    Button::new("ticket-hand", "Give it to the agent")
                                        .icon(IconName::Sparkles)
                                        .size(ButtonSize::Compact)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.want(After::Hand, window, cx)
                                        })),
                                )
                            })
                            .child(
                                Button::new("ticket-who", who)
                                    .icon(IconName::User)
                                    .size(ButtonSize::Compact)
                                    .tooltip("Change who does it")
                                    .disabled(self.busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.choose_person(window, cx)
                                    })),
                            )
                            .when(!found.moves.is_empty(), |this| {
                                this.child(
                                    Select::new("ticket-move", ticket.state.clone())
                                        .tooltip("Change its status")
                                        .size(ButtonSize::Compact)
                                        .disabled(self.busy)
                                        .option(
                                            SelectOption::new(ticket.state.clone()).selected(true),
                                        )
                                        .options(moves.map(|one| {
                                            let (weak, id) = (weak.clone(), one.id.clone());
                                            SelectOption::new(one.name.clone()).on_select(
                                                move |_, cx| {
                                                    let id = id.clone();
                                                    weak.update(cx, |this, cx| this.shift(id, cx))
                                                        .ok();
                                                },
                                            )
                                        })),
                                )
                            })
                            .child(
                                Button::new("ticket-web", "Browser")
                                    .icon(IconName::ExternalLink)
                                    .size(ButtonSize::Compact)
                                    .on_click(move |_, _, cx| crate::os::browse(&url, cx)),
                            )
                            .child(
                                Button::new("ticket-refresh", "Refresh")
                                    .icon(IconName::Refresh)
                                    .size(ButtonSize::Compact)
                                    .disabled(self.busy)
                                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                            ),
                    )
                    .child(h_flex().w_full().flex_wrap().gap_x_5().gap_y_1().children(
                        found.facts.iter().map(|(name, text)| {
                            h_flex()
                                .gap_1p5()
                                .child(small((*name).into(), Color::Placeholder))
                                .child(small(text.trim().into(), Color::Default))
                        }),
                    ))
                    .when(self.waiting.is_some(), |this| {
                        this.child(small("Opening the project…".into(), Color::Muted))
                    })
                    .children(
                        self.issue
                            .clone()
                            .map(|issue| div().text_color(Color::Danger.hsla(cx)).child(issue)),
                    ),
            )
            .children(
                self.start
                    .as_ref()
                    .map(|start| self.render_start(start, found, cx)),
            )
            .children(self.choosing.map(|after| self.render_projects(after, cx)))
            .child(if self.prose.0.is_empty() {
                small("It has no description.".into(), Color::Placeholder).into_any_element()
            } else {
                markdown::render("ticket-body".into(), &self.prose.0, &mut weave, cx)
                    .into_any_element()
            })
            .when(!self.images.is_empty(), |this| {
                this.child(h_flex().w_full().flex_wrap().gap_3().children(
                    self.images.iter().enumerate().map(|(ix, path)| {
                        let own = path.clone();
                        div()
                            .id(("ticket-image", ix))
                            .cursor_pointer()
                            .rounded_md()
                            .border_1()
                            .border_color(cx.theme().colors.border)
                            .child(
                                img(path.clone())
                                    .h(rems_from_px(180.))
                                    .max_w(rems_from_px(420.))
                                    .object_fit(ObjectFit::Contain),
                            )
                            .on_click(move |_, window, cx| {
                                let own = own.clone();
                                act(window, cx, |workspace, window, cx| {
                                    workspace.open(own, None, window, cx)
                                })
                            })
                    }),
                ))
            })
            .child(self.render_links(cx))
            .when(!found.talk.is_empty(), |this| {
                let talks = found.talk.iter().zip(&self.prose.1).enumerate();
                this.child(
                    v_flex()
                        .w_full()
                        .gap_4()
                        .child(Label::new("Comments").semibold())
                        .children(talks.map(|(ix, (talk, body))| {
                            v_flex()
                                .w_full()
                                .min_w_0()
                                .gap_1()
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .child(
                                            Label::new(talk.who.clone())
                                                .size(LabelSize::Small)
                                                .semibold(),
                                        )
                                        .child(small(git::ago(talk.time), Color::Placeholder)),
                                )
                                .child(markdown::render(
                                    format!("ticket-talk-{ix}").into(),
                                    body,
                                    &mut weave,
                                    cx,
                                ))
                        })),
                )
            })
            .child(
                v_flex().w_full().gap_2().child(self.comment.clone()).child(
                    h_flex().w_full().justify_end().child(
                        Button::new("ticket-comment", "Comment")
                            .disabled(self.busy || quiet)
                            .on_click(cx.listener(|this, _, _, cx| this.send_comment(cx))),
                    ),
                ),
            );
        root.child(
            div()
                .id("ticket-page")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .child(h_flex().w_full().items_start().justify_center().child(page)),
        )
        .child(Scrollbar::new("ticket-scroll", self.scroll.clone()))
    }
}
