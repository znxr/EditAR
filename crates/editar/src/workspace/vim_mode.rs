use super::*;

impl Workspace {
    pub(super) fn vim_order(&mut self, order: Order, window: &mut Window, cx: &mut Context<Self>) {
        let feed = |this: &Self, keys: &str, window: &mut Window, cx: &mut Context<Self>| {
            if let Some(editor) = this.active_editor() {
                let keys = keys.to_string();
                window.defer(cx, move |window, cx| {
                    window.focus(&editor.read(cx).focus.clone());
                    editor.update(cx, |editor, cx| {
                        editor.vim_with(true, window, cx, move |vim, view| {
                            vim.play(&vim::split_keys(&keys), view)
                        })
                    });
                });
            }
        };
        let shared = || &cx.global::<vim::view::Vims>().shared;
        match order {
            Order::Open(name) => {
                let name = name.trim_start_matches("./");
                let near = self.active_editor().and_then(|editor| {
                    editor
                        .read(cx)
                        .path
                        .as_ref()?
                        .parent()
                        .map(|folder| folder.join(name))
                });
                let found = self
                    .root
                    .as_ref()
                    .map(|root| root.join(name))
                    .into_iter()
                    .chain(near)
                    .chain([PathBuf::from(name)])
                    .find(|path| path.is_file());
                let found = found.or_else(|| {
                    Some(
                        self.locate(
                            self.file_list()
                                .iter()
                                .find(|file| file.ends_with(&format!("/{name}")))?,
                        ),
                    )
                });
                match found {
                    Some(path) => self.open(path, None, window, cx),
                    None => self.toast(format!("There is no file called {name}"), true, cx),
                }
            }
            Order::Grep(text) => {
                self.search_for(text.trim_matches(['"', '\'', '/']), "", false, window, cx)
            }
            Order::Palette(text) => self.open_files(&format!(">{text}"), window, cx),
            Order::Registers => {
                let mut all: Vec<_> = shared()
                    .registers
                    .iter()
                    .filter(|(name, register)| !name.is_control() && !register.text().is_empty())
                    .map(|(name, register)| (*name, register.text()))
                    .collect();
                all.sort();
                let entries = all.into_iter().map(|(name, text)| {
                    let shown: String = text
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                        .chars()
                        .take(90)
                        .collect();
                    Entry::new(
                        IconName::Copy,
                        name.to_string(),
                        shown,
                        move |this, window, cx| feed(this, &format!("\"{name}p"), window, cx),
                    )
                });
                let entries = entries.collect();
                self.pick("Choose a register to paste it".into(), entries, window, cx);
            }
            Order::Marks => {
                let mut entries: Vec<_> = shared()
                    .marks
                    .iter()
                    .map(|(name, (path, line, _))| (*name, format!("{}:{line}", path.display())))
                    .collect();
                if let Some(editor) = self.active_editor() {
                    let editor = editor.read(cx);
                    entries.extend(
                        editor
                            .buffer
                            .all_marks()
                            .iter()
                            .filter(|(name, _)| name.is_ascii_lowercase())
                            .map(|(name, at)| {
                                let line = editor.buffer.line_of(*at);
                                (
                                    *name,
                                    format!(
                                        "Line {}  {}",
                                        line + 1,
                                        editor.buffer.line(line).trim()
                                    ),
                                )
                            }),
                    );
                }
                entries.sort();
                let entries = entries
                    .into_iter()
                    .map(|(name, about)| {
                        Entry::new(
                            IconName::Bookmark,
                            name.to_string(),
                            about,
                            move |this, window, cx| feed(this, &format!("`{name}"), window, cx),
                        )
                    })
                    .collect();
                self.pick("Go to a mark".into(), entries, window, cx);
            }
            Order::Help => self.vim_help(window, cx),
            _ => {}
        }
    }

    pub(super) fn vim_help(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let keys = vim::view::KEYS.iter().map(|(keys, about)| {
            Entry::new(
                IconName::Keyboard,
                *about,
                keys.replace("<C-", "Ctrl ")
                    .replace("<Space>", "Space")
                    .replace('>', if keys.contains("<C-") { "" } else { ">" }),
                |_, _, _| {},
            )
        });
        let lines = vim::ex::LIST.iter().map(|(name, short, about)| {
            Entry::new(
                IconName::Terminal,
                *about,
                if name == short {
                    format!(":{name}")
                } else {
                    format!(":{name}  or  :{short}")
                },
                |_, _, _| {},
            )
        });
        let entries = keys.chain(lines).collect();
        self.pick(
            "What do you want to do? Type it and see its keys".into(),
            entries,
            window,
            cx,
        );
    }

    pub(super) fn vim_panel(&mut self, side: usize, window: &mut Window, cx: &mut Context<Self>) {
        let mut places = Vec::new();
        if self.left {
            places.push((
                if settings::text("sidebar_side", cx) == "Right" {
                    2
                } else {
                    0
                },
                self.panel_focus(cx),
            ));
        }
        if let Some(item) = self.items.get(self.active) {
            places.push((1, item.focus(cx)));
        }
        if self.bottom && self.dock == Dock::Terminal {
            places.push((3, self.terminals.focus_handle(cx)));
        }
        if self.right {
            places.push((
                if settings::text("agent_side", cx) == "Right" {
                    2
                } else {
                    0
                },
                self.agent.focus_handle(cx),
            ));
        }
        let now = places
            .iter()
            .position(|(_, focus)| focus.contains_focused(window, cx));
        let here = now.map_or(1, |at| places[at].0);
        let next = match side {
            4 => now.map_or(0, |at| (at + 1) % places.len().max(1)),
            side => {
                let wanted = match (side, here) {
                    (0, 2) | (2, 0) | (1, _) => 1,
                    (side, _) => side,
                };
                match places.iter().position(|(place, _)| *place == wanted) {
                    Some(at) => at,
                    None => return,
                }
            }
        };
        if let Some((_, focus)) = places.get(next) {
            window.focus(focus);
            cx.notify();
        }
    }

    pub(super) fn vim_leave(&mut self, save: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self
            .active_editor()
            .filter(|editor| editor.read(cx).buffer.is_dirty())
        else {
            return self.close(self.active, window, cx);
        };
        if !save {
            return self.remove(self.active, window, cx);
        }
        self.save(&editor, window, cx);
        let id = editor.entity_id();
        cx.spawn_in(window, async move |this, cx| {
            for _ in 0..100 {
                if !editor.read_with(cx, |editor, _| editor.buffer.is_dirty()).unwrap_or(false) {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(50)).await;
            }
            this.update_in(cx, |this, window, cx| {
                let at = this.items.iter().position(|item| matches!(item, Item::Editor(one) if one.entity_id() == id && !one.read(cx).buffer.is_dirty()));
                if let Some(at) = at {
                    this.remove(at, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn keep(&mut self, spot: Option<(PathBuf, usize, usize)>) {
        if let Some(spot) = spot {
            self.trail.truncate(self.trail_at);
            if self
                .trail
                .last()
                .is_none_or(|last| last.0 != spot.0 || last.1.abs_diff(spot.1) > 2)
            {
                self.trail.push(spot);
            }
            if self.trail.len() > 100 {
                self.trail.remove(0);
            }
            self.trail_at = self.trail.len();
        }
    }

    pub(super) fn walk(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let here = self.spot(cx);
        if !forward && self.trail_at == self.trail.len() {
            let at = self.trail_at;
            self.note(cx);
            self.trail_at = at.min(self.trail.len());
            if self.trail_at == self.trail.len() && self.trail_at > 0 {
                self.trail_at -= 1;
            }
        }
        let mut next = self
            .trail_at
            .checked_add_signed(if forward { 1 } else { -1 });
        while let Some(at) = next.filter(|at| *at < self.trail.len()) {
            let (path, line, column) = self.trail[at].clone();
            if here
                .as_ref()
                .is_some_and(|here| here.0 == path && here.1 == line)
            {
                next = at.checked_add_signed(if forward { 1 } else { -1 });
                continue;
            }
            let trail = std::mem::take(&mut self.trail);
            self.open(path, Some(Target::Line(line, column)), window, cx);
            self.trail = trail;
            self.trail_at = at;
            return;
        }
    }
}
