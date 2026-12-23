use std::path::Path;

use gpui::{EventEmitter, FocusHandle, Focusable, Subscription};
use serde_json::json;
use ui::{Switch, menu::Cancel, prelude::*};

use super::{ask, owner_and_name};
use crate::{
    git::{self, Git, writer},
    settings,
};

const BUDGET: usize = 40_000;
const TEMPLATES: [&str; 4] = [
    ".github/pull_request_template.md",
    ".github/PULL_REQUEST_TEMPLATE.md",
    "docs/pull_request_template.md",
    "pull_request_template.md",
];

pub enum Created {
    Done(u64),
    Closed,
}

#[derive(Default)]
struct Facts {
    id: String,
    base: String,
    bases: Vec<String>,
    commits: Vec<String>,
    template: String,
    ticket: String,
}

fn commits(root: &Path, base: &str) -> Vec<String> {
    let range = format!("origin/{base}..HEAD");
    let found = git::run(root, &["log", "--no-merges", "-100", "--format=%s", &range]);
    found.unwrap_or_default().lines().map(Into::into).collect()
}

fn facts(web: &str, root: &Path, branch: &str) -> Result<Facts, String> {
    let (owner, name) = owner_and_name(web);
    let found = ask(
        web,
        "query($owner: String!, $name: String!) { repository(owner: $owner, name: $name) { id defaultBranchRef { name } refs(refPrefix: \"refs/heads/\", first: 100) { nodes { name } } } }",
        json!({ "owner": owner, "name": name }),
    )?;
    let found = &found["repository"];
    let base = found["defaultBranchRef"]["name"].as_str().unwrap_or("main");
    Ok(Facts {
        id: found["id"].as_str().unwrap_or_default().into(),
        base: base.into(),
        bases: super::nodes(&found["refs"])
            .filter_map(|branch| branch["name"].as_str().map(str::to_string))
            .collect(),
        commits: commits(root, base),
        ticket: git::run(root, &["config", &format!("branch.{branch}.editar-ticket")])
            .unwrap_or_default()
            .trim()
            .into(),
        template: TEMPLATES
            .iter()
            .find_map(|path| std::fs::read_to_string(root.join(path)).ok())
            .unwrap_or_default(),
    })
}

fn suggest(branch: &str, facts: &Facts) -> (String, String) {
    let title = match &facts.commits[..] {
        [only] => only.clone(),
        _ => {
            let words = branch.rsplit('/').next().unwrap_or(branch);
            let words = words.replace(['-', '_'], " ");
            let mut letters = words.chars();
            letters.next().map_or(String::new(), |first| {
                first.to_uppercase().chain(letters).collect()
            })
        }
    };
    let list = facts.commits.iter().rev().map(|one| format!("- {one}"));
    let body = if !facts.template.is_empty() {
        facts.template.trim().into()
    } else if facts.commits.len() > 1 {
        list.collect::<Vec<_>>().join("\n")
    } else {
        String::new()
    };
    (title, with_ticket(body, &facts.ticket))
}

fn with_ticket(body: String, ticket: &str) -> String {
    if ticket.is_empty() || body.contains(ticket) {
        return body;
    }
    format!("{body}\n\n{ticket}").trim().into()
}

fn story(root: &Path, base: &str, template: &str) -> String {
    let range = format!("origin/{base}...HEAD");
    let log = format!("origin/{base}..HEAD");
    let log = git::run(
        root,
        &["log", "--no-merges", "-50", "--format=%s%n%b", &log],
    );
    let diff = git::run(
        root,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "-M",
            "-U2",
            &range,
        ],
    )
    .unwrap_or_default();
    let mut shown = String::new();
    for part in diff.split("diff --git ").skip(1) {
        let path = part.lines().next().unwrap_or_default();
        let path = path.rsplit(" b/").next().unwrap_or_default();
        if writer::is_secret(path.trim_end_matches('"')) || shown.len() > BUDGET {
            shown.push_str(&format!("{path}: changed\n"));
            continue;
        }
        let end = part.floor_char_boundary(4_000);
        shown.push_str(&part[..end]);
        shown.push('\n');
    }
    let shape = if template.trim().is_empty() {
        "Then a short description: what changes for the people who use it and why, and how to try it."
            .to_string()
    } else {
        format!("Then fill in this template, and leave its boxes unchecked:\n{template}\n")
    };
    format!(
        "Write a pull request for these changes. The first line is the title, at most 72 characters, without quotes. Then an empty line. {shape} Use Markdown and the language of the commits. Reply only with that. {}\nCHANGES\n{}\n{shown}",
        writer::GUARD,
        log.unwrap_or_default()
    )
}

pub struct NewPull {
    git: Entity<Git>,
    home: String,
    branch: String,
    facts: Option<Result<Facts, SharedString>>,
    title: Entity<TextInput>,
    body: Entity<TextInput>,
    draft: bool,
    busy: Option<&'static str>,
    issue: Option<SharedString>,
    _subscriptions: [Subscription; 1],
}

impl EventEmitter<Created> for NewPull {}

impl Focusable for NewPull {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.title.focus_handle(cx)
    }
}

impl NewPull {
    pub fn new(
        git: Entity<Git>,
        home: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let title = cx.new(|cx| TextInput::new(cx).placeholder("Title"));
        let body = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("What changes and why")
                .multiline(14)
        });
        let branch = git.read(cx).status.branch.clone();
        let mut this = Self {
            _subscriptions: [cx.observe(&title, |_, _, cx| cx.notify())],
            git,
            home,
            branch,
            facts: None,
            title,
            body,
            draft: false,
            busy: None,
            issue: None,
        };
        this.load(window, cx);
        this
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.git.read(cx).root.clone() else {
            return;
        };
        let web = self.home.clone();
        let branch = self.branch.clone();
        let work = git::query(cx, move || facts(&web, &root, &branch));
        cx.spawn_in(window, async move |this, cx| {
            let found = work.await;
            this.update_in(cx, |this, window, cx| {
                if let Ok(facts) = &found {
                    let (title, body) = suggest(&this.branch, facts);
                    if this.title.read(cx).is_empty() {
                        this.title.update(cx, |input, cx| input.set_text(title, cx));
                        this.body.update(cx, |input, cx| input.set_text(body, cx));
                    }
                }
                this.facts = Some(found.map_err(Into::into));
                this.title.read(cx).focus(window);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn choose(&mut self, base: String, cx: &mut Context<Self>) {
        let Some(root) = self.git.read(cx).root.clone() else {
            return;
        };
        if let Some(Ok(facts)) = &mut self.facts {
            facts.commits = commits(&root, &base);
            facts.base = base;
        }
        cx.notify();
    }

    fn write(&mut self, cx: &mut Context<Self>) {
        let (Some(Ok(facts)), Some(root)) = (&self.facts, self.git.read(cx).root.clone()) else {
            return;
        };
        let (base, template) = (facts.base.clone(), facts.template.clone());
        let ticket = facts.ticket.clone();
        self.busy = Some("Writing…");
        self.issue = None;
        let prompt = git::query(cx, move || story(&root, &base, &template));
        cx.spawn(async move |this, cx| {
            let prompt = prompt.await;
            let live = this.clone();
            let show = move |text: &str, cx: &mut gpui::AsyncApp| {
                let text = writer::tidy(text);
                let (title, body) = text.split_once('\n').unwrap_or((&text, ""));
                let (title, body) = (
                    title.trim().to_string(),
                    with_ticket(body.trim().into(), &ticket),
                );
                live.update(cx, |this, cx| {
                    this.title.update(cx, |input, cx| input.set_text(title, cx));
                    this.body.update(cx, |input, cx| input.set_text(body, cx));
                })
                .ok();
            };
            let last = show.clone();
            let found = writer::ask(prompt, show, cx).await;
            if let Ok(text) = &found {
                last(text, cx);
            }
            this.update(cx, |this, cx| {
                this.busy = None;
                this.issue = found.err().map(Into::into);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let git = self.git.read(cx);
        let (Some(Ok(facts)), Some(root), Some(own)) =
            (&self.facts, git.root.clone(), git.web.clone())
        else {
            return;
        };
        let (branch, home) = (self.branch.clone(), self.home.clone());
        let head = if own.eq_ignore_ascii_case(&home) {
            branch.clone()
        } else {
            format!("{}:{branch}", owner_and_name(&own).0)
        };
        let input = json!({ "input": {
            "repositoryId": facts.id,
            "baseRefName": facts.base,
            "headRefName": head,
            "title": self.title.read(cx).text().trim(),
            "body": self.body.read(cx).text().trim(),
            "draft": self.draft,
        } });
        self.busy = Some("Creating…");
        self.issue = None;
        let work = git::query(cx, move || {
            if !crate::trust::allows_git(&root) {
                return Err(crate::trust::BLOCKED.to_string());
            }
            let place = format!("HEAD:refs/heads/{branch}");
            git::run(&root, &["push", "--set-upstream", "origin", &place])?;
            let found = ask(
                &home,
                "mutation($input: CreatePullRequestInput!) { createPullRequest(input: $input) { pullRequest { number } } }",
                input,
            )?;
            found["createPullRequest"]["pullRequest"]["number"]
                .as_u64()
                .ok_or("GitHub did not create it".into())
        });
        cx.spawn(async move |this, cx| {
            let made = work.await;
            this.update(cx, |this, cx| {
                this.busy = None;
                this.git.update(cx, |git, cx| git.refresh(cx));
                match made {
                    Ok(number) => cx.emit(Created::Done(number)),
                    Err(error) => this.issue = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

impl Render for NewPull {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let small = |text: String, color: Color| {
            div()
                .text_size(LabelSize::Small.px())
                .text_color(color.hsla(cx))
                .child(text)
        };
        let page = v_flex()
            .id("new-pull")
            .key_context("Dialog")
            .on_action(cx.listener(|_, _: &Cancel, _, cx| cx.emit(Created::Closed)))
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .px_3()
            .pb_3()
            .gap_3();
        let cancel = Button::new("new-pull-cancel", "Cancel")
            .style(ButtonStyle::Ghost)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(Created::Closed)));
        let facts = match &self.facts {
            None => return page.child(small("Asking GitHub…".into(), Color::Muted)),
            Some(Err(error)) => {
                let error = small(error.to_string(), Color::Danger);
                return page.child(error).child(h_flex().child(cancel));
            }
            Some(Ok(facts)) => facts,
        };
        let same = facts.base == self.branch;
        let loose = self.git.read(cx).status.entries.len();
        let count = facts.commits.len();
        let (about, color) = if same {
            (
                format!("You are on {}. Create a branch first.", self.branch),
                Color::Warning,
            )
        } else if count == 0 {
            (
                format!("There are no commits that {} does not have.", facts.base),
                Color::Warning,
            )
        } else if count == 1 {
            ("1 commit".into(), Color::Muted)
        } else {
            (format!("{count} commits"), Color::Muted)
        };
        let ready = !same
            && count > 0
            && self.busy.is_none()
            && !self.title.read(cx).text().trim().is_empty();
        let weak = cx.entity().downgrade();
        page.child(
            v_flex()
                .gap_1()
                .child(
                    Label::new(self.branch.clone())
                        .size(LabelSize::Small)
                        .color(Color::Accent)
                        .mono()
                        .truncate(),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Label::new("into")
                                .size(LabelSize::Small)
                                .color(Color::Muted),
                        )
                        .child(
                            Select::new("new-pull-base", facts.base.clone())
                                .size(ButtonSize::Compact)
                                .options(facts.bases.iter().map(|base| {
                                    let (weak, name) = (weak.clone(), base.clone());
                                    SelectOption::new(base.clone())
                                        .selected(*base == facts.base)
                                        .on_select(move |_, cx| {
                                            let name = name.clone();
                                            weak.update(cx, |this, cx| this.choose(name, cx)).ok();
                                        })
                                })),
                        ),
                )
                .child(small(about, color))
                .when(loose > 0, |this| {
                    this.child(small(
                        if loose == 1 {
                            "1 changed file is not committed and stays out.".into()
                        } else {
                            format!("{loose} changed files are not committed and stay out.")
                        },
                        Color::Warning,
                    ))
                }),
        )
        .child(self.title.clone())
        .child(self.body.clone())
        .when(settings::flag("ai", cx), |this| {
            this.child(
                h_flex().child(
                    Button::new("new-pull-write", "Write it with the agent")
                        .icon(IconName::Sparkles)
                        .size(ButtonSize::Compact)
                        .disabled(self.busy.is_some() || count == 0)
                        .on_click(cx.listener(|this, _, _, cx| this.write(cx))),
                ),
            )
        })
        .child(
            h_flex()
                .gap_2()
                .child(
                    Switch::new("new-pull-draft", self.draft).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.draft = !this.draft;
                            cx.notify();
                        },
                    )),
                )
                .child(Label::new("Still a draft").size(LabelSize::Small)),
        )
        .children(
            self.issue
                .clone()
                .map(|issue| small(issue.to_string(), Color::Danger)),
        )
        .child(
            h_flex()
                .gap_2()
                .child(
                    Button::new("new-pull-go", self.busy.unwrap_or("Create"))
                        .style(ButtonStyle::Filled)
                        .disabled(!ready)
                        .on_click(cx.listener(|this, _, _, cx| this.create(cx))),
                )
                .child(cancel),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggests_a_title() {
        let with = |commits: &[&str], template: &str| Facts {
            commits: commits.iter().map(|one| one.to_string()).collect(),
            template: template.into(),
            ..Facts::default()
        };
        assert_eq!(
            suggest("fix/x", &with(&["fix: a"], "")),
            ("fix: a".into(), String::new())
        );
        assert_eq!(
            suggest("feat/new-login", &with(&["b", "a"], "")),
            ("New login".into(), "- a\n- b".into())
        );
        assert_eq!(suggest("x", &with(&["b", "a"], "## Why\n")).1, "## Why");
    }
}
