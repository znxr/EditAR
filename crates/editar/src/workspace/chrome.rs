use super::*;
use crate::{
    agent::agents,
    copilot::{self, Copilot, State},
};

pub(super) fn copilot_menu(position: gpui::Point<Pixels>, window: &mut Window, cx: &mut App) {
    let shared = copilot::shared(cx);
    shared.update(cx, |copilot, cx| {
        if copilot::is_on(cx) {
            copilot.start(cx);
        }
        copilot.count(cx);
    });
    let mode = settings::text("ai_completion", cx);
    let downloaded = agents::is_downloaded(copilot::AGENT, cx);
    ui::deploy_context_menu(position, window, cx, move |menu, _, cx| {
        let copilot = shared.read(cx);
        let own = |change: fn(&mut Copilot, &mut Context<Copilot>)| {
            let shared = shared.clone();
            move |_: &mut Window, cx: &mut App| shared.update(cx, change)
        };
        let usage = copilot.usage();
        let counted = !usage.is_empty();
        let mut menu = menu.min_width(px(320.)).header(copilot::AGENT).item(
            ContextMenuItem::new(copilot.about())
                .icon(IconName::User)
                .disabled(true),
        );
        if counted {
            menu = menu.separator().header("Used this month");
        }
        for (label, used) in usage {
            menu =
                menu.item(ContextMenuItem::new(label).detail(used).on_click(|_, cx| {
                    crate::os::browse("https://github.com/settings/copilot", cx)
                }));
        }
        menu = menu.separator().header("Complete code with AI").item(
            ContextMenuItem::new("Last answer")
                .detail(copilot.last.clone())
                .disabled(true),
        );
        for choice in ["On", "When I ask", "Off"] {
            menu = menu.item(
                ContextMenuItem::new(choice)
                    .checked(mode == choice)
                    .on_click(move |_, cx| settings::set("ai_completion", choice.into(), cx)),
            );
        }
        menu = menu.separator();
        menu = match copilot.state {
            _ if !copilot.installed => menu.entry("Install", Some(IconName::Download), |_, cx| {
                agents::install(copilot::AGENT, cx)
            }),
            State::Ready(_) => {
                menu.entry("Sign out", Some(IconName::Logout), own(Copilot::sign_out))
            }
            State::SignedOut | State::Waiting(_) => {
                menu.entry("Sign in", Some(IconName::User), own(Copilot::sign_in))
            }
            State::Off => menu.entry("Connect", Some(IconName::Plug), own(Copilot::start)),
            State::Failed(_) => menu.entry(
                "Try again",
                Some(IconName::Refresh),
                own(|this, cx| {
                    this.stop(cx);
                    this.start(cx);
                }),
            ),
            State::Starting => menu,
        };
        if downloaded {
            menu = menu.item(
                ContextMenuItem::new("Remove…")
                    .icon(IconName::Trash)
                    .danger()
                    .on_click(|window, cx| agents::ask_remove(copilot::AGENT.into(), window, cx)),
            );
        }
        menu.entry("Settings", Some(IconName::Settings), |window, cx| {
            act(window, cx, |this, window, cx| {
                this.show_page(Section::Agent, 2, window, cx)
            })
        })
    });
}

impl Workspace {
    pub(super) fn render_runs(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let button = |id: &'static str,
                      icon: IconName,
                      color: Color,
                      wanted: Wanted,
                      key: &dyn gpui::Action| {
            let found = self.choices(wanted);
            let (_, first) = found.first()?;
            let name = if found.len() > 1 {
                format!("{} projects: choose one", found.len())
            } else {
                first.title()
            };
            let icon = if first.icon == IconName::Send {
                IconName::Send
            } else {
                icon
            };
            Some(
                IconButton::new(id, icon)
                    .icon_color(color)
                    .tooltip_with_action(name, key, cx)
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.start(wanted, window, cx)),
                    ),
            )
        };
        let run = button(
            "file-run",
            IconName::Play,
            Color::Success,
            Wanted::Run,
            &RunProject,
        );
        let build = button(
            "file-build",
            IconName::Hammer,
            Color::Info,
            Wanted::Build,
            &BuildProject,
        );
        let controls = crate::debug::view::controls(self.debugger.read(cx), "title-step", cx);
        let separator = div()
            .mx_1()
            .w(px(1.))
            .h(rems_from_px(16.))
            .bg(cx.theme().colors.border_variant);
        if !controls.is_empty() {
            return Some(
                h_flex()
                    .gap_0p5()
                    .children(controls)
                    .child(separator)
                    .into_any_element(),
            );
        }
        let debug = button(
            "file-debug",
            IconName::Bug,
            Color::Warning,
            Wanted::Debug,
            &DebugProject,
        );
        let mine: Vec<_> = self
            .runs
            .1
            .iter()
            .filter(|one| one.runs() || one.builds() || one.debug)
            .cloned()
            .collect();
        let places = self.project_runs.clone();
        let yours = self.assigned.clone();
        let total =
            yours.len() + mine.len() + places.iter().map(|(_, all)| all.len()).sum::<usize>();
        if total == 0 {
            return None;
        }
        let root = self.root.clone();
        let more = {
            IconButton::new("file-runs", IconName::ChevronDown)
                .icon_color(Color::IconMuted)
                .tooltip("Everything that can run here")
                .on_click(move |event, window, cx| {
                    let (yours, mine, places, root) =
                        (yours.clone(), mine.clone(), places.clone(), root.clone());
                    ui::deploy_context_menu(event.position(), window, cx, move |menu, _, _| {
                        let menu = if yours.is_empty() {
                            menu
                        } else {
                            actions::add_plainly(menu.header("Yours"), &yours)
                        };
                        let menu = if mine.is_empty() {
                            menu
                        } else {
                            actions::add_plainly(menu.header("This file"), &mine)
                        };
                        let menu = places.iter().fold(menu, |menu, (place, all)| {
                            let name = root
                                .as_deref()
                                .and_then(|root| place.strip_prefix(root).ok())
                                .filter(|rest| !rest.as_os_str().is_empty())
                                .map_or("Project".to_string(), |rest| {
                                    rest.to_string_lossy().into_owned()
                                });
                            actions::add_plainly(menu.header(name), all)
                        });
                        menu.entry(
                            "Change what Run does…",
                            Some(IconName::Settings),
                            |window, cx| window.dispatch_action(Box::new(ChangeRun), cx),
                        )
                    })
                })
        };
        Some(
            h_flex()
                .gap_0p5()
                .children(run)
                .child(more)
                .children(build)
                .children(debug)
                .child(separator)
                .into_any_element(),
        )
    }

    pub(super) fn project_menu(
        &self,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current: Vec<_> = self
            .folders
            .iter()
            .zip(self.labels())
            .map(|(folder, label)| {
                let status = &folder.git.read(cx).status;
                let changes = match status.entries.len() {
                    0 => String::new(),
                    1 => "  1 change".into(),
                    count => format!("  {count} changes"),
                };
                (
                    self.root.as_ref() == Some(&folder.root),
                    folder.root.to_path_buf(),
                    label,
                    format!("{}{changes}", status.branch),
                )
            })
            .collect();
        let (opened, many) = (!current.is_empty(), current.len() > 1);
        let theme = if many {
            current
                .iter()
                .find(|one| one.0)
                .map_or("this project", |one| &one.2)
                .to_string()
        } else {
            "this project".into()
        };
        let own = window.window_handle();
        let others: Vec<_> = cx
            .windows()
            .into_iter()
            .filter(|other| *other != own)
            .filter_map(|other| other.downcast::<Self>())
            .map(|other| {
                (
                    other,
                    other
                        .read(cx)
                        .map(|other| other.labels().join(" + "))
                        .unwrap_or_default(),
                )
            })
            .collect();
        let home = crate::os::home().to_string_lossy().into_owned();
        let recents: Vec<PathBuf> = settings::state()["recents"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|recent| recent.as_str().map(PathBuf::from))
            .filter(|path| {
                !self.has_root(path)
                    && path.is_dir()
                    && !others
                        .iter()
                        .any(|(other, _)| other.read(cx).is_ok_and(|other| other.has_root(path)))
            })
            .take(10)
            .collect();
        ui::deploy_context_menu(position, window, cx, move |menu, _, _| {
            let mut menu = menu.min_width(px(300.));
            if opened {
                menu = menu.header(if many {
                    "Projects in this window"
                } else {
                    "This window"
                });
                for (here, root, label, about) in current.clone() {
                    menu = menu.item(
                        ContextMenuItem::new(label)
                            .icon(IconName::FolderOpen)
                            .detail(about)
                            .checked(here)
                            .on_click(move |window, cx| {
                                let root = root.clone();
                                act(window, cx, move |this, window, cx| {
                                    this.turn_to(&root, window, cx)
                                })
                            }),
                    );
                }
                let known = recents.clone();
                menu = menu
                    .submenu(
                        "Add another project",
                        Some(IconName::FolderPlus),
                        move |menu, _, _| {
                            let menu = known.iter().take(6).fold(menu, |menu, path| {
                                let (name, path) = (
                                    path.file_name()
                                        .unwrap_or_default()
                                        .to_string_lossy()
                                        .into_owned(),
                                    path.clone(),
                                );
                                menu.entry(name, Some(IconName::Folder), move |window, cx| {
                                    let path = path.clone();
                                    act(window, cx, move |this, window, cx| {
                                        this.add_folder(path, window, cx)
                                    })
                                })
                            });
                            menu.separator().action(
                                "Choose a folder…",
                                Some(IconName::FolderPlus),
                                Box::new(AddFolder),
                            )
                        },
                    )
                    .separator();
            }
            if !others.is_empty() {
                menu = menu.header("Other windows");
                for (window, label) in &others {
                    let window = *window;
                    let label = if label.is_empty() {
                        "Without a project"
                    } else {
                        label
                    };
                    menu = menu.entry(
                        label.to_string(),
                        Some(IconName::ExternalLink),
                        move |_, cx| {
                            cx.defer(move |cx| {
                                drop(window.update(cx, |_, window, _| window.activate_window()))
                            })
                        },
                    );
                }
                menu = menu.separator();
            }
            if !recents.is_empty() {
                menu = menu.header("Recent projects");
            }
            for path in recents {
                let name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                let parent = path
                    .parent()
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replacen(&home, "~", 1);
                menu = menu.item(
                    ContextMenuItem::new(name)
                        .icon(IconName::Folder)
                        .detail(parent)
                        .on_click(move |window, cx| {
                            let path = path.clone();
                            act(window, cx, move |this, window, cx| {
                                this.enter(path, window, cx)
                            })
                        }),
                );
            }
            menu = menu.separator();
            if opened {
                menu = menu.action(
                    format!("Theme for {theme}…"),
                    Some(IconName::Palette),
                    Box::new(SelectProjectTheme),
                );
            }
            let mut menu = menu
                .action(
                    "Open folder…",
                    Some(IconName::FolderOpen),
                    Box::new(OpenFolder),
                )
                .action(
                    "Open a recent file…",
                    Some(IconName::FileText),
                    Box::new(OpenRecentFile),
                )
                .action(
                    "Search recent projects…",
                    Some(IconName::Search),
                    Box::new(OpenRecent),
                )
                .entry("New window", Some(IconName::ExternalLink), |_, cx| {
                    cx.defer(|cx| crate::open_window(None, cx))
                });
            if opened {
                menu = menu.separator();
                menu = if many {
                    let current = current.clone();
                    menu.submenu("Close project", Some(IconName::Close), move |menu, _, _| {
                        let menu = current.iter().fold(menu, |menu, (_, root, label, _)| {
                            let root = root.clone();
                            menu.entry(
                                format!("Close {label}"),
                                Some(IconName::Folder),
                                move |window, cx| {
                                    let root = root.clone();
                                    act(window, cx, move |this, window, cx| {
                                        this.remove_folder(root, window, cx)
                                    })
                                },
                            )
                        });
                        menu.separator().entry(
                            every(current.len()),
                            Some(IconName::Close),
                            |window, cx| {
                                act(window, cx, |this, window, cx| this.switch(None, window, cx))
                            },
                        )
                    })
                } else {
                    menu.action(
                        "Close project",
                        Some(IconName::Close),
                        Box::new(CloseProject),
                    )
                };
            }
            if !others.is_empty() {
                menu = menu.action("Close the other windows", None, Box::new(CloseOtherWindows));
            }
            menu
        });
    }

    pub(super) fn render_title_bar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors;
        let caption = CaptionButtons::for_window(window);
        let labels = self.labels();
        let here = self.here();
        let short = |text: &str| {
            if text.chars().count() > 30 {
                format!("{}…", text.chars().take(29).collect::<String>())
            } else {
                text.to_string()
            }
        };
        let name = labels
            .get(here)
            .map_or("Open a project".to_string(), |name| short(name));
        let more = (labels.len() > 1).then(|| {
            Label::new(format!("(+{})", labels.len() - 1))
                .size(LabelSize::Small)
                .color(Color::Accent)
        });
        let every = labels.join("\n");
        let client = matches!(window.window_decorations(), Decorations::Client { .. });
        let lights = cfg!(target_os = "macos") && !window.is_fullscreen();
        h_flex()
            .id("title-bar")
            .relative()
            .flex_none()
            .h(ui::density_rems(40., 31., cx))
            .w_full()
            .pl(if lights { px(80.) } else { px(12.) })
            .when(caption.is_none(), |this| this.pr(px(8.)))
            .gap_3()
            .bg(ui::chrome_background(cx))
            .border_b_1()
            .border_color(colors.border_variant)
            .when(cfg!(windows), |this| {
                let inset = if window.is_maximized() {
                    px(0.)
                } else {
                    px(5.)
                };
                this.child(
                    div()
                        .id("title-drag")
                        .absolute()
                        .top(inset)
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .window_control_area(gpui::WindowControlArea::Drag),
                )
            })
            .when(cfg!(target_os = "macos"), |this| {
                this.on_click(|event, window, _| {
                    if event.click_count() == 2 {
                        window.titlebar_double_click();
                    }
                })
            })
            .when(client && cfg!(target_os = "linux"), |this| {
                this.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, _| this.moving = true),
                )
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _, _, _| this.moving = false),
                )
                .on_mouse_move(cx.listener(|this, _, window, _| {
                    if std::mem::take(&mut this.moving) {
                        window.start_window_move();
                    }
                }))
                .on_click(|event, window, _| {
                    if event.click_count() == 2 {
                        window.zoom_window();
                    }
                })
            })
            .child(
                h_flex()
                    .flex_1()
                    .gap_2()
                    .when(lights, |this| {
                        this.child(
                            div()
                                .flex_none()
                                .mr_1()
                                .w(px(1.))
                                .h(rems_from_px(16.))
                                .bg(colors.border_variant),
                        )
                    })
                    .child(ui::logo(22, cx).flex_none()),
            )
            .child(
                h_flex()
                    .id("title-project")
                    .occlude()
                    .relative()
                    .flex_none()
                    .h(ButtonSize::Default.height())
                    .px_2()
                    .gap_1p5()
                    .rounded_md()
                    .bg(colors.accent.opacity(0.12))
                    .border_1()
                    .border_color(colors.accent.opacity(0.28))
                    .cursor_pointer()
                    .hover(|style| style.bg(colors.accent.opacity(0.2)))
                    .child(
                        Icon::new(if self.root.is_some() {
                            IconName::Folder
                        } else {
                            IconName::FolderOpen
                        })
                        .size(IconSize::Small)
                        .color(Color::Accent),
                    )
                    .child(
                        div()
                            .flex_none()
                            .child(Label::new(name).size(LabelSize::Small).medium()),
                    )
                    .children(more)
                    .when(labels.len() > 1, |this| this.tooltip(Tooltip::text(every)))
                    .child(
                        Icon::new(IconName::ChevronDown)
                            .size(IconSize::XSmall)
                            .color(Color::Muted),
                    )
                    .child({
                        let chip = self.chip.clone();
                        canvas(move |bounds, _, _| chip.set(bounds), |_, _, _, _| {})
                            .absolute()
                            .inset_0()
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, window, cx| {
                        let chip = this.chip.get();
                        this.project_menu(
                            gpui::point(chip.left(), chip.bottom() + px(4.)),
                            window,
                            cx,
                        )
                    })),
            )
            .child(
                h_flex()
                    .id("title-search")
                    .occlude()
                    .w(rems_from_px(420.))
                    .min_w(rems_from_px(160.))
                    .flex_shrink()
                    .h(ButtonSize::Default.height())
                    .px_2p5()
                    .gap_2()
                    .rounded_md()
                    .bg(colors.input)
                    .border_1()
                    .border_color(colors.border_variant)
                    .cursor_pointer()
                    .hover(|style| style.border_color(colors.border))
                    .child(
                        Icon::new(IconName::Search)
                            .size(IconSize::Small)
                            .color(Color::Placeholder),
                    )
                    .child(
                        div().flex_1().min_w_0().overflow_hidden().child(
                            Label::new("Go to a file or command…")
                                .size(LabelSize::Small)
                                .color(Color::Placeholder)
                                .truncate(),
                        ),
                    )
                    .children(ui::action_key(&OpenFiles, cx).map(Kbd::new))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, window, cx| window.dispatch_action(OpenFiles.boxed_clone(), cx)),
            )
            .child(
                h_flex().flex_1().justify_end().child(
                    h_flex()
                        .id("title-toggles")
                        .occlude()
                        .gap_0p5()
                        .children(self.render_update(cx))
                        .children(self.render_pilot(cx))
                        .children(self.render_runs(cx))
                        .child(
                            IconButton::new("toggle-terminal", IconName::Terminal)
                                .selected(self.bottom && self.dock == Dock::Terminal)
                                .tooltip_with_action("Terminal", &ToggleTerminal, cx)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if this.bottom && this.dock == Dock::Terminal {
                                        this.hide_terminal(window, cx)
                                    } else {
                                        this.show_terminal(window, cx)
                                    }
                                })),
                        )
                        .when(settings::flag("ai", cx), |this| {
                            this.child(
                                IconButton::new("toggle-agent", IconName::Sparkles)
                                    .selected(self.right)
                                    .icon_color(Color::Default)
                                    .tooltip_with_action("Agent", &ToggleAgent, cx)
                                    .on_click(|_, window, cx| {
                                        window.dispatch_action(ToggleAgent.boxed_clone(), cx)
                                    }),
                            )
                        }),
                ),
            )
            .children(caption)
            .into_any_element()
    }

    pub(super) fn render_activity_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        let flipped = settings::text("sidebar_side", cx) == "Right";
        let repositories: HashMap<_, _> = self
            .folders
            .iter()
            .map(|folder| folder.git.read(cx))
            .map(|git| (git.root.clone(), git.status.entries.len()))
            .collect();
        let changes = repositories.values().sum();
        let entry = |id: &'static str,
                     icon: IconName,
                     title: &'static str,
                     action: &dyn Action,
                     active: bool,
                     badge: usize| {
            let dispatch = action.boxed_clone();
            div()
                .relative()
                .w_full()
                .flex()
                .justify_center()
                .when(active, |this| {
                    this.child(
                        div()
                            .absolute()
                            .map(|this| {
                                if flipped {
                                    this.right_0()
                                } else {
                                    this.left_0()
                                }
                            })
                            .top(px(8.))
                            .bottom(px(8.))
                            .w(px(2.))
                            .rounded_sm()
                            .bg(colors.accent),
                    )
                })
                .child(
                    IconButton::new(id, icon)
                        .size(ButtonSize::Large)
                        .icon_size(IconSize::Medium)
                        .icon_color(if active {
                            Color::Default
                        } else {
                            Color::IconMuted
                        })
                        .tooltip_with_action(title, action, cx)
                        .on_click(move |_, window, cx| {
                            window.dispatch_action(dispatch.boxed_clone(), cx)
                        }),
                )
                .when(badge > 0, |this| {
                    this.child(
                        div()
                            .absolute()
                            .top(ui::fit(2., -3.))
                            .right(ui::fit(6., 0.))
                            .child(CountBadge::new(badge)),
                    )
                })
        };
        let on = |panel: Panel| self.left && self.panel == panel;
        v_flex()
            .flex_none()
            .w(activity_width())
            .h_full()
            .py(ui::fit(8., 5.))
            .gap(ui::fit(4., 2.))
            .items_center()
            .bg(ui::chrome_background(cx))
            .map(|this| {
                if flipped {
                    this.border_l_1()
                } else {
                    this.border_r_1()
                }
            })
            .border_color(colors.border_variant)
            .context_menu(layout_menu)
            .child(entry(
                "activity-explorer",
                IconName::Folder,
                "Explorer",
                &ShowExplorer,
                on(Panel::Explorer),
                0,
            ))
            .child(entry(
                "activity-search",
                IconName::Search,
                "Search in files",
                &ShowSearch,
                on(Panel::Search),
                0,
            ))
            .child(entry(
                "activity-git",
                IconName::GitBranch,
                "Source control",
                &ShowGit,
                on(Panel::Git),
                changes,
            ))
            .child(entry(
                "activity-compare",
                IconName::GitCompare,
                "Compare with a branch",
                &ShowCompare,
                on(Panel::Compare),
                0,
            ))
            .when(self.git.read(cx).on_github() || on(Panel::Pulls), |this| {
                this.child(entry(
                    "activity-pulls",
                    IconName::GitPullRequest,
                    "Pull requests",
                    &ShowPulls,
                    on(Panel::Pulls),
                    0,
                ))
            })
            .child(entry(
                "activity-tickets",
                IconName::Ticket,
                "Tickets",
                &ShowTickets,
                on(Panel::Tickets),
                0,
            ))
            .when(settings::flag("api_client", cx), |this| {
                this.child(entry(
                    "activity-api",
                    IconName::Send,
                    "API client",
                    &ShowApi,
                    on(Panel::Api),
                    0,
                ))
            })
            .when(docker::enabled(cx), |this| {
                this.child(entry(
                    "activity-docker",
                    IconName::Layers,
                    "Docker",
                    &ShowDocker,
                    on(Panel::Docker),
                    0,
                ))
            })
            .child(div().flex_1())
            .child(entry(
                "activity-graph",
                IconName::Workflow,
                "Git graph",
                &OpenGraph,
                false,
                0,
            ))
            .child(entry(
                "activity-settings",
                IconName::Settings,
                "Settings",
                &OpenSettings,
                false,
                0,
            ))
            .into_any_element()
    }

    pub(super) fn server_menu(
        &self,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let lang = self
            .active_editor()
            .map(|editor| editor.read(cx).buffer.lang);
        let services = self
            .lsp
            .as_ref()
            .map(|lsp| lsp.read(cx).services(lang, cx))
            .unwrap_or_default();
        let title = lang
            .filter(|lang| lang.id != "plaintext")
            .map_or("This file".to_string(), |lang| lang.name.into());
        ui::deploy_context_menu(position, window, cx, move |menu, _, _| {
            let (here, others): (Vec<_>, Vec<_>) = services.into_iter().partition(|one| one.here);
            let add = |menu: ContextMenu, one: crate::language::lsp::Service| {
                let icon = if one.busy {
                    IconName::Loader
                } else if one.detail == "Stopped" || one.detail == "Not installed" {
                    IconName::AlertTriangle
                } else {
                    IconName::Zap
                };
                let item = ContextMenuItem::new(one.name).icon(icon).detail(one.detail);
                menu.item(item.on_click(|window, cx| {
                    act(window, cx, |this, window, cx| {
                        this.show_settings(Section::Servers, window, cx)
                    })
                }))
            };
            let mut menu = menu.min_width(px(340.)).header(title);
            if here.is_empty() {
                menu = menu
                    .item(ContextMenuItem::new("Nothing is running for this file").disabled(true));
            }
            menu = here.into_iter().fold(menu, add);
            if !others.is_empty() {
                menu = others
                    .into_iter()
                    .fold(menu.separator().header("Other languages"), add);
            }
            menu.separator()
                .action(
                    "Restart all",
                    Some(IconName::Refresh),
                    Box::new(RestartServers),
                )
                .action("Stop all", Some(IconName::Stop), Box::new(StopServers))
                .action(
                    "Install more",
                    Some(IconName::Download),
                    Box::new(OpenStore),
                )
                .entry("Settings", Some(IconName::Settings), |window, cx| {
                    act(window, cx, |this, window, cx| {
                        this.show_settings(Section::Servers, window, cx)
                    })
                })
        });
    }

    pub(super) fn render_status_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        let item = |id: &'static str, action: Option<Box<dyn Action>>| {
            h_flex()
                .id(id)
                .h_full()
                .px_2()
                .gap_1p5()
                .when_some(action, |this, action| {
                    this.cursor_pointer()
                        .hover(|style| style.bg(colors.element_hover))
                        .on_click(move |_, window, cx| {
                            window.dispatch_action(action.boxed_clone(), cx)
                        })
                })
        };
        let small =
            |text: String, color: Color| Label::new(text).size(LabelSize::XSmall).color(color);
        let flipped = settings::text("sidebar_side", cx) == "Right";
        let (shown, hint) = (self.left, ui::action_key(&ToggleSidebar, cx));
        let toggle = || {
            item("toggle-sidebar", Some(Box::new(ToggleSidebar)))
                .child(
                    Icon::new(if flipped {
                        IconName::PanelRight
                    } else {
                        IconName::PanelLeft
                    })
                    .size(IconSize::Small)
                    .color(if shown { Color::Accent } else { Color::Muted }),
                )
                .tooltip(Tooltip::text(format!(
                    "{} the sidebar{}",
                    if shown { "Hide" } else { "Show" },
                    hint.as_ref()
                        .map(|key| format!("  {key}"))
                        .unwrap_or_default()
                )))
                .context_menu(layout_menu)
        };
        let copilot = copilot::shared(cx);
        let git = self.git.read(cx);
        let status = &git.status;
        let lsp = self.lsp.as_ref().map(|lsp| lsp.read(cx));
        let (errors, warnings) = self
            .folders
            .iter()
            .map(|folder| folder.lsp.read(cx))
            .fold((0, 0), |sum, lsp| {
                (sum.0 + lsp.count(1), sum.1 + lsp.count(2))
            });
        let editor = self.active_editor();
        let editor = editor.as_ref().map(|editor| editor.read(cx));
        let servers = lsp.map(|lsp| lsp.running()).unwrap_or_default();
        let missing = lsp.zip(editor).and_then(|(lsp, editor)| {
            editor.path.as_ref()?;
            lsp.missing(editor.buffer.lang)
                .filter(|_| lsp.installing.is_none())
        });
        let installing = lsp.and_then(|lsp| lsp.installing.clone());
        let progress = lsp.map(|lsp| lsp.progress()).unwrap_or_default();
        let failed = lsp
            .zip(editor)
            .map(|(lsp, editor)| lsp.failures(editor.buffer.lang.id))
            .unwrap_or_default();
        let busy = progress
            .iter()
            .max_by_key(|one| (one.percent.is_some(), !one.message.is_empty()))
            .cloned();
        let copilot = copilot.read(cx);
        let completes = copilot::is_on(cx);
        let copilot_item =
            (settings::flag("ai", cx) && (completes || copilot.installed)).then(|| {
                let color = match copilot.state {
                    _ if !completes => Color::Placeholder,
                    _ if !copilot.installed => Color::Warning,
                    State::Ready(_) => Color::Success,
                    State::Off | State::Starting => Color::Muted,
                    _ => Color::Warning,
                };
                item("status-copilot", None)
                    .cursor_pointer()
                    .hover(|style| style.bg(colors.element_hover))
                    .on_click(|event, window, cx| copilot_menu(event.position(), window, cx))
                    .child(
                        Icon::new(IconName::Copilot)
                            .size(IconSize::XSmall)
                            .color(color),
                    )
                    .tooltip(Tooltip::text(format!(
                        "GitHub Copilot: {}",
                        if completes {
                            copilot.about()
                        } else {
                            "off".into()
                        }
                    )))
            });
        h_flex()
            .flex_none()
            .h(ui::status_bar_height(cx))
            .w_full()
            .px_1()
            .justify_between()
            .bg(ui::chrome_background(cx))
            .border_t_1()
            .border_color(colors.border_variant)
            .child(
                h_flex()
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .overflow_hidden()
                    .when(!flipped, |this| this.child(toggle()))
                    .when_some(self.far(), |this, far| {
                        let color = if far.issue.is_some() {
                            Color::Danger
                        } else {
                            Color::Success
                        };
                        this.child(
                            item("status-remote", None)
                                .child(
                                    Icon::new(IconName::Server)
                                        .size(IconSize::XSmall)
                                        .color(color),
                                )
                                .child(small(far.label.clone(), Color::Muted)),
                        )
                    })
                    .when(!self.untrusted().is_empty(), |this| {
                        this.child(
                            item("status-trust", Some(Box::new(TrustProject)))
                                .child(
                                    Icon::new(IconName::Shield)
                                        .size(IconSize::XSmall)
                                        .color(Color::Warning),
                                )
                                .child(small("Trust this project".into(), Color::Warning)),
                        )
                    })
                    .when(git.root.is_some(), |this| {
                        let mut text = status.branch.clone();
                        if status.ahead + status.behind > 0 {
                            text.push_str(&format!("  {}↑ {}↓", status.ahead, status.behind));
                        }
                        this.child(
                            item("status-branch", Some(Box::new(SwitchBranch)))
                                .child(
                                    Icon::new(IconName::GitBranch)
                                        .size(IconSize::XSmall)
                                        .color(Color::Accent),
                                )
                                .child(small(text, Color::Default)),
                        )
                    })
                    .children(git.busy.clone().map(|_| {
                        item("status-busy", None)
                            .child(Spinner::new().id("git-busy").size(IconSize::XSmall))
                            .child(small("Running Git…".into(), Color::Muted))
                    }))
                    .child(
                        item("status-problems", Some(Box::new(ShowProblems)))
                            .child(Icon::new(IconName::XCircle).size(IconSize::XSmall).color(
                                if errors > 0 {
                                    Color::Danger
                                } else {
                                    Color::Muted
                                },
                            ))
                            .child(small(errors.to_string(), Color::Muted))
                            .child(
                                Icon::new(IconName::AlertTriangle)
                                    .size(IconSize::XSmall)
                                    .color(if warnings > 0 {
                                        Color::Warning
                                    } else {
                                        Color::Muted
                                    }),
                            )
                            .child(small(warnings.to_string(), Color::Muted)),
                    )
                    .children(installing.map(|name| {
                        item("status-installing", None)
                            .child(Spinner::new().id("lsp-installing").size(IconSize::XSmall))
                            .child(small(format!("Installing {name}…"), Color::Muted))
                    }))
                    .children(busy.map(|one| {
                        let more = if progress.len() > 1 {
                            format!(" +{}", progress.len() - 1)
                        } else {
                            String::new()
                        };
                        let text = if one.message.is_empty() {
                            one.title.clone()
                        } else {
                            format!("{} · {}", one.title, one.message)
                        };
                        let whole: Vec<_> = progress
                            .iter()
                            .map(|one| {
                                format!(
                                    "{}: {} {} {}",
                                    one.server,
                                    one.title,
                                    one.message,
                                    one.percent
                                        .map(|percent| format!("{percent}%"))
                                        .unwrap_or_default()
                                )
                                .trim()
                                .to_string()
                            })
                            .collect();
                        item("status-progress", None)
                            .min_w_0()
                            .cursor_pointer()
                            .hover(|style| style.bg(colors.element_hover))
                            .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                                this.server_menu(event.position(), window, cx)
                            }))
                            .tooltip(Tooltip::text(whole.join("\n")))
                            .child(Spinner::new().id("lsp-progress").size(IconSize::XSmall))
                            .child(small(one.server.to_string(), Color::Default))
                            .child(
                                div()
                                    .min_w_0()
                                    .max_w(rems_from_px(360.))
                                    .child(small(text, Color::Muted).truncate()),
                            )
                            .children(one.percent.map(|percent| {
                                h_flex()
                                    .flex_none()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .w(rems_from_px(90.))
                                            .child(ui::ProgressBar::new(percent as f32 / 100.)),
                                    )
                                    .child(small(format!("{percent}%"), Color::Muted))
                            }))
                            .when(!more.is_empty(), |this| {
                                this.child(small(more, Color::Placeholder))
                            })
                    }))
                    .children((!failed.is_empty()).then(|| {
                        item("status-failed", None)
                            .cursor_pointer()
                            .hover(|style| style.bg(colors.element_hover))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.show_settings(Section::Servers, window, cx)
                            }))
                            .tooltip(Tooltip::text("See why and install it again"))
                            .child(
                                Icon::new(IconName::AlertTriangle)
                                    .size(IconSize::XSmall)
                                    .color(Color::Danger),
                            )
                            .child(small(
                                format!("{} stopped", failed.join(", ")),
                                Color::Danger,
                            ))
                    }))
                    .children(missing.map(|def| {
                        item("status-missing", Some(Box::new(InstallServer)))
                            .child(
                                Icon::new(IconName::Download)
                                    .size(IconSize::XSmall)
                                    .color(Color::Warning),
                            )
                            .child(small(format!("Install {}", def.name), Color::Warning))
                    })),
            )
            .child(
                h_flex()
                    .h_full()
                    .flex_none()
                    .when(settings::zoom(cx) != 0, |this| {
                        let base = settings::font_size("ui_font_size", cx);
                        let percent = ((base + settings::zoom(cx) as f64) / base * 100.).round();
                        this.child(
                            item("status-zoom", Some(Box::new(ZoomReset)))
                                .child(
                                    Icon::new(IconName::Search)
                                        .size(IconSize::XSmall)
                                        .color(Color::Accent),
                                )
                                .child(small(format!("{percent}%"), Color::Accent))
                                .child(
                                    Icon::new(IconName::RotateCcw)
                                        .size(IconSize::XSmall)
                                        .color(Color::Accent),
                                )
                                .tooltip(Tooltip::with_key(
                                    "Reset zoom",
                                    ui::action_key(&ZoomReset, cx),
                                )),
                        )
                    })
                    .children(self.frame_text(cx).map(|text| {
                        item("status-frames", None).child(small(text, Color::Accent).mono())
                    }))
                    .children(editor.map(|editor| {
                        let (line, column) = editor.position();
                        let vim = editor.vim.as_ref().map(|vim| {
                            let (name, color) = match vim.mode {
                                vim::Mode::Normal => ("NORMAL", Color::Accent),
                                vim::Mode::Insert => ("INSERT", Color::Success),
                                vim::Mode::Replace => ("REPLACE", Color::Danger),
                                vim::Mode::Visual => ("VISUAL", Color::Warning),
                                vim::Mode::Lines => ("V-LINE", Color::Warning),
                                vim::Mode::Block => ("V-BLOCK", Color::Warning),
                            };
                            let typed = if vim.is_pending() {
                                vim.typed()
                            } else {
                                vim::view::pending(cx)
                            };
                            h_flex()
                                .h_full()
                                .children(vim.recording.map(|(name, _)| {
                                    item("status-recording", None)
                                        .child(small(format!("● Recording @{name}"), Color::Danger))
                                }))
                                .when(!typed.is_empty(), |this| {
                                    this.child(
                                        item("status-typed", None)
                                            .child(small(typed, Color::Default).mono()),
                                    )
                                })
                                .child(
                                    item("status-vim", None)
                                        .cursor_pointer()
                                        .hover(|style| style.bg(colors.element_hover))
                                        .tooltip(Tooltip::text("Vim mode"))
                                        .on_click(|event, window, cx| {
                                            ui::deploy_context_menu(
                                                event.position(),
                                                window,
                                                cx,
                                                |menu, _, _| {
                                                    menu.action(
                                                        "Every key and command",
                                                        Some(IconName::HelpCircle),
                                                        Box::new(VimHelp),
                                                    )
                                                    .entry(
                                                        "Vim settings",
                                                        Some(IconName::Settings),
                                                        |window, cx| {
                                                            act(
                                                                window,
                                                                cx,
                                                                |workspace, window, cx| {
                                                                    workspace.show_settings(
                                                                        Section::Vim,
                                                                        window,
                                                                        cx,
                                                                    )
                                                                },
                                                            )
                                                        },
                                                    )
                                                    .separator()
                                                    .action(
                                                        "Turn Vim mode off",
                                                        Some(IconName::Power),
                                                        Box::new(ToggleVim),
                                                    )
                                                },
                                            );
                                        })
                                        .child(small(name.into(), color).semibold()),
                                )
                        });
                        let count = editor.buffer.selections.len();
                        let text = if count > 1 {
                            format!("{count} cursors")
                        } else {
                            format!("Ln {line}, Col {column}")
                        };
                        let indent = match editor.buffer.indent.as_str() {
                            "\t" => "Tabs".to_string(),
                            spaces => format!("Spaces: {}", spaces.len()),
                        };
                        h_flex()
                            .h_full()
                            .children(vim)
                            .child(
                                item("status-cursor", Some(Box::new(GoToLine)))
                                    .child(small(text, Color::Muted)),
                            )
                            .child(item("status-indent", None).child(small(indent, Color::Muted)))
                            .child(
                                item("status-encoding", None)
                                    .child(small("UTF-8".into(), Color::Muted)),
                            )
                            .child(
                                item("status-language", Some(Box::new(SelectLanguage)))
                                    .child(small(editor.buffer.lang.name.into(), Color::Muted)),
                            )
                    }))
                    .children(copilot_item)
                    .when(
                        !servers.is_empty()
                            || editor.is_some_and(|editor| {
                                !crate::language::tools::chosen(
                                    self.root.as_deref(),
                                    editor.buffer.lang.id,
                                    cx,
                                )
                                .is_empty()
                            }),
                        |this| {
                            let ready = servers.iter().all(|(_, ready)| *ready);
                            this.child(
                                item("status-servers", None)
                                    .cursor_pointer()
                                    .hover(|style| style.bg(colors.element_hover))
                                    .on_click(cx.listener(
                                        |this, event: &ClickEvent, window, cx| {
                                            this.server_menu(event.position(), window, cx)
                                        },
                                    ))
                                    .child(Icon::new(IconName::Zap).size(IconSize::XSmall).color(
                                        if servers.is_empty() {
                                            Color::Muted
                                        } else if ready {
                                            Color::Success
                                        } else {
                                            Color::Warning
                                        },
                                    ))
                                    .tooltip(Tooltip::text("Language servers and tools")),
                            )
                        },
                    )
                    .when(flipped, |this| this.child(toggle())),
            )
            .into_any_element()
    }

    pub(super) fn frame_text(&self, cx: &App) -> Option<String> {
        let span = self
            .frames
            .back()?
            .duration_since(*self.frames.front()?)
            .as_secs_f32();
        (settings::flag("frame_meter", cx) && span > 0.)
            .then(|| format!("{:.0} fps", (self.frames.len() - 1) as f32 / span))
    }

    pub(super) fn render_toasts(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        (!self.toasts.is_empty()).then(|| {
            v_flex()
                .absolute()
                .right_3()
                .bottom(ui::status_bar_height(cx) + rems_from_px(12.))
                .gap_2()
                .items_end()
                .children(self.toasts.iter().map(|toast| {
                    let id = toast.id;
                    let (icon, color) = if toast.error {
                        (IconName::AlertCircle, Color::Danger)
                    } else {
                        (IconName::CheckCircle, Color::Success)
                    };
                    h_flex()
                        .id(("toast", id))
                        .elevation_1(cx)
                        .max_w(rems_from_px(440.))
                        .items_start()
                        .px_3()
                        .py_2()
                        .gap_2()
                        .occlude()
                        .cursor_pointer()
                        .child(
                            div()
                                .pt_0p5()
                                .child(Icon::new(icon).size(IconSize::Small).color(color)),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .text_size(LabelSize::Small.px())
                                .line_clamp(6)
                                .child(toast.text.clone()),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toasts.retain(|toast| toast.id != id);
                            cx.notify();
                        }))
                }))
                .into_any_element()
        })
    }
}
