use super::*;

impl Workspace {
    pub(super) fn render_middle(&self, cx: &mut Context<Self>) -> AnyElement {
        if !self.bottom {
            return self.render_panes(cx);
        }
        let beside = settings::text("terminal_side", cx) == "Right";
        let key = if beside {
            "terminal_width"
        } else {
            "terminal_height"
        };
        let size = px(settings::get(key, cx).as_f64().unwrap_or(300.) as f32);
        let zoomed = self.dock == Dock::Terminal && self.terminals.read(cx).zoomed;
        let view = match self.dock {
            Dock::Problems => gpui::AnyView::from(self.problems.clone()),
            Dock::Debug => self.debugger.clone().into(),
            Dock::Tests => self.tests.clone().into(),
            Dock::Terminal => self.terminals.clone().into(),
        };
        let view = view.cached(StyleRefinement::default().size_full());
        let dock = div().overflow_hidden().child(view);
        let dock = match (zoomed, beside) {
            (true, _) => dock.flex_1().min_w_0().min_h_0().size_full(),
            (_, true) => dock.flex_none().h_full().w(size),
            _ => dock.flex_none().w_full().h(size),
        };
        let handle = if beside {
            ResizeHandle::vertical("terminal-dock")
        } else {
            ResizeHandle::horizontal("terminal-dock")
        };
        div()
            .flex()
            .when(!beside, |this| this.flex_col())
            .flex_1()
            .min_w_0()
            .h_full()
            .on_drag_move(
                cx.listener(move |_, event: &DragMoveEvent<DraggedResize>, _, cx| {
                    if event.drag(cx).id.as_ref() == "terminal-dock" {
                        let (position, bounds) = (event.event.position, event.bounds);
                        let wanted = if beside {
                            (bounds.right() - position.x)
                                .clamp(px(240.), bounds.size.width - px(240.))
                        } else {
                            (bounds.bottom() - position.y)
                                .clamp(px(100.), bounds.size.height - px(120.))
                        };
                        settings::hold(key, json!(f32::from(wanted).round()), cx);
                    }
                }),
            )
            .when(!zoomed, |this| {
                this.child(
                    div()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .when(!beside, |this| this.w_full())
                        .when(beside, |this| this.h_full())
                        .child(self.render_panes(cx)),
                )
                .child(handle.on_reset(move |_, cx| settings::set(key, settings::default(key), cx)))
            })
            .child(dock)
            .into_any_element()
    }

    pub(super) fn render_center(&self, pane: panes::Shown, cx: &mut Context<Self>) -> AnyElement {
        let Some(item) = pane.items.get(pane.active) else {
            return self.render_welcome(cx);
        };
        let full = StyleRefinement::default().size_full();
        let body = match item {
            Item::Editor(view) => gpui::AnyView::from(view.clone()).into_any_element(),
            Item::Diff(view) => gpui::AnyView::from(view.clone())
                .cached(full)
                .into_any_element(),
            Item::Pull(view) => gpui::AnyView::from(view.clone())
                .cached(full)
                .into_any_element(),
            Item::Ticket(view) => gpui::AnyView::from(view.clone())
                .cached(full)
                .into_any_element(),
            Item::NewTicket(view) => gpui::AnyView::from(view.clone())
                .cached(full)
                .into_any_element(),
            Item::Graph(view) => gpui::AnyView::from(view.clone())
                .cached(full)
                .into_any_element(),
            Item::Settings(view) => view.clone().into_any_element(),
            Item::Log(view) => gpui::AnyView::from(view.clone())
                .cached(full)
                .into_any_element(),
            Item::Api(view) => view.clone().into_any_element(),
            Item::Toolbox(view) => view.clone().into_any_element(),
            Item::Report(view) => view.clone().into_any_element(),
            Item::Hunt(view) => view.clone().into_any_element(),
            Item::Film(view) => view.clone().into_any_element(),
            Item::Themes(view) => view.clone().into_any_element(),
            Item::Icons(view) => view.clone().into_any_element(),
            Item::Agents(view) => view.clone().into_any_element(),
            Item::Store(view) => view.clone().into_any_element(),
            Item::Import(view) => view.clone().into_any_element(),
            Item::Image(view) => view.clone().into_any_element(),
        };
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .on_drop(
                cx.listener(|this, paths: &gpui::ExternalPaths, window, cx| {
                    for path in paths.paths() {
                        if path.is_dir() {
                            this.add_folder(path.clone(), window, cx)
                        } else {
                            this.open(path.clone(), None, window, cx)
                        }
                    }
                }),
            )
            .when(self.calm.is_none(), |this| {
                this.child(self.render_tab_bar(pane, cx))
                    .children(self.render_breadcrumbs(item, cx))
            })
            .child(match item {
                Item::Editor(_) if self.calm.is_some() => h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .pt_8()
                    .items_start()
                    .justify_center()
                    .bg(cx.theme().colors.editor)
                    .child(
                        div()
                            .h_full()
                            .w_full()
                            .max_w(rems_from_px(1000.))
                            .child(body),
                    ),
                _ => div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(body)
                    .when(cx.has_active_drag(), |this| {
                        this.child(self.render_drop_zones(pane.at, cx))
                    }),
            })
            .into_any_element()
    }

    pub(super) fn render_breadcrumbs(
        &self,
        item: &Item,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let path = item
            .path(cx)
            .filter(|_| settings::flag("breadcrumbs", cx))?;
        let colors = cx.theme().colors;
        let root = self.folder_of(&path).unwrap_or(Path::new("/").into());
        let root = if self.folders.len() > 1 {
            root.parent().unwrap_or(&root)
        } else {
            &root
        };
        let name = |path: &Path| {
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        };
        let mut folders: Vec<PathBuf> = path
            .ancestors()
            .skip(1)
            .take_while(|folder| *folder != root)
            .filter(|folder| folder.file_name().is_some())
            .map(Path::to_path_buf)
            .collect();
        folders.reverse();
        let crumb = |ix: usize, icon: Option<(IconName, Color)>, label: String, strong: bool| {
            h_flex()
                .id(("crumb", ix))
                .flex_none()
                .h(ui::fit(20., 18.))
                .px_1()
                .gap_1()
                .rounded_sm()
                .cursor_pointer()
                .hover(|style| style.bg(colors.element_hover))
                .children(
                    icon.map(|(icon, color)| Icon::new(icon).size(IconSize::XSmall).color(color)),
                )
                .child(Label::new(label).size(LabelSize::Small).color(if strong {
                    Color::Default
                } else {
                    Color::Muted
                }))
        };
        let mut crumbs: Vec<AnyElement> = Vec::new();
        for folder in folders {
            let parent = folder.parent().unwrap_or(root).to_path_buf();
            crumbs.push(
                crumb(crumbs.len(), None, name(&folder), false)
                    .on_click(move |event, window, cx| {
                        let parent = parent.clone();
                        ui::deploy_context_menu(event.position(), window, cx, move |menu, _, _| {
                            folder_menu(menu, &parent)
                        })
                    })
                    .into_any_element(),
            );
        }
        let editor = match item {
            Item::Editor(editor) if !editor.read(cx).is_form() => Some(editor),
            _ => None,
        };
        let symbols = editor.map(|editor| {
            let editor = editor.read(cx);
            editor
                .buffer
                .syntax
                .path(&editor.buffer.rope, editor.head())
        });
        let symbols = symbols.unwrap_or_default();
        let folder = path.parent().unwrap_or(root).to_path_buf();
        crumbs.push(
            crumb(
                crumbs.len(),
                Some(file_icon(&name(&path))),
                name(&path),
                symbols.is_empty(),
            )
            .on_click(move |event, window, cx| {
                let folder = folder.clone();
                ui::deploy_context_menu(event.position(), window, cx, move |menu, _, _| {
                    folder_menu(menu, &folder)
                })
            })
            .into_any_element(),
        );
        let last = symbols.len();
        for (ix, symbol) in symbols.into_iter().enumerate() {
            let editor = editor.cloned();
            crumbs.push(
                crumb(
                    crumbs.len(),
                    Some((symbol_icon(symbol.function), Color::Accent)),
                    symbol.name.clone(),
                    ix + 1 == last,
                )
                .on_click(move |event, window, cx| {
                    let Some(editor) = editor.clone() else {
                        return;
                    };
                    let buffer = &editor.read(cx).buffer;
                    let outline = buffer.syntax.outline(&buffer.rope);
                    if !outline.iter().any(|other| other.at == symbol.at) {
                        editor.update(cx, |editor, cx| editor.go_to_byte(symbol.at, window, cx));
                        return;
                    }
                    let here = symbol.at;
                    ui::deploy_context_menu(event.position(), window, cx, move |menu, _, _| {
                        outline.into_iter().take(300).fold(menu, |menu, symbol| {
                            let editor = editor.clone();
                            let label = format!("{}{}", "    ".repeat(symbol.depth), symbol.name);
                            menu.item(
                                ContextMenuItem::new(label)
                                    .icon(symbol_icon(symbol.function))
                                    .checked(symbol.at == here)
                                    .on_click(move |window, cx| {
                                        editor.update(cx, |editor, cx| {
                                            editor.go_to_byte(symbol.at, window, cx)
                                        })
                                    }),
                            )
                        })
                    });
                })
                .into_any_element(),
            );
        }
        let row = h_flex()
            .id("breadcrumbs")
            .flex_none()
            .w_full()
            .h(ui::fit(26., 21.))
            .px_2()
            .overflow_x_scroll()
            .bg(colors.editor);
        Some(
            crumbs
                .into_iter()
                .enumerate()
                .fold(row, |row, (ix, crumb)| {
                    row.when(ix > 0, |row| {
                        row.child(
                            div().flex_none().child(
                                Icon::new(IconName::ChevronRight)
                                    .size(IconSize::XSmall)
                                    .color(Color::Placeholder),
                            ),
                        )
                    })
                    .child(crumb)
                })
                .into_any_element(),
        )
    }

    pub(super) fn render_welcome(&self, cx: &mut Context<Self>) -> AnyElement {
        let recent: Vec<_> = if self.root.is_none() {
            Self::recent_files().into_iter().take(6).collect()
        } else {
            Vec::new()
        };
        let home = crate::os::home().to_string_lossy().into_owned();
        let colors = cx.theme().colors;
        let row = |ix: usize, label: &'static str, icon: IconName, action: Box<dyn Action>| {
            let key = ui::action_key(action.as_ref(), cx);
            h_flex()
                .id(("welcome", ix))
                .w(rems_from_px(320.))
                .h(ui::fit(32., 26.))
                .px_2()
                .gap_2p5()
                .rounded_md()
                .cursor_pointer()
                .hover(|style| style.bg(colors.element_hover))
                .child(
                    Icon::new(icon)
                        .size(IconSize::Small)
                        .color(Color::IconMuted),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Label::new(label).size(LabelSize::Small)),
                )
                .children(key.map(Kbd::new))
                .on_click(move |_, window, cx| window.dispatch_action(action.boxed_clone(), cx))
        };
        let content = v_flex()
            .my_auto()
            .flex_none()
            .items_center()
            .gap_5()
            .child(ui::logo(72, cx))
            .child(
                v_flex()
                    .items_center()
                    .gap_1()
                    .child(Label::new(ui::NAME).size(LabelSize::Title).semibold())
                    .child(
                        Label::new("Open something to start editing")
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    ),
            )
            .child(
                v_flex()
                    .gap_0p5()
                    .child(row(0, "Go to file", IconName::Search, Box::new(OpenFiles)))
                    .child(row(
                        1,
                        "Command palette",
                        IconName::Command,
                        Box::new(OpenPalette),
                    ))
                    .child(row(
                        2,
                        "Open folder",
                        IconName::FolderOpen,
                        Box::new(OpenFolder),
                    ))
                    .child(row(7, "Open file", IconName::FileText, Box::new(OpenFile)))
                    .child(row(
                        3,
                        "Open recent project",
                        IconName::History,
                        Box::new(OpenRecent),
                    ))
                    .child(row(
                        8,
                        "Open recent file",
                        IconName::Clock,
                        Box::new(OpenRecentFile),
                    ))
                    .child(row(4, "New file", IconName::FilePlus, Box::new(NewFile)))
                    .child(row(
                        5,
                        "Open a terminal",
                        IconName::Terminal,
                        Box::new(ToggleTerminal),
                    ))
                    .when(settings::flag("ai", cx), |this| {
                        this.child(row(
                            6,
                            "Ask agent",
                            IconName::Sparkles,
                            Box::new(ToggleAgent),
                        ))
                    }),
            )
            .when(!recent.is_empty(), |this| {
                this.child(
                    v_flex()
                        .w(rems_from_px(320.))
                        .gap_0p5()
                        .child(
                            div().px_2().pb_1().child(
                                Label::new("Recent files")
                                    .size(LabelSize::XSmall)
                                    .semibold()
                                    .color(Color::Muted),
                            ),
                        )
                        .children(recent.into_iter().enumerate().map(|(ix, path)| {
                            let name = path
                                .file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .into_owned();
                            let place = path
                                .parent()
                                .unwrap_or(&path)
                                .to_string_lossy()
                                .replacen(&home, "~", 1);
                            let (icon, color) = file_icon(&name);
                            h_flex()
                                .id(("welcome-file", ix))
                                .w_full()
                                .h(ui::fit(28., 23.))
                                .px_2()
                                .gap_2p5()
                                .rounded_md()
                                .cursor_pointer()
                                .hover(|style| style.bg(colors.element_hover))
                                .child(Icon::new(icon).size(IconSize::Small).color(color))
                                .child(
                                    div()
                                        .flex_none()
                                        .max_w(rems_from_px(180.))
                                        .child(Label::new(name).size(LabelSize::Small).truncate()),
                                )
                                .child(
                                    div().flex_1().min_w_0().child(
                                        Label::new(place)
                                            .size(LabelSize::XSmall)
                                            .color(Color::Placeholder)
                                            .truncate(),
                                    ),
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open(path.clone(), None, window, cx)
                                }))
                        })),
                )
            });
        v_flex()
            .id("welcome")
            .flex_1()
            .min_w_0()
            .h_full()
            .py_6()
            .items_center()
            .overflow_y_scroll()
            .bg(colors.editor)
            .child(content)
            .into_any_element()
    }
}
