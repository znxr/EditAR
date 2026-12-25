use std::{
    path::{Path, PathBuf},
    rc::Rc,
};

use gpui::{Action, App, Subscription};
use serde_json::{Value, json};
use ui::prelude::*;

use crate::{
    actions,
    palette::Item as Entry,
    settings,
    workspace::{Workspace, act},
};

pub const KINDS: [(&str, &str, IconName, &str); 5] = [
    (
        "terminal",
        "Run in a terminal",
        IconName::Terminal,
        "make dev",
    ),
    (
        "quiet",
        "Run in the background",
        IconName::Zap,
        "php artisan optimize:clear",
    ),
    (
        "agent",
        "Ask agent",
        IconName::Sparkles,
        "Write tests for {file}",
    ),
    (
        "open",
        "Open a link or file",
        IconName::ExternalLink,
        "https://github.com/search?q={selection}",
    ),
    (
        "editar",
        "Run EditAR commands",
        IconName::Command,
        "Save all\nFormat document",
    ),
];

pub const SLOTS: &str = "{file} {name} {folder} {project} {line} {selection} {branch}";

#[derive(Clone, PartialEq, Debug)]
pub struct Custom {
    pub name: String,
    pub kind: String,
    pub run: String,
    pub key: String,
    pub confirm: bool,
    pub button: String,
}

pub const BUTTONS: [(&str, &str); 3] = [("", "None"), ("run", "Run"), ("build", "Build")];

#[derive(Clone, PartialEq, Action)]
#[action(namespace = workspace, no_json)]
pub struct RunCustom {
    pub name: String,
}

impl Custom {
    pub fn read(value: &Value) -> Option<Self> {
        let text = |key: &str| value[key].as_str().unwrap_or_default().trim().to_string();
        let custom = Self {
            name: text("name"),
            kind: text("kind"),
            run: text("run"),
            key: text("key"),
            confirm: value["confirm"] == true,
            button: text("button"),
        };
        (!custom.name.is_empty()
            && !custom.run.is_empty()
            && KINDS.iter().any(|(kind, ..)| *kind == custom.kind))
        .then_some(custom)
    }

    fn write(&self) -> Value {
        json!({ "name": self.name, "kind": self.kind, "run": self.run, "key": self.key, "confirm": self.confirm, "button": self.button })
    }

    pub fn icon(&self) -> IconName {
        KINDS
            .iter()
            .find(|(kind, ..)| *kind == self.kind)
            .map_or(IconName::Command, |(_, _, icon, _)| *icon)
    }
}

pub fn every(cx: &App) -> Vec<Custom> {
    let user = settings::user(cx);
    let places = user["projects"]
        .as_object()
        .into_iter()
        .flat_map(|all| all.values())
        .chain([&user]);
    let found = places
        .flat_map(|place| place["custom_commands"].as_array().into_iter().flatten())
        .filter_map(Custom::read);
    found.filter(|custom| !custom.key.is_empty()).collect()
}

fn own(project: Option<&Path>, cx: &App) -> Vec<Custom> {
    let user = settings::user(cx);
    let list = match project {
        Some(root) => &user["projects"][root.to_string_lossy().as_ref()]["custom_commands"],
        None => &user["custom_commands"],
    };
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(Custom::read)
        .collect()
}

pub fn all(root: Option<&Path>, cx: &App) -> Vec<(Custom, bool)> {
    let mut out: Vec<_> = root
        .into_iter()
        .flat_map(|root| own(Some(root), cx))
        .map(|one| (one, true))
        .collect();
    for one in own(None, cx) {
        if !out.iter().any(|(other, _)| other.name == one.name) {
            out.push((one, false));
        }
    }
    out
}

pub fn save(custom: Custom, project: Option<&Path>, cx: &mut App) {
    let mut list: Vec<_> = own(project, cx)
        .into_iter()
        .filter(|one| one.name != custom.name)
        .collect();
    list.push(custom);
    store(list, project, cx);
}

pub fn remove(name: &str, project: Option<&Path>, cx: &mut App) {
    let list: Vec<_> = own(project, cx)
        .into_iter()
        .filter(|one| one.name != name)
        .collect();
    store(list, project, cx);
}

fn store(list: Vec<Custom>, project: Option<&Path>, cx: &mut App) {
    let value =
        (!list.is_empty()).then(|| json!(list.iter().map(Custom::write).collect::<Vec<_>>()));
    settings::store(
        project
            .map(|root| root.to_string_lossy().into_owned())
            .as_deref(),
        "custom_commands",
        value,
        cx,
    );
    crate::settings::keymap::refresh(cx);
}

fn quote_at(before: &str) -> Option<char> {
    let (mut open, mut chars) = (None, before.chars());
    while let Some(c) = chars.next() {
        match (open, c) {
            (Some(quote), c) if c == quote => open = None,
            (None | Some('"'), '\\') => drop(chars.next()),
            (None, '\'' | '"') => open = Some(c),
            _ => {}
        }
    }
    open
}

pub fn fill(text: &str, kind: &str, slots: &[(&str, String)]) -> Result<String, &'static str> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        match slots.iter().find(|(name, _)| rest.starts_with(name)) {
            Some((name, value)) => {
                out.push_str(&match kind {
                    "terminal" | "quiet" => {
                        let quoted = actions::quote(value);
                        match quote_at(&text[..text.len() - rest.len()]).filter(|_| quoted != *value) {
                            Some(_) if text.contains("$(") || text.contains('`') => return Err("a value with spaces or symbols cannot go inside quotes that also have $( )"),
                            Some(quote) => format!("{quote}{quoted}{quote}"),
                            None => quoted,
                        }
                    }
                    "open" if text.contains("://") => encode(value),
                    _ => value.clone(),
                });
                rest = &rest[name.len()..];
            }
            None => {
                out.push('{');
                rest = &rest[1..];
            }
        }
    }
    Ok(out + rest)
}

pub fn from_here(text: String, root: &Path) -> String {
    let program = text.split_whitespace().next().unwrap_or_default();
    if !program.is_empty()
        && !program.contains(['/', '\\'])
        && root.join(program).is_file()
        && crate::os::on_path(program).is_none()
    {
        let here = if cfg!(windows) { ".\\" } else { "./" };
        return format!("{here}{}", text.trim_start());
    }
    text
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || b"-_.~/".contains(&byte) {
                (byte as char).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

pub fn entries(root: Option<&Path>, cx: &App) -> Vec<Entry> {
    let mut out: Vec<_> = all(root, cx)
        .into_iter()
        .map(|(custom, local)| {
            let key = ui::action_key(
                &RunCustom {
                    name: custom.name.clone(),
                },
                cx,
            );
            let shared = Rc::new(custom);
            let run = shared.clone();
            let mut entry = Entry::new(
                shared.icon(),
                shared.name.clone(),
                if local {
                    "Yours, this project"
                } else {
                    "Yours"
                },
                move |this: &mut Workspace, window, cx| {
                    this.run_custom(run.as_ref().clone(), window, cx)
                },
            );
            entry.key = key;
            entry.color = Color::Accent;
            entry
        })
        .collect();
    out.push(Entry::new(
        IconName::Plus,
        "Create a custom command…",
        "",
        |this, window, cx| this.show_settings(crate::settings::view::Section::Commands, window, cx),
    ));
    out
}

#[derive(Clone)]
struct Draft {
    was: Option<(String, bool)>,
    kind: usize,
    key: String,
    confirm: bool,
    button: String,
    local: bool,
    issue: Option<SharedString>,
}

pub struct CommandsView {
    root: Option<PathBuf>,
    draft: Option<Draft>,
    name: Entity<TextInput>,
    run: Entity<TextInput>,
    recording: Option<Subscription>,
    _subscription: Subscription,
}

impl CommandsView {
    pub fn new(root: Option<PathBuf>, cx: &mut Context<Self>) -> Self {
        Self {
            root,
            draft: None,
            name: cx.new(|cx| TextInput::new(cx).placeholder("Name in the palette")),
            run: cx.new(|cx| TextInput::new(cx).multiline(8).mono()),
            recording: None,
            _subscription: cx.observe_global::<settings::Settings>(|_, cx| cx.notify()),
        }
    }

    fn edit(&mut self, from: Option<(Custom, bool)>, window: &mut Window, cx: &mut Context<Self>) {
        let kind = from
            .as_ref()
            .and_then(|(one, _)| KINDS.iter().position(|(kind, ..)| *kind == one.kind))
            .unwrap_or(0);
        let (name, run) = from
            .as_ref()
            .map(|(one, _)| (one.name.clone(), one.run.clone()))
            .unwrap_or_default();
        self.draft = Some(Draft {
            was: from.as_ref().map(|(one, local)| (one.name.clone(), *local)),
            kind,
            key: from
                .as_ref()
                .map(|(one, _)| one.key.clone())
                .unwrap_or_default(),
            confirm: from.as_ref().is_some_and(|(one, _)| one.confirm),
            button: from
                .as_ref()
                .map(|(one, _)| one.button.clone())
                .unwrap_or_default(),
            local: from.as_ref().is_some_and(|(_, local)| *local),
            issue: None,
        });
        self.name.update(cx, |input, cx| input.set_text(name, cx));
        self.run.update(cx, |input, cx| input.set_text(run, cx));
        self.choose(kind, cx);
        self.name.read(cx).focus(window);
    }

    pub fn assign(&mut self, button: &str, window: &mut Window, cx: &mut Context<Self>) {
        let found = all(self.root.as_deref(), cx)
            .into_iter()
            .find(|(one, _)| one.button == button);
        let fresh = found.is_none();
        self.edit(found, window, cx);
        if let Some(draft) = self.draft.as_mut().filter(|_| fresh) {
            draft.button = button.into();
            draft.local = self.root.is_some();
            self.name
                .update(cx, |input, cx| input.set_text("Run project", cx));
            self.run.read(cx).focus(window);
        }
    }

    fn choose(&mut self, kind: usize, cx: &mut Context<Self>) {
        if let Some(draft) = &mut self.draft {
            draft.kind = kind;
        }
        self.run
            .update(cx, |input, cx| input.set_placeholder(KINDS[kind].3, cx));
        cx.notify();
    }

    fn record(&mut self, cx: &mut Context<Self>) {
        let weak = cx.entity().downgrade();
        self.recording = Some(cx.intercept_keystrokes(move |event, _, cx| {
            cx.stop_propagation();
            let key = event.keystroke.clone();
            weak.update(cx, |this, cx| {
                if ["shift", "control", "alt", "platform", "function"].contains(&key.key.as_str()) {
                    return;
                }
                this.recording = None;
                let keys = key.unparse();
                if let Some(draft) = this.draft.as_mut().filter(|_| keys != "escape") {
                    draft.issue = None;
                    if crate::settings::keymaps::is_plain(&keys) {
                        draft.issue =
                            Some("Add Ctrl, Alt or a function key, so you can still type.".into());
                    } else {
                        draft.key = keys;
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn keep(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.draft.clone() else {
            return;
        };
        let custom = Custom {
            name: self.name.read(cx).text().trim().into(),
            kind: KINDS[draft.kind].0.into(),
            run: self.run.read(cx).text().trim().into(),
            key: draft.key,
            confirm: draft.confirm,
            button: draft.button,
        };
        let place = self.root.as_deref().filter(|_| draft.local);
        let was = draft.was.as_ref();
        let taken = was != Some(&(custom.name.clone(), draft.local))
            && own(place, cx).iter().any(|one| one.name == custom.name);
        let issue = if custom.name.is_empty() {
            Some("Give it a name.")
        } else if custom.run.is_empty() {
            Some("Write what it does.")
        } else if taken {
            Some("You already have a command with that name.")
        } else {
            None
        };
        if let (Some(issue), Some(draft)) = (issue, &mut self.draft) {
            draft.issue = Some(issue.into());
            return cx.notify();
        }
        if let Some((name, local)) = was {
            remove(name, self.root.as_deref().filter(|_| *local), cx);
        }
        let rivals = own(place, cx).into_iter();
        for one in rivals.filter(|one| !one.button.is_empty() && one.button == custom.button) {
            save(
                Custom {
                    button: String::new(),
                    ..one
                },
                place,
                cx,
            );
        }
        save(custom, place, cx);
        self.draft = None;
        cx.notify();
    }

    fn render_form(&self, draft: &Draft, cx: &mut Context<Self>) -> Div {
        let colors = cx.theme().colors;
        let label =
            |text: &'static str| Label::new(text).size(LabelSize::Small).color(Color::Muted);
        let weak = cx.entity().downgrade();
        let recording = self.recording.is_some();
        let clash = crate::settings::keymap::uses(&draft.key, cx);
        let keys = if recording {
            "Press the keys…".into()
        } else {
            crate::settings::keymap::keys_text(&draft.key).unwrap_or("Add a shortcut".into())
        };
        v_flex()
            .w_full()
            .p_4()
            .gap_4()
            .rounded_lg()
            .border_1()
            .border_color(colors.border)
            .bg(colors.surface)
            .child(
                v_flex()
                    .w_full()
                    .gap_1p5()
                    .child(label("Name"))
                    .child(self.name.clone()),
            )
            .child(
                v_flex()
                    .w_full()
                    .gap_1p5()
                    .child(label("What it does"))
                    .child(
                        h_flex().child(
                            Select::new("command-kind", KINDS[draft.kind].1)
                                .icon(KINDS[draft.kind].2)
                                .options(KINDS.iter().enumerate().map(|(ix, (_, title, ..))| {
                                    let weak = weak.clone();
                                    SelectOption::new(*title)
                                        .selected(ix == draft.kind)
                                        .on_select(move |_, cx| {
                                            weak.update(cx, |this, cx| this.choose(ix, cx)).ok();
                                        })
                                })),
                        ),
                    ),
            )
            .child(
                v_flex()
                    .w_full()
                    .gap_1p5()
                    .child(label(
                        [
                            "Command",
                            "Command",
                            "Message for the agent",
                            "Link or file",
                            "One palette command per line",
                        ][draft.kind],
                    ))
                    .child(self.run.clone())
                    .when(draft.kind < 4, |this| {
                        this.child(h_flex().flex_wrap().gap_1().children(
                            SLOTS.split(' ').enumerate().map(|(ix, slot)| {
                                Button::new(("command-slot", ix), slot)
                                    .size(ButtonSize::Compact)
                                    .style(ButtonStyle::Subtle)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.run.update(cx, |input, cx| {
                                            let at = input.cursor();
                                            input.replace_range(at..at, slot, cx);
                                            input.focus(window);
                                        })
                                    }))
                            }),
                        ))
                    }),
            )
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .gap_3()
                    .child(
                        Button::new("command-key", keys)
                            .icon(IconName::Keyboard)
                            .selected(recording)
                            .on_click(cx.listener(|this, _, _, cx| this.record(cx))),
                    )
                    .when(!draft.key.is_empty(), |this| {
                        this.child(
                            IconButton::new("command-no-key", IconName::Close)
                                .size(ButtonSize::Compact)
                                .tooltip("Remove the shortcut")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(draft) = &mut this.draft {
                                        draft.key.clear();
                                    }
                                    cx.notify();
                                })),
                        )
                    })
                    .children(clash.map(|other| {
                        Label::new(format!("Replaces “{other}” in the editor"))
                            .size(LabelSize::Small)
                            .color(Color::Warning)
                    })),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Checkbox::new("command-confirm", draft.confirm).on_click(cx.listener(
                            |this, _, _, cx| {
                                if let Some(draft) = &mut this.draft {
                                    draft.confirm = !draft.confirm;
                                }
                                cx.notify();
                            },
                        )),
                    )
                    .child(Label::new("Ask before running it")),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(Label::new("Button of the title bar that runs it"))
                    .children(BUTTONS.map(|(button, title)| {
                        Button::new(SharedString::from(format!("command-button-{title}")), title)
                            .size(ButtonSize::Compact)
                            .selected(draft.button == button)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(draft) = &mut this.draft {
                                    draft.button = button.into();
                                }
                                cx.notify();
                            }))
                    })),
            )
            .when(self.root.is_some(), |this| {
                this.child(
                    h_flex()
                        .gap_2()
                        .child(
                            Checkbox::new("command-local", draft.local).on_click(cx.listener(
                                |this, _, _, cx| {
                                    if let Some(draft) = &mut this.draft {
                                        draft.local = !draft.local;
                                    }
                                    cx.notify();
                                },
                            )),
                        )
                        .child(Label::new("Only in this project")),
                )
            })
            .children(draft.issue.clone().map(|issue| {
                Label::new(issue)
                    .size(LabelSize::Small)
                    .color(Color::Danger)
            }))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("command-save", "Save")
                            .style(ButtonStyle::Filled)
                            .on_click(cx.listener(|this, _, _, cx| this.keep(cx))),
                    )
                    .child(
                        Button::new("command-cancel", "Cancel")
                            .style(ButtonStyle::Ghost)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.draft = None;
                                this.recording = None;
                                cx.notify();
                            })),
                    ),
            )
    }
}

impl CommandsView {
    pub fn is_recording(&self) -> bool {
        self.recording.is_some()
    }
}

impl Render for CommandsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        if let Some(draft) = self.draft.clone() {
            return self.render_form(&draft, cx);
        }
        let all = all(self.root.as_deref(), cx);
        let empty = all.is_empty();
        let rows: Vec<_> = all
            .into_iter()
            .enumerate()
            .map(|(ix, (custom, local))| {
                let (edited, tried, gone) = (custom.clone(), custom.clone(), custom.name.clone());
                h_flex()
                    .w_full()
                    .py(ui::fit(12., 7.))
                    .gap_3()
                    .border_b_1()
                    .border_color(colors.border_variant)
                    .child(Icon::new(custom.icon()).color(Color::Accent))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(Label::new(custom.name.clone()).medium().truncate())
                            .child(
                                Label::new(custom.run.lines().collect::<Vec<_>>().join(" · "))
                                    .size(LabelSize::Small)
                                    .color(Color::Muted)
                                    .mono()
                                    .truncate(),
                            ),
                    )
                    .children(
                        BUTTONS[1..]
                            .iter()
                            .find(|(button, _)| *button == custom.button)
                            .map(|(_, title)| {
                                Label::new(format!("{title} button"))
                                    .size(LabelSize::XSmall)
                                    .color(Color::Accent)
                            }),
                    )
                    .when(local, |this| {
                        this.child(
                            Label::new("This project")
                                .size(LabelSize::XSmall)
                                .color(Color::Placeholder),
                        )
                    })
                    .children(crate::settings::keymap::keys_text(&custom.key).map(Kbd::new))
                    .child(
                        Button::new(("command-try", ix), "Run")
                            .size(ButtonSize::Compact)
                            .on_click(move |_, window, cx| {
                                let custom = tried.clone();
                                act(window, cx, move |workspace, window, cx| {
                                    workspace.run_custom(custom, window, cx)
                                });
                            }),
                    )
                    .child(
                        IconButton::new(("command-edit", ix), IconName::Pencil)
                            .size(ButtonSize::Compact)
                            .tooltip("Edit")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.edit(Some((edited.clone(), local)), window, cx)
                            })),
                    )
                    .child(
                        IconButton::new(("command-remove", ix), IconName::Trash)
                            .size(ButtonSize::Compact)
                            .tooltip("Delete")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                remove(&gone, this.root.as_deref().filter(|_| local), cx);
                            })),
                    )
            })
            .collect();
        v_flex()
            .w_full()
            .gap_3()
            .when(empty, |this| this.child(Label::new("None yet. For example: start the dev server, clear a cache or ask the agent for tests of the open file.").color(Color::Muted)))
            .child(v_flex().w_full().children(rows))
            .child(h_flex().child(Button::new("command-new", "New command").icon(IconName::Plus).style(ButtonStyle::Filled).on_click(cx.listener(|this, _, window, cx| this.edit(None, window, cx)))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn fills_slots_safely() {
        let bad = "x'; echo BAD $(echo BAD) `echo BAD` \"";
        let slots = [
            ("{file}", "/a b/c.php".to_string()),
            ("{selection}", bad.into()),
        ];
        let fill = |text: &str, kind: &str| super::fill(text, kind, &slots);
        for text in [
            "echo {selection}",
            "echo \"{selection}\"",
            "echo '{selection}'",
            "echo \"\\\"\"{selection} | sed 's/^\"//'",
        ] {
            let output = std::process::Command::new("sh")
                .args(["-c", &fill(text, "quiet").unwrap()])
                .output()
                .unwrap();
            assert_eq!(
                String::from_utf8_lossy(&output.stdout).trim(),
                bad,
                "{text}"
            );
        }
        assert!(fill("echo \"$(cat {selection})\"", "terminal").is_err());
        assert_eq!(
            fill("cat {file} {other}", "terminal").unwrap(),
            "cat '/a b/c.php' {other}"
        );
        assert_eq!(
            fill("https://a.b/?q={file}", "open").unwrap(),
            "https://a.b/?q=/a%20b/c.php"
        );
        assert_eq!(
            fill("Explain {file}", "agent").unwrap(),
            "Explain /a b/c.php"
        );
    }

    #[test]
    fn finds_scripts_of_the_project() {
        let root = std::env::temp_dir().join(format!("editar-run-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("play.bat"), "").unwrap();
        let here = if cfg!(windows) { ".\\" } else { "./" };
        let told = |text: &str| from_here(text.into(), &root);
        assert_eq!(told("play.bat fast"), format!("{here}play.bat fast"));
        assert_eq!(told("bin/play.bat"), "bin/play.bat");
        assert_eq!(told("cargo run"), "cargo run");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn reads_commands() {
        let value =
            json!({ "name": "Dev", "kind": "terminal", "run": "make dev", "confirm": true });
        let custom = Custom::read(&value).unwrap();
        assert_eq!(Custom::read(&custom.write()), Some(custom));
        assert!(Custom::read(&json!({ "name": "x", "kind": "other", "run": "y" })).is_none());
    }
}
