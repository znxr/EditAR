use super::*;

fn symbol_entry(item: &Value, roots: &[Arc<Path>]) -> Option<Entry> {
    let path = from_uri(item["location"]["uri"].as_str()?)?;
    let range = item["location"].get("range").cloned();
    let shown = roots.iter().find_map(|root| path.strip_prefix(root).ok());
    let detail = shown.unwrap_or(&path).to_string_lossy().into_owned();
    let function = matches!(item["kind"].as_u64(), Some(6 | 9 | 12));
    Some(Entry::new(
        symbol_icon(function),
        item["name"].as_str()?.to_string(),
        detail,
        move |this, window, cx| {
            this.open(path.clone(), range.clone().map(Target::Range), window, cx)
        },
    ))
}

impl Workspace {
    pub(super) fn show(
        &mut self,
        source: Source,
        label: String,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let previous = match self.modal.take() {
            Some(modal) => modal.previous,
            None => window.focused(cx),
        };
        let commands = Rc::new(self.commands(cx));
        let view = cx.new(|cx| Palette::new(source, commands, label.into(), text, cx));
        let subscription =
            cx.subscribe_in(&view, window, |this, _, _: &DismissEvent, window, cx| {
                this.dismiss(window, cx)
            });
        window.focus(&view.focus_handle(cx));
        self.modal = Some(Modal {
            view,
            previous,
            _subscription: subscription,
        });
        cx.notify();
    }

    pub(super) fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(modal) = self.modal.take() {
            window.focus(&modal.previous.unwrap_or(self.focus.clone()));
            cx.notify();
        }
    }

    pub fn ask(
        &mut self,
        label: &str,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
        submit: impl Fn(String, &mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.show(
            Source::Input(Rc::new(submit)),
            label.into(),
            text.into(),
            window,
            cx,
        );
    }

    pub fn pick(
        &mut self,
        label: String,
        entries: Vec<Entry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show(
            Source::Items(Rc::new(entries)),
            label,
            String::new(),
            window,
            cx,
        );
    }

    pub(super) fn show_places(
        &mut self,
        title: (String, String),
        found: Vec<Value>,
        defined: Vec<Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let places = found.iter().filter_map(editor::location);
        let paths: HashSet<_> = places.map(|(path, _)| path).collect();
        let origins = paths.into_iter().map(|path| Origin {
            shown: self.shown(&path),
            open: self.editor_for(&path, cx).map(|editor| {
                let source = &editor.read(cx).buffer;
                let mut buffer = editor::buffer::Buffer::new("", source.lang);
                buffer.rope = source.rope.clone();
                buffer.syntax = source.syntax.clone();
                buffer
            }),
            path,
        });
        let origins: Vec<_> = origins.collect();
        let here = self.active_editor().and_then(|editor| {
            let editor = editor.read(cx);
            Some((editor.path.clone()?, editor.head()))
        });
        let work = git::query(cx, move || {
            Places::new(title, &found, &defined, here, origins)
        });
        cx.spawn_in(window, async move |this, cx| {
            let places = work.await;
            this.update_in(cx, |this, window, cx| {
                let label = "Filter by file, function or code".into();
                let source = Source::Places(Rc::new(places));
                this.show(source, label, String::new(), window, cx);
            })
            .ok();
        })
        .detach();
    }

    pub fn visit(
        &mut self,
        spots: Vec<(PathBuf, Target)>,
        at: usize,
        beside: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (path, target) = spots[at].clone();
        self.visited = (spots, at);
        if beside {
            self.go_beside(&path, window, cx);
        }
        self.open(path, Some(target), window, cx);
    }

    pub(super) fn step_result(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (spots, at) = std::mem::take(&mut self.visited);
        if spots.is_empty() {
            return self.toast("Find references first", false, cx);
        }
        let step = if forward { 1 } else { spots.len() - 1 };
        let at = (at + step) % spots.len();
        self.visit(spots, at, false, window, cx);
    }

    pub(super) fn open_files(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.show(
            Source::Files(self.file_list()),
            "Go to a file, or type > for commands".into(),
            text.into(),
            window,
            cx,
        );
        if !text.is_empty()
            && let Some(modal) = &self.modal
        {
            modal.view.update(cx, |palette, cx| palette.keep_prefix(cx));
        }
    }

    pub(super) fn pick_branch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.git.read(cx).root.clone() else {
            return;
        };
        let format =
            "--format=%(refname)%1f%(objectname:short)%1f%(committerdate:relative)%1f%(subject)";
        let branches = git::query(cx, move || {
            git::run(
                &root,
                &[
                    "for-each-ref",
                    "--sort=-committerdate",
                    format,
                    "refs/heads",
                    "refs/remotes",
                ],
            )
        });
        cx.spawn_in(window, async move |this, cx| {
            let branches = branches.await.unwrap_or_default();
            this.update_in(cx, |this, window, cx| {
                let mut entries = vec![Entry::new(
                    IconName::Plus,
                    "Create branch…",
                    "From the current commit",
                    |this, window, cx| {
                        this.ask(
                            "Name of the new branch",
                            "",
                            window,
                            cx,
                            |name, this, _, cx| {
                                let command = git::args(&["switch", "-c", &name]);
                                this.git.update(cx, |git, cx| {
                                    git.act("Branch created", vec![command], cx)
                                });
                            },
                        );
                    },
                )];
                for line in branches.lines() {
                    let fields: Vec<&str> = line.split('\x1f').collect();
                    let [reference, hash, date, subject] = fields[..] else {
                        continue;
                    };
                    let (name, remote) = match reference.strip_prefix("refs/remotes/") {
                        Some(name) if name.ends_with("/HEAD") => continue,
                        Some(name) => (name, true),
                        None => (reference.trim_start_matches("refs/heads/"), false),
                    };
                    let icon = if remote {
                        IconName::Globe
                    } else {
                        IconName::GitBranch
                    };
                    let command = if remote {
                        git::args(&["switch", "--track", name])
                    } else {
                        git::args(&["switch", name])
                    };
                    entries.push(Entry::new(
                        icon,
                        name.to_string(),
                        format!("{hash}  {date}  {subject}"),
                        move |this, _, cx| {
                            let command = command.clone();
                            this.git
                                .update(cx, |git, cx| git.act("Switched", vec![command], cx));
                        },
                    ));
                }
                this.pick("Switch branch".into(), entries, window, cx);
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn pick_symbol(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(editor), Some(lsp)) = (self.active_editor(), self.lsp.clone()) else {
            return;
        };
        let path = editor.read(cx).path.clone().unwrap_or_default();
        let params = json!({ "textDocument": { "uri": crate::language::lsp::uri(&path) } });
        let requests = crate::language::lsp::request(
            &path,
            &lsp,
            "documentSymbolProvider",
            "textDocument/documentSymbol",
            params,
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let mut symbols = Vec::new();
            for (_, reply) in requests {
                if let Ok(Value::Array(items)) = reply.await {
                    flatten_symbols(&items, "", &mut symbols);
                }
                if !symbols.is_empty() {
                    break;
                }
            }
            this.update_in(cx, |this, window, cx| {
                if symbols.is_empty() {
                    let buffer = &editor.read(cx).buffer;
                    let found = buffer.syntax.outline(&buffer.rope);
                    if found.is_empty() {
                        this.toast("No symbols found in this file", false, cx);
                        return;
                    }
                    let entry = |symbol: crate::editor::syntax::Symbol| {
                        let editor = editor.clone();
                        Entry::new(
                            symbol_icon(symbol.function),
                            symbol.name,
                            "",
                            move |_, window, cx| {
                                editor.update(cx, |editor, cx| {
                                    editor.go_to_byte(symbol.at, window, cx)
                                })
                            },
                        )
                    };
                    let entries = found.into_iter().map(entry).collect();
                    this.pick("Go to a symbol".into(), entries, window, cx);
                    return;
                }
                let entries = symbols
                    .into_iter()
                    .map(|(name, parent, range)| {
                        Entry::new(IconName::Function, name, parent, move |this, _, cx| {
                            this.go_to(Some(Target::Range(range.clone())), cx)
                        })
                    })
                    .collect();
                this.pick("Go to a symbol".into(), entries, window, cx);
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn pick_project_symbol(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let folders: Vec<_> = self
            .folders
            .iter()
            .map(|folder| folder.lsp.clone())
            .collect();
        let none = folders
            .iter()
            .all(|lsp| lsp.read(cx).symbol_sources().is_empty());
        if none {
            let text = "Open a file first, so its language server starts";
            return self.toast(text, false, cx);
        }
        let roots: Vec<_> = self
            .folders
            .iter()
            .map(|folder| folder.root.clone())
            .collect();
        let search = move |query: String, cx: &mut App| {
            let requests: Vec<_> = folders
                .iter()
                .flat_map(|lsp| lsp.read(cx).symbol_sources())
                .map(|rpc| rpc.request("workspace/symbol", json!({ "query": query })))
                .collect();
            let roots = roots.clone();
            cx.spawn(async move |_| {
                let mut found = Vec::new();
                for reply in requests {
                    if let Ok(Value::Array(items)) = reply.await {
                        found.extend(items.iter().filter_map(|item| symbol_entry(item, &roots)));
                    }
                }
                found
            })
        };
        self.show(
            Source::Search(Rc::new(search)),
            "Go to a symbol of the project".into(),
            String::new(),
            window,
            cx,
        );
    }

    pub(super) fn pick_recent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = settings::state();
        let entries = state["recents"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|recent| {
                let path = PathBuf::from(recent.as_str()?);
                let name = path.file_name()?.to_string_lossy().into_owned();
                Some(Entry::new(
                    IconName::Folder,
                    name,
                    path.to_string_lossy().into_owned(),
                    move |this, window, cx| this.enter(path.clone(), window, cx),
                ))
            })
            .collect();
        self.pick("Open a recent project".into(), entries, window, cx);
    }

    pub(super) fn recent_files() -> Vec<PathBuf> {
        let state = settings::state();
        state["recent_files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(PathBuf::from)
            .filter(|path| path.is_file())
            .collect()
    }

    pub(super) fn pick_recent_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (home, current) = (
            crate::os::home().to_string_lossy().into_owned(),
            self.active_path(cx),
        );
        let entries: Vec<_> = Self::recent_files()
            .into_iter()
            .filter(|path| Some(path) != current.as_ref())
            .map(|path| {
                let name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                let (icon, color) = file_icon(&name);
                let place = self
                    .root
                    .as_deref()
                    .and_then(|root| path.strip_prefix(root).ok())
                    .and_then(Path::parent)
                    .map_or_else(
                        || {
                            path.parent()
                                .unwrap_or(&path)
                                .to_string_lossy()
                                .replacen(&home, "~", 1)
                        },
                        |inside| inside.to_string_lossy().into_owned(),
                    );
                let mut entry = Entry::new(icon, name, place, move |this, window, cx| {
                    this.open(path.clone(), None, window, cx)
                });
                entry.color = color;
                entry
            })
            .collect();
        if entries.is_empty() {
            return self.toast("No recent files yet", false, cx);
        }
        self.pick("Open a recent file".into(), entries, window, cx);
    }

    pub(super) fn pick_paths(
        &mut self,
        folders: bool,
        take: fn(&mut Self, PathBuf, &mut Window, &mut Context<Self>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: !folders,
            directories: folders,
            multiple: !folders,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            this.update_in(cx, |this, window, cx| match picked {
                Ok(Ok(Some(paths))) => {
                    for path in paths {
                        take(this, path, window, cx);
                    }
                }
                Ok(Err(error)) => this.toast(error.to_string(), true, cx),
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn pick_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let entries = theme::themes(cx)
            .into_iter()
            .map(|meta| {
                let name = meta.name.clone();
                Entry::new(IconName::Palette, meta.name, "", move |_, _, cx| {
                    settings::set("theme", json!(name.as_ref()), cx)
                })
            })
            .collect();
        self.pick("Choose a theme".into(), entries, window, cx);
    }

    pub(super) fn pick_project_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return self.toast("Open a project first", false, cx);
        };
        let path = root.to_string_lossy().into_owned();
        let own = settings::in_project(&root, "theme", cx);
        let current = cx.theme().name.clone();
        let choice = |label: SharedString, detail: &'static str, value: Option<Value>| {
            let path = path.clone();
            Entry::new(IconName::Palette, label, detail, move |_, _, cx| {
                settings::store(Some(&path), "theme", value.clone(), cx)
            })
        };
        let mut entries = vec![choice(
            "Same as every project".into(),
            if own { "" } else { "Current" },
            None,
        )];
        entries.extend(theme::themes(cx).into_iter().map(|meta| {
            let detail = if own && meta.name == current {
                "Current"
            } else {
                ""
            };
            choice(meta.name.clone(), detail, Some(json!(meta.name.as_ref())))
        }));
        self.pick("Theme only for this project".into(), entries, window, cx);
    }

    pub(super) fn pick_formatter(
        &mut self,
        editor: Entity<Editor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (found, lang) = (editor.read(cx).formatters(cx), editor.read(cx).buffer.lang);
        if found.is_empty() {
            let known: Vec<_> = crate::language::tools::TOOLS
                .iter()
                .filter(|tool| !tool.lint && tool.languages.contains(&lang.id))
                .map(|tool| tool.title)
                .collect();
            let text = if known.is_empty() {
                format!("No formatter for {} is installed", lang.name)
            } else {
                format!(
                    "No formatter for {} is installed. You can add {} in Settings › Language servers.",
                    lang.name,
                    known.join(" or ")
                )
            };
            return self.toast(text, false, cx);
        }
        let entry = |(title, name, current): &(SharedString, String, bool), save: bool| {
            let (editor, name) = (editor.clone(), name.clone());
            Entry::new(
                IconName::Wand,
                title.clone(),
                if *current { "Default" } else { "" },
                move |_, _, cx| {
                    editor.update(cx, |editor, cx| {
                        if save {
                            editor.prefer(&name, cx);
                        }
                        editor.format_by(Some(name.clone()), false, cx)
                    })
                },
            )
        };
        let mut entries: Vec<_> = found.iter().map(|one| entry(one, false)).collect();
        if found.len() > 1 {
            let others: Vec<_> = found.iter().map(|one| entry(one, true)).collect();
            let (others, name) = (std::cell::RefCell::new(Some(others)), lang.name);
            entries.push(Entry::new(
                IconName::Settings,
                format!("Choose the default for {name}…"),
                "",
                move |this, window, cx| {
                    let others = others.borrow_mut().take().unwrap_or_default();
                    cx.defer_in(window, move |this, window, cx| {
                        this.pick(format!("Always format {name} with"), others, window, cx)
                    });
                    let _ = this;
                },
            ));
        }
        self.pick(format!("Format {} with", lang.name), entries, window, cx);
    }

    pub(super) fn pick_language(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let entries = Lang::all()
            .map(|lang| {
                Entry::new(IconName::Code, lang.name, lang.id, move |this, _, cx| {
                    if let Some(editor) = this.active_editor() {
                        editor.update(cx, |editor, cx| editor.set_language(lang, cx));
                    }
                })
            })
            .collect();
        self.pick("Language of this file".into(), entries, window, cx);
    }
}
