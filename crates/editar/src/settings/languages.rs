use gpui::Subscription;
use serde_json::{Value, json};
use ui::prelude::*;

use crate::{editor::syntax::Lang, settings};

const KEY: &str = "own_languages";
const FIELDS: [(&str, &str, &str); 5] = [
    ("name", "Name", "Zebra"),
    ("files", "File endings", ".zeb .zebra"),
    ("comment", "Comments start with", "//"),
    ("keywords", "Words to highlight", "if else fn return"),
    ("server", "Language server (optional)", "zebra-lsp --stdio"),
];

pub struct LanguagesView {
    fields: [Entity<TextInput>; 5],
    like: Option<&'static str>,
    open: Option<Option<String>>,
    issue: Option<&'static str>,
    _subscription: Subscription,
}

impl LanguagesView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            fields: FIELDS.map(|(.., hint)| cx.new(|cx| TextInput::new(cx).placeholder(hint))),
            like: None,
            open: None,
            issue: None,
            _subscription: cx.observe_global::<settings::Settings>(|_, cx| cx.notify()),
        }
    }

    fn edit(&mut self, name: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let spec = name
            .as_ref()
            .map(|name| settings::get(KEY, cx)[name].clone());
        let spec = spec.unwrap_or_default();
        for ((key, ..), field) in FIELDS.iter().zip(&self.fields) {
            let text = match &spec[*key] {
                Value::Array(all) => {
                    let all: Vec<_> = all.iter().filter_map(Value::as_str).collect();
                    all.join(" ")
                }
                value => value.as_str().unwrap_or_default().to_string(),
            };
            let text = if *key == "name" {
                name.clone().unwrap_or_default()
            } else {
                text
            };
            field.update(cx, |field, cx| field.set_text(text, cx));
        }
        self.like = spec["like"]
            .as_str()
            .and_then(|like| Lang::grown().find(|name| *name == like));
        (self.open, self.issue) = (Some(name), None);
        self.fields[0].read(cx).focus(window);
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let texts = self
            .fields
            .each_ref()
            .map(|field| field.read(cx).text().trim().to_string());
        let [name, files, comment, keywords, server] = texts;
        let files: Vec<_> = files
            .split([' ', ','])
            .filter(|file| !file.is_empty())
            .map(|file| file.trim_start_matches('*').to_string())
            .collect();
        self.issue = if name.is_empty() {
            Some("Write its name")
        } else if files.is_empty() {
            Some("Write how its files end, for example .zeb")
        } else {
            None
        };
        if self.issue.is_some() {
            return cx.notify();
        }
        let mut all = settings::get(KEY, cx);
        if let (Some(all), Some(Some(old))) = (all.as_object_mut(), &self.open) {
            all.remove(old);
        }
        let mut spec = json!({ "files": files, "like": self.like });
        for (key, text) in [
            ("comment", comment),
            ("keywords", keywords),
            ("server", server),
        ] {
            if !text.is_empty() {
                spec[key] = json!(text);
            }
        }
        all[name] = spec;
        settings::set(KEY, all, cx);
        self.open = None;
        cx.notify();
    }

    fn render_form(&self, cx: &mut Context<Self>) -> Div {
        let weak = cx.entity().downgrade();
        let pick = move |like: Option<&'static str>| {
            let weak = weak.clone();
            move |_: &mut Window, cx: &mut App| {
                weak.update(cx, |this, cx| {
                    this.like = like;
                    cx.notify();
                })
                .ok();
            }
        };
        let looks = Select::new("language-like", self.like.unwrap_or("Only the words below"))
            .size(ButtonSize::Compact)
            .option(
                SelectOption::new("Only the words below")
                    .selected(self.like.is_none())
                    .on_select(pick(None)),
            )
            .options(Lang::grown().map(|name| {
                SelectOption::new(name)
                    .selected(self.like == Some(name))
                    .on_select(pick(Some(name)))
            }));
        let label =
            |text: &'static str| Label::new(text).size(LabelSize::Small).color(Color::Muted);
        let field = |ix: usize| {
            v_flex()
                .w_full()
                .gap_1()
                .child(label(FIELDS[ix].1))
                .child(self.fields[ix].clone())
        };
        let (like, bare) = (self.like, self.like.is_none());
        v_flex()
            .w_full()
            .p_3()
            .gap_3()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().colors.border)
            .child(field(0))
            .child(field(1))
            .child(
                v_flex()
                    .gap_1()
                    .child(label("Colours like"))
                    .child(h_flex().child(looks)),
            )
            .children(bare.then(|| field(3)))
            .child(field(2))
            .child(field(4))
            .children(self.issue.map(|issue| {
                Label::new(issue)
                    .size(LabelSize::Small)
                    .color(Color::Danger)
            }))
            .when(like.is_some(), |this| {
                this.child(label(
                    "The highlighting is as good as the two languages are alike.",
                ))
            })
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("language-save", "Save")
                            .style(ButtonStyle::Filled)
                            .size(ButtonSize::Compact)
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                    )
                    .child(
                        Button::new("language-cancel", "Cancel")
                            .style(ButtonStyle::Ghost)
                            .size(ButtonSize::Compact)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open = None;
                                cx.notify();
                            })),
                    ),
            )
    }
}

impl Render for LanguagesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let all = settings::get(KEY, cx);
        let rows: Vec<_> = all
            .as_object()
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(ix, (name, spec))| {
                let files = crate::language::lsp::strings(&spec["files"]).unwrap_or_default();
                let (edited, removed) = (name.clone(), name.clone());
                h_flex()
                    .w_full()
                    .gap_2()
                    .child(Label::new(name.clone()).medium())
                    .child(
                        div().flex_1().min_w_0().child(
                            Label::new(files.join(" "))
                                .size(LabelSize::Small)
                                .color(Color::Muted)
                                .truncate(),
                        ),
                    )
                    .child(
                        IconButton::new(("language-edit", ix), IconName::Pencil)
                            .size(ButtonSize::Compact)
                            .tooltip("Edit")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.edit(Some(edited.clone()), window, cx)
                            })),
                    )
                    .child(
                        IconButton::new(("language-remove", ix), IconName::Trash)
                            .size(ButtonSize::Compact)
                            .tooltip("Remove")
                            .on_click(move |_, _, cx| {
                                let mut all = settings::get(KEY, cx);
                                all.as_object_mut().and_then(|all| all.remove(&removed));
                                settings::set(KEY, all, cx);
                            }),
                    )
            })
            .collect();
        v_flex()
            .w_full()
            .gap_2()
            .child(
                h_flex()
                    .w_full()
                    .gap_3()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(Label::new("Your own languages").medium())
                            .child(
                                Label::new(
                                    "For a language EditAR does not know, or one you are making.",
                                )
                                .size(LabelSize::Small)
                                .color(Color::Muted),
                            ),
                    )
                    .when(self.open.is_none(), |this| {
                        this.child(
                            Button::new("language-add", "Add a language")
                                .icon(IconName::Plus)
                                .size(ButtonSize::Compact)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.edit(None, window, cx)),
                                ),
                        )
                    }),
            )
            .children(rows)
            .when(self.open.is_some(), |this| this.child(self.render_form(cx)))
    }
}
