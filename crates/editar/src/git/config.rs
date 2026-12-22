use std::collections::HashMap;

use gpui::{PromptLevel, ScrollHandle, Subscription};
use ui::{Divider, WithBar, prelude::*};

use crate::git::{self, Git, GitEvent};

const CHOICES: [(&str, &str, &str, &[(&str, &str)]); 5] = [
    (
        "commit.gpgsign",
        "Sign commits",
        "With the key set in Git as user.signingkey.",
        &[("true", "Always"), ("false", "Never")],
    ),
    (
        "pull.rebase",
        "When pulling",
        "What to do with your commits when the remote has new ones.",
        &[("false", "Merge"), ("true", "Rebase")],
    ),
    (
        "fetch.prune",
        "Forget deleted branches",
        "When fetching, drop the remote branches that no longer exist.",
        &[("true", "Yes"), ("false", "No")],
    ),
    (
        "push.autosetupremote",
        "Publish on first push",
        "Create the branch on the remote without asking for --set-upstream.",
        &[("true", "Yes"), ("false", "No")],
    ),
    (
        "core.autocrlf",
        "Line endings",
        "How files are converted between Windows and the repository.",
        &[
            ("false", "Leave as they are"),
            ("input", "LF when committing"),
            ("true", "CRLF here, LF in commits"),
        ],
    ),
];

#[derive(Clone, Debug, PartialEq)]
struct Remote {
    name: String,
    url: String,
    push: Option<String>,
}

type Values = HashMap<(bool, String), String>;

pub struct GitSettings {
    git: Entity<Git>,
    values: Values,
    remotes: Vec<Remote>,
    global: bool,
    name: Entity<TextInput>,
    email: Entity<TextInput>,
    remote_name: Entity<TextInput>,
    remote_url: Entity<TextInput>,
    editing: Option<Option<String>>,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

fn parse(text: &str) -> (Values, Vec<Remote>) {
    let mut fields = text.split('\0');
    let (mut values, mut remotes) = (Values::new(), Vec::<Remote>::new());
    while let (Some(scope), Some(entry)) = (fields.next(), fields.next()) {
        let (key, value) = entry.split_once('\n').unwrap_or((entry, "true"));
        if let Some((name, field)) = key
            .strip_prefix("remote.")
            .and_then(|rest| rest.rsplit_once('.'))
        {
            let at = remotes
                .iter()
                .position(|remote| remote.name == name)
                .unwrap_or_else(|| {
                    remotes.push(Remote {
                        name: name.into(),
                        url: String::new(),
                        push: None,
                    });
                    remotes.len() - 1
                });
            match field {
                "url" if remotes[at].url.is_empty() => remotes[at].url = value.into(),
                "pushurl" => remotes[at].push = Some(value.into()),
                _ => {}
            }
        }
        if ["global", "system", "local", "worktree"].contains(&scope) {
            values.insert(
                (["global", "system"].contains(&scope), key.to_string()),
                value.to_string(),
            );
        }
    }
    remotes.retain(|remote| !remote.url.is_empty());
    (values, remotes)
}

fn hidden(url: &str) -> String {
    match url
        .split_once("://")
        .and_then(|(scheme, rest)| Some((scheme, rest.split_once('@')?)))
    {
        Some((scheme, (login, rest)))
            if !login.contains('/') && (login.contains(':') || scheme.starts_with("http")) =>
        {
            format!("{scheme}://•••@{rest}")
        }
        _ => url.into(),
    }
}

impl GitSettings {
    pub fn new(git: Entity<Git>, cx: &mut Context<Self>) -> Self {
        let input = |hint: &'static str, cx: &mut Context<Self>| {
            cx.new(|cx| TextInput::new(cx).placeholder(hint).compact())
        };
        let (name, email) = (input("Name", cx), input("Email", cx));
        let (remote_name, remote_url) = (
            input("origin", cx),
            input("git@github.com:owner/repository.git", cx),
        );
        let mut subscriptions = vec![cx.subscribe(&git, |this, _, event, cx| {
            if !matches!(event, GitEvent::Failed(_)) {
                this.load(cx);
            }
        })];
        for input in [&name, &email] {
            subscriptions.push(cx.subscribe(input, |this, _, event, cx| match event {
                TextInputEvent::Submitted => this.save_author(cx),
                TextInputEvent::Changed => cx.notify(),
            }));
        }
        for input in [&remote_name, &remote_url] {
            subscriptions.push(cx.subscribe(input, |this, _, event, cx| match event {
                TextInputEvent::Submitted => this.save_remote(cx),
                TextInputEvent::Changed => cx.notify(),
            }));
        }
        let mut this = Self {
            git,
            values: Values::new(),
            remotes: Vec::new(),
            global: false,
            name,
            email,
            remote_name,
            remote_url,
            editing: None,
            scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.git.read(cx).root.clone() else {
            return;
        };
        let work = git::query(cx, move || {
            git::run(&root, &["config", "--list", "--show-scope", "-z"])
        });
        cx.spawn(async move |this, cx| {
            let Ok(text) = work.await else {
                return;
            };
            this.update(cx, |this, cx| {
                let (values, remotes) = parse(&text);
                if (&values, &remotes) == (&this.values, &this.remotes) {
                    return;
                }
                let clean = !this.author_changed(cx);
                (this.values, this.remotes) = (values, remotes);
                if clean {
                    this.show_author(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn own(&self, key: &str) -> String {
        self.values
            .get(&(self.global, key.to_string()))
            .cloned()
            .unwrap_or_default()
    }

    fn inherited(&self, key: &str) -> Option<&String> {
        self.values
            .get(&(true, key.to_string()))
            .filter(|_| !self.global)
    }

    fn author_changed(&self, cx: &App) -> bool {
        self.name.read(cx).text().trim() != self.own("user.name")
            || self.email.read(cx).text().trim() != self.own("user.email")
    }

    fn show_author(&mut self, cx: &mut Context<Self>) {
        for (input, key, hint) in [
            (&self.name, "user.name", "Name"),
            (&self.email, "user.email", "Email"),
        ] {
            let (text, hint) = (
                self.own(key),
                self.inherited(key).cloned().unwrap_or(hint.into()),
            );
            input.update(cx, |input, cx| {
                input.set_placeholder(hint, cx);
                input.set_text(text, cx);
            });
        }
    }

    fn change(&self, key: &str, value: &str) -> Option<Vec<String>> {
        let scope = if self.global { "--global" } else { "--local" };
        let own = self.own(key);
        match value.trim() {
            value if value == own => None,
            "" => Some(git::args(&["config", scope, "--unset-all", key])),
            value => Some(git::args(&["config", scope, "--replace-all", key, value])),
        }
    }

    fn run(&self, label: &str, commands: Vec<Vec<String>>, cx: &mut Context<Self>) {
        if !commands.is_empty() {
            self.git.update(cx, |git, cx| git.act(label, commands, cx));
        }
    }

    fn save_author(&mut self, cx: &mut Context<Self>) {
        let (name, email) = (
            self.name.read(cx).text().to_string(),
            self.email.read(cx).text().to_string(),
        );
        let commands = [
            self.change("user.name", &name),
            self.change("user.email", &email),
        ]
        .into_iter()
        .flatten()
        .collect();
        self.run("Author saved", commands, cx);
    }

    fn edit_remote(
        &mut self,
        remote: Option<&Remote>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editing = Some(remote.map(|remote| remote.name.clone()));
        let (name, url) = remote
            .map(|remote| (remote.name.clone(), remote.url.clone()))
            .unwrap_or_default();
        let first = if remote.is_some() || self.remotes.is_empty() {
            &self.remote_url
        } else {
            &self.remote_name
        };
        first.read(cx).focus(window);
        let name = if name.is_empty() && self.remotes.is_empty() {
            "origin".into()
        } else {
            name
        };
        self.remote_name
            .update(cx, |input, cx| input.set_text(name, cx));
        self.remote_url
            .update(cx, |input, cx| input.set_text(url, cx));
        cx.notify();
    }

    fn save_remote(&mut self, cx: &mut Context<Self>) {
        let (name, url) = (
            self.remote_name.read(cx).text().trim().to_string(),
            self.remote_url.read(cx).text().trim().to_string(),
        );
        if name.is_empty() || url.is_empty() {
            return;
        }
        let Some(editing) = self.editing.take() else {
            return;
        };
        let commands = match editing {
            None => vec![git::args(&["remote", "add", "--", &name, &url])],
            Some(old) => {
                let known = self
                    .remotes
                    .iter()
                    .find(|remote| remote.name == old)
                    .map(|remote| remote.url.clone());
                let mut commands = Vec::new();
                if old != name {
                    commands.push(git::args(&["remote", "rename", "--", &old, &name]));
                }
                if known.as_deref() != Some(&url) {
                    commands.push(git::args(&["remote", "set-url", "--", &name, &url]));
                }
                commands
            }
        };
        self.run("Remote saved", commands, cx);
        cx.notify();
    }

    fn remove_remote(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let question = format!("Remove the remote “{name}”?");
        let answer = window.prompt(PromptLevel::Warning, &question, Some("Nothing is deleted on the server. This computer forgets the address and its remote branches."), &["Remove", "Cancel"], cx);
        cx.spawn(async move |this, cx| {
            if answer.await == Ok(0) {
                this.update(cx, |this, cx| {
                    this.run(
                        "Remote removed",
                        vec![git::args(&["remote", "remove", "--", &name])],
                        cx,
                    )
                })
                .ok();
            }
        })
        .detach();
    }

    fn render_remote(
        &self,
        ix: usize,
        remote: &Remote,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let button = |id: &'static str, icon: IconName, tip: &'static str| {
            IconButton::new((id, ix), icon)
                .size(ButtonSize::Compact)
                .tooltip(tip)
        };
        let (fetched, edited, removed, copied) = (
            remote.name.clone(),
            remote.clone(),
            remote.name.clone(),
            remote.url.clone(),
        );
        h_flex()
            .w_full()
            .gap_3()
            .py_1p5()
            .child(
                div()
                    .w(rems_from_px(90.))
                    .flex_none()
                    .child(Label::new(remote.name.clone()).medium().truncate()),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        Label::new(hidden(&remote.url))
                            .size(LabelSize::Small)
                            .color(Color::Muted)
                            .mono()
                            .truncate(),
                    )
                    .children(remote.push.as_ref().map(|push| {
                        Label::new(format!("Push: {}", hidden(push)))
                            .size(LabelSize::XSmall)
                            .color(Color::Placeholder)
                            .mono()
                            .truncate()
                    })),
            )
            .child(
                button("remote-fetch", IconName::Refresh, "Fetch")
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.run(
                            "Fetched",
                            vec![git::args(&["fetch", "--prune", "--", &fetched])],
                            cx,
                        )
                    })),
            )
            .children(git::web_address(&remote.url).map(|web| {
                button("remote-open", IconName::ExternalLink, "Open in the browser")
                    .on_click(move |_, _, cx| crate::os::browse(&web, cx))
            }))
            .child(
                button("remote-copy", IconName::Copy, "Copy the address").on_click(
                    move |_, _, cx| {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(copied.clone()))
                    },
                ),
            )
            .child(button("remote-edit", IconName::Pencil, "Edit").on_click(
                cx.listener(move |this, _, window, cx| this.edit_remote(Some(&edited), window, cx)),
            ))
            .child(
                button("remote-remove", IconName::Trash, "Remove")
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.remove_remote(removed.clone(), window, cx)
                    })),
            )
            .into_any_element()
    }

    fn render_form(&self, cx: &mut Context<Self>) -> AnyElement {
        let ready = !self.remote_name.read(cx).is_empty() && !self.remote_url.read(cx).is_empty();
        h_flex()
            .w_full()
            .gap_2()
            .py_1p5()
            .child(
                div()
                    .w(rems_from_px(110.))
                    .flex_none()
                    .child(self.remote_name.clone()),
            )
            .child(div().flex_1().min_w_0().child(self.remote_url.clone()))
            .child(
                Button::new("remote-save", "Save")
                    .style(ButtonStyle::Filled)
                    .disabled(!ready)
                    .on_click(cx.listener(|this, _, _, cx| this.save_remote(cx))),
            )
            .child(Button::new("remote-cancel", "Cancel").on_click(cx.listener(
                |this, _, _, cx| {
                    this.editing = None;
                    cx.notify();
                },
            )))
            .into_any_element()
    }
}

impl Render for GitSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.git.read(cx).busy.is_some();
        let weak = cx.entity().downgrade();
        let title = |text: &'static str, detail: String| {
            v_flex().gap_0p5().child(Label::new(text).semibold()).child(
                Label::new(detail)
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            )
        };
        let value = |key: &str| {
            self.values
                .get(&(false, key.to_string()))
                .or(self.values.get(&(true, key.to_string())))
        };
        let author = match (value("user.name"), value("user.email")) {
            (Some(name), Some(email)) => {
                format!("Commits in this project are made as {name} <{email}>")
            }
            _ => "Git does not know who you are yet, so it will refuse to commit. Fill in both."
                .into(),
        };
        let changed = self.author_changed(cx);
        let rows: Vec<_> = self
            .remotes
            .iter()
            .enumerate()
            .map(|(ix, remote)| match &self.editing {
                Some(Some(name)) if *name == remote.name => self.render_form(cx),
                _ => self.render_remote(ix, remote, busy, cx),
            })
            .collect();
        let adding = self.editing == Some(None);
        let options = CHOICES.map(|(key, label, detail, options)| {
            let own = self.own(key);
            let named = |value: &str| {
                options
                    .iter()
                    .find(|(known, _)| *known == value)
                    .map_or(value.to_string(), |(_, name)| name.to_string())
            };
            let fallback = match self.inherited(key) {
                Some(value) => format!("As in all projects ({})", named(value)),
                None => "Git's default".into(),
            };
            let set = |value: &'static str| {
                let weak = weak.clone();
                move |_: &mut Window, cx: &mut App| {
                    weak.update(cx, |this, cx| {
                        let command = this.change(key, value);
                        this.run("Saved", command.into_iter().collect(), cx)
                    })
                    .ok();
                }
            };
            let select = Select::new(
                key,
                if own.is_empty() {
                    fallback.clone()
                } else {
                    named(&own)
                },
            )
            .size(ButtonSize::Compact)
            .option(
                SelectOption::new(fallback)
                    .selected(own.is_empty())
                    .on_select(set("")),
            )
            .options(options.iter().map(|(value, name)| {
                SelectOption::new(*name)
                    .selected(own == *value)
                    .on_select(set(value))
            }));
            h_flex()
                .w_full()
                .gap_6()
                .py_2()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(Label::new(label).medium())
                        .child(
                            Label::new(detail)
                                .size(LabelSize::Small)
                                .color(Color::Muted),
                        ),
                )
                .child(div().flex_none().child(select))
        });
        let content = v_flex()
            .gap_6()
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .child(div().flex_1().child(title(
                                "Remotes",
                                "Where this project is fetched from and pushed to.".into(),
                            )))
                            .when(!adding, |this| {
                                this.child(
                                    Button::new("remote-add", "Add remote")
                                        .icon(IconName::Plus)
                                        .size(ButtonSize::Compact)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.edit_remote(None, window, cx)
                                        })),
                                )
                            }),
                    )
                    .child(v_flex().children(rows).when(
                        self.remotes.is_empty() && !adding,
                        |this| {
                            this.child(
                                Label::new("None yet: this project lives only on this computer.")
                                    .size(LabelSize::Small)
                                    .color(Color::Placeholder),
                            )
                        },
                    ))
                    .when(adding, |this| this.child(self.render_form(cx))),
            )
            .child(Divider::horizontal())
            .child(
                h_flex()
                    .gap_3()
                    .child(Label::new("Change it for").color(Color::Muted))
                    .child(
                        SegmentedControl::new("git-scope")
                            .option("This project", None)
                            .option("All my projects", None)
                            .selected(self.global as usize)
                            .size(ButtonSize::Compact)
                            .on_select({
                                let weak = weak.clone();
                                move |ix, _, cx| {
                                    weak.update(cx, |this, cx| {
                                        this.global = ix == 1;
                                        this.show_author(cx);
                                        cx.notify();
                                    })
                                    .ok();
                                }
                            }),
                    ),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(title("Author", author))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().min_w_0().child(self.name.clone()))
                            .child(div().flex_1().min_w_0().child(self.email.clone()))
                            .child(
                                Button::new("author-save", "Save")
                                    .style(ButtonStyle::Filled)
                                    .disabled(!changed || busy)
                                    .on_click(cx.listener(|this, _, _, cx| this.save_author(cx))),
                            ),
                    )
                    .when(!self.global, |this| {
                        this.child(
                            Label::new("Leave them empty to use the ones of all your projects.")
                                .size(LabelSize::XSmall)
                                .color(Color::Placeholder),
                        )
                    }),
            )
            .child(
                v_flex()
                    .child(title(
                        "Behavior",
                        if self.global {
                            "Saved in your global Git configuration.".into()
                        } else {
                            "Saved in this project only.".into()
                        },
                    ))
                    .children(options),
            );
        div()
            .id("git-settings")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(
                h_flex()
                    .w_full()
                    .items_start()
                    .px(ui::fit(32., 20.))
                    .py(ui::fit(24., 14.))
                    .child(content.w(px(820.)).flex_shrink().min_w_0()),
            )
            .into_any_element()
            .with_scroll("git-settings-bar", self.scroll.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_configuration() {
        let (values, remotes) = parse(
            "global\0user.name\nAna\0local\0user.name\nBea\0local\0remote.origin.url\ngit@x.y:a/b.git\0local\0remote.origin.fetch\n+a:b\0local\0remote.my.fork.url\nhttps://u:t@x.y/a\0local\0core.bare\0",
        );
        assert_eq!(
            (
                values[&(true, "user.name".into())].as_str(),
                values[&(false, "user.name".into())].as_str()
            ),
            ("Ana", "Bea")
        );
        assert_eq!(
            remotes
                .iter()
                .map(|remote| remote.name.as_str())
                .collect::<Vec<_>>(),
            ["origin", "my.fork"]
        );
        assert_eq!(hidden(&remotes[1].url), "https://•••@x.y/a");
        assert_eq!(
            (
                hidden("https://token@x.y/a").as_str(),
                hidden("ssh://git@x.y/a").as_str(),
                hidden("git@x.y:a/b").as_str()
            ),
            ("https://•••@x.y/a", "ssh://git@x.y/a", "git@x.y:a/b")
        );
    }
}
