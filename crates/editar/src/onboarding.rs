use gpui::{EventEmitter, FocusHandle, Focusable, MouseButton, ScrollHandle, Subscription};
use serde_json::{Value, json};
use ui::{
    ProgressBar, Switch, WithBar,
    menu::{Cancel, Confirm},
    prelude::*,
};

use crate::{
    agent::agents,
    caption_buttons::CaptionButtons,
    settings,
    settings::keymap,
    settings::keymaps,
    settings::view::{swatches, theme_list},
    settings::vscode::{ImportView, Origin, origins},
};

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Start,
    Review,
    Look,
    Keys,
    Vim,
    Agent,
    Ready,
}

pub enum TourEvent {
    Finished { open_folder: bool },
}

pub struct Onboarding {
    step: Step,
    origins: Vec<Origin>,
    from: Option<usize>,
    import: Option<Entity<ImportView>>,
    jobs: Vec<Entity<ImportView>>,
    moving: bool,
    scroll: ScrollHandle,
    focus: FocusHandle,
    subscriptions: Vec<Subscription>,
}

impl EventEmitter<TourEvent> for Onboarding {}

impl Focusable for Onboarding {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Onboarding {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            step: Step::Start,
            origins: origins(),
            from: None,
            import: None,
            jobs: Vec::new(),
            moving: false,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            subscriptions: vec![
                cx.observe_global::<settings::Settings>(|_, cx| cx.notify()),
                cx.observe_global::<agents::Installs>(|_, cx| cx.notify()),
            ],
        }
    }

    pub fn jobs(&self) -> Vec<Entity<ImportView>> {
        self.jobs.clone()
    }

    fn steps(&self, cx: &App) -> Vec<Step> {
        let import = self
            .import
            .as_ref()
            .filter(|_| self.from.is_some())
            .map(|import| import.read(cx));
        let mut out = vec![Step::Start];
        out.extend(self.from.map(|_| Step::Review));
        out.push(Step::Look);
        out.extend((!import.is_some_and(|import| import.base().is_some())).then_some(Step::Keys));
        out.extend([Step::Vim, Step::Agent, Step::Ready]);
        out
    }

    fn choose(&mut self, from: Option<usize>, cx: &mut Context<Self>) {
        if self
            .import
            .as_ref()
            .is_some_and(|import| import.read(cx).is_started())
        {
            return;
        }
        self.from = from;
        if let Some(ix) = from {
            let import = self.import.clone().unwrap_or_else(|| {
                let import = cx.new(|cx| ImportView::new(None, None, cx));
                import.update(cx, |import, _| import.embedded = true);
                self.subscriptions
                    .push(cx.observe(&import, |_, _, cx| cx.notify()));
                import
            });
            import.update(cx, |import, cx| import.pick(ix, cx));
            self.import = Some(import);
        }
        cx.notify();
    }

    fn go(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let steps = self.steps(cx);
        let at = steps
            .iter()
            .position(|step| *step == self.step)
            .unwrap_or(0);
        if forward {
            match (self.step, &self.import) {
                (Step::Review, Some(import)) if !import.read(cx).is_started() => {
                    let import = import.clone();
                    self.jobs.push(import.clone());
                    window.defer(cx, move |window, cx| {
                        import.update(cx, |import, cx| import.start(window, cx))
                    });
                }
                (Step::Ready, _) => return self.finish(false, cx),
                _ => {}
            }
        }
        let next = if forward {
            at + 1
        } else {
            at.saturating_sub(1)
        };
        self.step = steps[next.min(steps.len() - 1)];
        self.scroll.set_offset(gpui::point(px(0.), px(0.)));
        window.focus(&self.focus);
        cx.notify();
    }

    fn finish(&mut self, open_folder: bool, cx: &mut Context<Self>) {
        settings::update_state(|state| state["onboarded"] = json!(true));
        cx.emit(TourEvent::Finished { open_folder });
    }

    fn card(&self, id: (&'static str, usize), on: bool, cx: &App) -> Stateful<Div> {
        let colors = cx.theme().colors;
        h_flex()
            .id(id)
            .p_3()
            .gap_3()
            .rounded_lg()
            .border_1()
            .border_color(if on { colors.accent } else { colors.border })
            .bg(if on {
                colors.accent.opacity(0.1)
            } else {
                colors.surface
            })
            .cursor_pointer()
            .hover(|style| {
                style.border_color(if on {
                    colors.accent
                } else {
                    colors.text_disabled
                })
            })
    }

    fn badge(&self, icon: IconName, on: bool, cx: &App) -> Div {
        let colors = cx.theme().colors;
        h_flex()
            .flex_none()
            .size(rems_from_px(38.))
            .justify_center()
            .rounded_lg()
            .bg(if on {
                colors.accent.opacity(0.2)
            } else {
                colors.element
            })
            .child(Icon::new(icon).color(if on { Color::Accent } else { Color::Muted }))
    }

    fn render_start(&self, cx: &mut Context<Self>) -> Div {
        let fresh = (
            "Start from zero",
            "EditAR's own settings. You choose the look and the shortcuts.",
            IconName::Sparkles,
        );
        let mut cards = vec![(None, fresh.0.to_string(), fresh.1.to_string(), fresh.2)];
        cards.extend(self.origins.iter().enumerate().map(|(ix, origin)| {
            (
                Some(ix),
                format!("Bring it from {}", origin.label),
                origin.brings().to_string(),
                IconName::Download,
            )
        }));
        let few = self.origins.is_empty();
        v_flex()
            .gap_2p5()
            .children(cards.into_iter().enumerate().map(|(ix, (from, title, detail, icon))| {
                let on = self.from == from;
                self.card(("tour-from", ix), on, cx)
                    .w_full()
                    .child(self.badge(icon, on, cx))
                    .child(v_flex().flex_1().min_w_0().child(Label::new(title).semibold()).child(Label::new(detail).size(LabelSize::Small).color(Color::Muted)))
                    .when(from.is_some(), |this| this.child(Label::new("Found here").size(LabelSize::XSmall).color(Color::Success)))
                    .when(on, |this| this.child(Icon::new(IconName::CheckCircle).color(Color::Accent)))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        this.choose(from, cx);
                        if event.click_count() == 2 {
                            this.go(true, window, cx);
                        }
                    }))
            }))
            .when(few, |this| this.child(Label::new("If you use VS Code, Zed or a JetBrains editor on another computer, you can import its files later from the command palette.").size(LabelSize::Small).color(Color::Placeholder)))
            .child(
                h_flex()
                    .pt_2()
                    .gap_2()
                    .child(Icon::new(IconName::Shield).size(IconSize::Small).color(Color::Placeholder))
                    .child(Label::new("No account needed and no telemetry.").size(LabelSize::Small).color(Color::Placeholder)),
            )
    }

    fn render_look(&self, cx: &mut Context<Self>) -> Div {
        let colors = cx.theme().colors;
        let title = |text: &'static str| Label::new(text).medium();
        let toggle = |key: &'static str, label: &'static str, detail: &'static str, cx: &App| {
            h_flex()
                .w_full()
                .gap_3()
                .py_2()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(Label::new(label).medium())
                        .child(
                            Label::new(detail)
                                .size(LabelSize::Small)
                                .color(Color::Muted),
                        ),
                )
                .child(
                    Switch::new(key, settings::flag(key, cx))
                        .on_click(move |_, _, cx| settings::toggle(key, cx)),
                )
        };
        v_flex()
            .gap_4()
            .child(theme_list(cx))
            .child(
                v_flex()
                    .gap_2()
                    .child(title("Accent color"))
                    .child(swatches(cx)),
            )
            .child(
                v_flex()
                    .border_t_1()
                    .border_color(colors.border_variant)
                    .children((!cfg!(windows)).then(|| {
                        toggle(
                            "glass",
                            "Glass",
                            "Lets the blurred desktop show through the window.",
                            cx,
                        )
                    }))
                    .child(toggle(
                        "minimap",
                        "Minimap",
                        "A small view of the whole file next to the scroll bar.",
                        cx,
                    ))
                    .child(toggle(
                        "format_on_save",
                        "Format on save",
                        "Tidies the file every time you save it.",
                        cx,
                    )),
            )
    }

    fn render_vim(&self, cx: &mut Context<Self>) -> Div {
        let on = settings::flag("vim", cx);
        let options = [
            (
                false,
                IconName::Keyboard,
                "No, I type normally",
                "The usual: click, select, copy and paste.",
            ),
            (
                true,
                IconName::Terminal,
                "Yes, Vim mode",
                "Normal, insert and visual modes in the code, hjkl in the panels, and Space for everything else.",
            ),
        ];
        let small =
            |text: &'static str| Label::new(text).size(LabelSize::Small).color(Color::Muted);
        v_flex()
            .gap_2p5()
            .children(options.into_iter().enumerate().map(|(ix, (value, icon, title, detail))| {
                self.card(("tour-vim", ix), on == value, cx)
                    .w_full()
                    .child(self.badge(icon, on == value, cx))
                    .child(v_flex().flex_1().min_w_0().child(Label::new(title).semibold()).child(small(detail)))
                    .when(on == value, |this| this.child(Icon::new(IconName::CheckCircle).color(Color::Accent)))
                    .on_click(move |_, _, cx| settings::set("vim", json!(value), cx))
            }))
            .when(on, |this| {
                this.child(
                    v_flex()
                        .pt_2()
                        .gap_2()
                        .child(Label::new("Bring your keys and options").medium())
                        .child(crate::settings::view::vim_sources(cx))
                        .child(small("Not sure what to press? Wait half a second and EditAR shows what can come next.")),
                )
            })
    }

    fn render_keys(&self, cx: &mut Context<Self>) -> Div {
        let colors = cx.theme().colors;
        let current = settings::text("keymap_base", cx);
        let shown = [
            ("Go to file", "workspace::OpenFiles"),
            ("Commands", "workspace::OpenPalette"),
            ("Go to definition", "editor::GoToDefinition"),
            ("Rename", "editor::Rename"),
            ("Format", "editor::Format"),
            ("Duplicate line", "editor::DuplicateDown"),
        ];
        let cards = keymaps::BASES
            .into_iter()
            .enumerate()
            .map(|(ix, (name, _))| {
                let on = current == name;
                let keys = keymap::samples(name, &shown.map(|(_, action)| action), cx);
                self.card(("tour-keys", ix), on, cx)
                    .flex_col()
                    .items_start()
                    .w(relative(0.485))
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .child(Label::new(name).semibold())
                            .when(on, |this| {
                                this.child(
                                    Icon::new(IconName::CheckCircle)
                                        .size(IconSize::Small)
                                        .color(Color::Accent),
                                )
                            }),
                    )
                    .child(
                        v_flex()
                            .w_full()
                            .gap_1()
                            .pt_1()
                            .border_t_1()
                            .border_color(colors.border_variant)
                            .children(shown.iter().zip(keys).map(|((label, _), keys)| {
                                h_flex()
                                    .w_full()
                                    .h(rems_from_px(24.))
                                    .justify_between()
                                    .child(
                                        Label::new(*label)
                                            .size(LabelSize::Small)
                                            .color(Color::Muted),
                                    )
                                    .map(|this| match keys {
                                        Some(keys) => this.child(Kbd::new(keys)),
                                        None => this.child(
                                            Label::new("None")
                                                .size(LabelSize::XSmall)
                                                .color(Color::Placeholder),
                                        ),
                                    })
                            })),
                    )
                    .on_click(move |_, _, cx| keymap::set_base(name, cx))
            });
        h_flex()
            .w_full()
            .flex_wrap()
            .justify_between()
            .items_start()
            .gap_y_3()
            .children(cards.collect::<Vec<_>>())
    }

    fn render_agent(&self, cx: &mut Context<Self>) -> Div {
        let on = settings::flag("ai", cx);
        let current = settings::text("agent", cx);
        let choice = |ix: usize,
                      wanted: bool,
                      icon: IconName,
                      title: &'static str,
                      detail: &'static str,
                      cx: &mut Context<Self>| {
            let picked = on == wanted;
            self.card(("tour-ai", ix), picked, cx)
                .w_full()
                .child(self.badge(icon, picked, cx))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(Label::new(title).semibold())
                        .child(
                            Label::new(detail)
                                .size(LabelSize::Small)
                                .color(Color::Muted),
                        ),
                )
                .when(picked, |this| {
                    this.child(Icon::new(IconName::CheckCircle).color(Color::Accent))
                })
                .on_click(move |_, _, cx| settings::set("ai", json!(wanted), cx))
        };
        let list = agents::names(cx).into_iter().enumerate().map(|(ix, name)| {
            let picked = current == name;
            let here =
                agents::needs_adapter(&name) || agents::state(&name, cx) == agents::Install::Ready;
            let title = SharedString::from(name.clone());
            self.card(("tour-agent", ix), picked, cx)
                .w(relative(0.485))
                .py_2()
                .child(Label::new(title).medium())
                .child(div().flex_1())
                .when(here, |this| {
                    this.child(
                        Label::new("On this computer")
                            .size(LabelSize::XSmall)
                            .color(Color::Success),
                    )
                })
                .on_click(move |_, _, cx| settings::set("agent", json!(name), cx))
        });
        let list: Vec<_> = list.collect();
        v_flex()
            .gap_2p5()
            .child(choice(0, true, IconName::Sparkles, "With an AI agent", "A side panel where an agent reads and edits your project, always asking first.", cx))
            .child(choice(1, false, IconName::EyeOff, "Without AI", "No panel, no buttons and no AI menus anywhere. You can turn it on in Settings › Agent.", cx))
            .when(on, |this| {
                this.child(div().pt_3().child(Label::new("Which agent?").medium()))
                    .child(h_flex().w_full().flex_wrap().justify_between().gap_y_2().children(list))
                    .child(Label::new("It uses your own login. Nothing is installed or sent until you open the panel.").size(LabelSize::Small).color(Color::Placeholder))
            })
    }

    fn render_ready(&self, cx: &mut Context<Self>) -> Div {
        let colors = cx.theme().colors;
        let base = settings::text("keymap_base", cx);
        let agent = if settings::flag("ai", cx) {
            settings::text("agent", cx)
        } else {
            "Off".into()
        };
        let facts = [
            (IconName::Palette, "Theme", cx.theme().name.to_string()),
            (IconName::Keyboard, "Shortcuts", base.clone()),
            (IconName::Sparkles, "AI", agent),
        ];
        let tips = [
            ("Go to any file", "workspace::OpenFiles"),
            ("Find any command", "workspace::OpenPalette"),
            ("Open the terminal", "workspace::ToggleTerminal"),
            ("Settings", "workspace::OpenSettings"),
        ];
        let keys = keymap::current(&tips.map(|(_, action)| action), cx);
        let (done, total) = self
            .jobs
            .iter()
            .map(|job| job.read(cx).progress())
            .fold((0, 0), |sum, one| (sum.0 + one.0, sum.1 + one.1));
        let panel = || {
            v_flex()
                .w_full()
                .rounded_lg()
                .border_1()
                .border_color(colors.border)
                .bg(colors.surface)
                .px_4()
                .py_2()
        };
        let line = || h_flex().w_full().h(rems_from_px(34.)).gap_3();
        v_flex()
            .gap_4()
            .when(total > 0, |this| {
                this.child(
                    panel()
                        .gap_2()
                        .py_3()
                        .child(
                            h_flex()
                                .w_full()
                                .gap_2()
                                .child(if done < total {
                                    Spinner::new()
                                        .id("tour-jobs")
                                        .size(IconSize::Small)
                                        .into_any_element()
                                } else {
                                    Icon::new(IconName::CheckCircle)
                                        .size(IconSize::Small)
                                        .color(Color::Success)
                                        .into_any_element()
                                })
                                .child(
                                    Label::new(if done < total {
                                        "Finishing in the background"
                                    } else {
                                        "Your setup is in place"
                                    })
                                    .medium(),
                                )
                                .child(div().flex_1())
                                .child(
                                    Label::new(format!("{done} of {total}"))
                                        .size(LabelSize::Small)
                                        .color(Color::Muted),
                                ),
                        )
                        .child(ProgressBar::new(done as f32 / total as f32).color(
                            if done < total {
                                Color::Accent
                            } else {
                                Color::Success
                            },
                        )),
                )
            })
            .child(
                panel().children(facts.into_iter().map(|(icon, label, value)| {
                    line()
                        .child(Icon::new(icon).size(IconSize::Small).color(Color::Muted))
                        .child(Label::new(label).color(Color::Muted))
                        .child(div().flex_1())
                        .child(Label::new(value).medium())
                })),
            )
            .child(
                panel().children(tips.iter().zip(keys).map(|((label, _), keys)| {
                    line()
                        .child(Label::new(*label))
                        .child(div().flex_1())
                        .children(keys.map(Kbd::new))
                })),
            )
    }
}

impl Render for Onboarding {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let steps = self.steps(cx);
        let at = steps
            .iter()
            .position(|step| *step == self.step)
            .unwrap_or(0);
        let (title, about) = match self.step {
            Step::Start => (
                "Welcome to EditAR",
                "A minute to make it yours. Everything can be changed later in Settings.",
            ),
            Step::Review => (
                "This is what will come over",
                "Uncheck what you don't want. The files of the other editor are only read.",
            ),
            Step::Look => ("How should it look?", "Click one to try it on."),
            Step::Keys => (
                "Which shortcuts do your hands know?",
                "The official ones of each editor. You can change any of them later.",
            ),
            Step::Vim => (
                "Do you use Vim?",
                "If you don't know what it is, choose the first one. You can switch at any time with Ctrl Alt V.",
            ),
            Step::Agent => (
                "Do you want AI?",
                "It is up to you, and EditAR is complete without it.",
            ),
            Step::Ready => ("You're all set", "Open a project and start writing."),
        };
        let content = match self.step {
            Step::Start => self.render_start(cx).into_any_element(),
            Step::Review => div()
                .w_full()
                .h(rems_from_px(520.))
                .mx(px(-24.))
                .children(self.import.clone())
                .into_any_element(),
            Step::Look => self.render_look(cx).into_any_element(),
            Step::Keys => self.render_keys(cx).into_any_element(),
            Step::Vim => self.render_vim(cx).into_any_element(),
            Step::Agent => self.render_agent(cx).into_any_element(),
            Step::Ready => self.render_ready(cx).into_any_element(),
        };
        let caption = CaptionButtons::for_window(window);
        let last = self.step == Step::Ready;
        let dots = h_flex().gap_1p5().children((0..steps.len()).map(|ix| {
            div()
                .h(px(6.))
                .w(px(if ix == at { 20. } else { 6. }))
                .rounded_full()
                .bg(if ix <= at {
                    colors.accent
                } else {
                    colors.border
                })
        }));
        let bar = h_flex()
            .id("tour-bar")
            .relative()
            .flex_none()
            .w_full()
            .h(rems_from_px(40.))
            .justify_end()
            .when(cfg!(windows), |this| {
                this.child(crate::caption_buttons::drag_area(window))
            })
            .when(cfg!(not(windows)), |this| {
                this.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, _| this.moving = true),
                )
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _, _, _| this.moving = false),
                )
                .on_mouse_move(cx.listener(
                    |this, event: &gpui::MouseMoveEvent, window, _| {
                        if std::mem::take(&mut this.moving) && event.dragging() {
                            crate::os::move_window(window);
                        }
                    },
                ))
            })
            .children(caption);
        let footer = h_flex()
            .flex_none()
            .w_full()
            .max_w(rems_from_px(720.))
            .px_6()
            .py_4()
            .gap_2()
            .child(dots)
            .child(div().flex_1())
            .when(!last, |this| {
                this.child(
                    Button::new("tour-skip", "Skip")
                        .style(ButtonStyle::Ghost)
                        .tooltip("Start with what you have so far")
                        .on_click(cx.listener(|this, _, _, cx| this.finish(false, cx))),
                )
            })
            .when(at > 0, |this| {
                this.child(
                    Button::new("tour-back", "Back")
                        .on_click(cx.listener(|this, _, window, cx| this.go(false, window, cx))),
                )
            })
            .when(last, |this| {
                this.child(
                    Button::new("tour-open", "Open a folder…")
                        .icon(IconName::FolderOpen)
                        .on_click(cx.listener(|this, _, _, cx| this.finish(true, cx))),
                )
            })
            .child(
                Button::new(
                    "tour-next",
                    if last {
                        "Start"
                    } else if self.step == Step::Review {
                        "Import and continue"
                    } else {
                        "Continue"
                    },
                )
                .style(ButtonStyle::Filled)
                .key_hint("Enter")
                .on_click(cx.listener(|this, _, window, cx| this.go(true, window, cx))),
            );
        let page = div()
            .id("tour-scroll")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(
                v_flex()
                    .w_full()
                    .min_h(window.viewport_size().height - px(150.))
                    .items_center()
                    .justify_center()
                    .child(
                        v_flex()
                            .w_full()
                            .max_w(rems_from_px(720.))
                            .px_6()
                            .pt_4()
                            .pb_6()
                            .gap_6()
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap_4()
                                    .when(self.step == Step::Start || last, |this| {
                                        this.child(ui::logo(72, cx).flex_none())
                                    })
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .gap_1()
                                            .child(
                                                Label::new(title).size(LabelSize::Title).semibold(),
                                            )
                                            .child(Label::new(about).color(Color::Muted)),
                                    ),
                            )
                            .child(content),
                    ),
            )
            .into_any_element();
        ui::focus_scope(v_flex(), &self.focus)
            .key_context("Onboarding")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Confirm, window, cx| this.go(true, window, cx)))
            .on_action(cx.listener(|this, _: &Cancel, window, cx| this.go(false, window, cx)))
            .size_full()
            .items_center()
            .bg(colors.editor)
            .child(bar)
            .child(page.with_scroll("tour-bar-scroll", self.scroll.clone()))
            .child(footer)
    }
}

pub fn is_due() -> bool {
    let state = settings::state();
    let known = state["recents"]
        .as_array()
        .is_some_and(|all| !all.is_empty());
    state["onboarded"] != Value::Bool(true) && !known && !settings::settings_path().exists()
}
