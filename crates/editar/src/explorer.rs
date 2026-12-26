use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{
    FocusHandle, Focusable, PromptLevel, ScrollStrategy, Subscription, UniformListScrollHandle,
    uniform_list,
};
use ignore::gitignore::Gitignore;
use ui::{
    EmptyState, ListItem, SectionHeader, WithBar,
    menu::{Confirm, SelectNext, SelectPrevious},
    prelude::*,
};

use crate::{
    actions,
    git::diff::Side,
    git::{Entry, Git, Status},
    settings,
    workspace::{self, Workspace, act},
};

gpui::actions!(
    explorer,
    [Expand, Collapse, DeletePath, DeleteForever, RenamePath]
);

#[derive(Clone)]
struct Row {
    path: PathBuf,
    name: SharedString,
    folder: bool,
    depth: usize,
    ignored: bool,
}

pub struct Explorer {
    folders: Vec<(Arc<Path>, Entity<Git>)>,
    expanded: HashSet<PathBuf>,
    rows: Vec<Row>,
    selected: Option<PathBuf>,
    open: Option<PathBuf>,
    ignore: Gitignore,
    hidden: Gitignore,
    repos: Vec<(Arc<Path>, Arc<Status>)>,
    changes: HashMap<PathBuf, (char, Color)>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for Explorer {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

pub fn status_mark(entry: &Entry) -> (char, Color) {
    let code = if entry.conflict {
        '!'
    } else {
        entry.unstaged.or(entry.staged).unwrap_or('M')
    };
    let color = match code {
        'U' | 'A' => Color::Success,
        'D' | '!' => Color::Danger,
        'R' => Color::Info,
        _ => Color::Warning,
    };
    (code, color)
}

pub fn file_icon(path: &str) -> (IconName, Color) {
    let name = path.rsplit('/').next().unwrap_or(path);
    match crate::settings::icons::file(name) {
        Some(icon) => (icon, Color::Muted),
        None => usual_icon(name),
    }
}

pub fn usual_icon(name: &str) -> (IconName, Color) {
    let extension = name.rsplit('.').next().unwrap_or_default();
    match extension {
        _ if name.ends_with(".blade.php") => (IconName::Code, Color::Danger),
        "php" => (IconName::FileCode, Color::Accent),
        "js" | "mjs" | "cjs" | "jsx" => (IconName::Braces, Color::Warning),
        "ts" | "tsx" | "mts" => (IconName::Braces, Color::Info),
        "css" | "scss" | "less" | "pcss" => (IconName::Hash, Color::Info),
        "html" | "htm" | "vue" | "svelte" | "xml" => (IconName::Code, Color::Warning),
        "json" | "jsonc" | "yml" | "yaml" | "toml" => (IconName::Settings, Color::Success),
        "md" | "mdx" | "txt" => (IconName::FileText, Color::Info),
        "sql" | "sqlite" | "db" => (IconName::Database, Color::Accent),
        "sh" | "bash" | "zsh" => (IconName::Terminal, Color::Success),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "ico" | "avif" => {
            (IconName::Eye, Color::Accent)
        }
        "lock" => (IconName::Lock, Color::Muted),
        "env" | "pem" | "key" => (IconName::Key, Color::Warning),
        _ if name.starts_with(".git") => (IconName::GitBranch, Color::Danger),
        _ => (IconName::FileCode, Color::Muted),
    }
}

fn mark(root: &Path, status: &Status, changes: &mut HashMap<PathBuf, (char, Color)>) {
    for entry in &status.entries {
        let path = root.join(&entry.path);
        let mark = status_mark(entry);
        for parent in path
            .ancestors()
            .skip(1)
            .take_while(|parent| parent.starts_with(root))
        {
            changes.entry(parent.to_path_buf()).or_insert((' ', mark.1));
        }
        changes.insert(path, mark);
    }
}

impl Explorer {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            folders: Vec::new(),
            expanded: HashSet::new(),
            rows: Vec::new(),
            selected: None,
            open: None,
            ignore: Gitignore::empty(),
            hidden: Gitignore::empty(),
            repos: Vec::new(),
            changes: HashMap::new(),
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle().tab_stop(true),
            _subscriptions: Vec::new(),
        }
    }

    pub fn set_folders(&mut self, folders: Vec<(Arc<Path>, Entity<Git>)>, cx: &mut Context<Self>) {
        self._subscriptions = folders
            .iter()
            .map(|(_, git)| cx.observe(git, |this, _, cx| this.load_changes(cx)))
            .collect();
        let fresh = folders
            .iter()
            .filter(|(root, _)| !self.is_root(root))
            .map(|(root, _)| root.to_path_buf())
            .collect::<Vec<_>>();
        self.folders = folders;
        self.expanded
            .retain(|path| self.folders.iter().any(|(root, _)| path.starts_with(root)));
        self.expanded.extend(fresh);
        self.load_changes(cx);
        self.refresh(cx);
    }

    fn is_root(&self, path: &Path) -> bool {
        self.folders.iter().any(|(root, _)| &**root == path)
    }

    fn root_of(&self, path: &Path) -> Option<Arc<Path>> {
        self.folders
            .iter()
            .map(|(root, _)| root)
            .filter(|root| path.starts_with(root))
            .max_by_key(|root| root.as_os_str().len())
            .cloned()
    }

    pub fn set_repos(&mut self, repos: Vec<(Arc<Path>, Arc<Status>)>, cx: &mut Context<Self>) {
        if self.repos != repos {
            self.repos = repos;
            self.load_changes(cx);
        }
    }

    fn load_changes(&mut self, cx: &mut Context<Self>) {
        let mut changes = HashMap::new();
        for (_, git) in &self.folders {
            let git = git.read(cx);
            if let Some(root) = &git.root {
                mark(root, &git.status, &mut changes);
            }
        }
        for (root, status) in &self.repos {
            mark(root, status, &mut changes);
        }
        self.changes = changes;
        cx.notify();
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.rows.clear();
        let roots: Vec<_> = self.folders.iter().map(|(root, _)| root.clone()).collect();
        let labels =
            workspace::folders::labels(&roots.iter().map(|root| &**root).collect::<Vec<_>>());
        for (root, label) in roots.iter().zip(labels) {
            if roots.len() > 1 {
                self.rows.push(Row {
                    path: root.to_path_buf(),
                    name: label.into(),
                    folder: true,
                    depth: 0,
                    ignored: false,
                });
            }
            self.ignore = Gitignore::new(root.join(".gitignore")).0;
            self.hidden = crate::search::excluded(root, &settings::of(root, "exclude", cx));
            if roots.len() == 1 || self.expanded.contains(&**root) {
                self.walk(root, (roots.len() > 1) as usize, false);
            }
        }
        cx.notify();
    }

    fn walk(&mut self, folder: &Path, depth: usize, ignored: bool) {
        let mut entries: Vec<_> = std::fs::read_dir(folder)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| {
                entry.file_name() != ".git"
                    && !self
                        .hidden
                        .matched(entry.path(), entry.path().is_dir())
                        .is_ignore()
            })
            .map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                (
                    !entry.path().is_dir(),
                    name.to_lowercase(),
                    name,
                    entry.path(),
                )
            })
            .collect();
        entries.sort_unstable();
        for (file, _, name, path) in entries {
            let ignored = ignored || self.ignore.matched(&path, !file).is_ignore();
            let open = !file && self.expanded.contains(&path);
            self.rows.push(Row {
                path: path.clone(),
                name: name.into(),
                folder: !file,
                depth,
                ignored,
            });
            if open && path.join(".git").exists() {
                let own = Gitignore::new(path.join(".gitignore")).0;
                let outer = std::mem::replace(&mut self.ignore, own);
                self.walk(&path, depth + 1, ignored);
                self.ignore = outer;
            } else if open {
                self.walk(&path, depth + 1, ignored);
            }
        }
    }

    pub fn follow(&mut self, path: Option<PathBuf>, reveal: bool, cx: &mut Context<Self>) {
        if self.open != path {
            self.open = path;
            cx.notify();
        }
        if reveal {
            self.show_open(cx);
        }
    }

    pub fn show_open(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.open.clone() {
            self.reveal(&path, cx);
        }
    }

    fn reveal(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(root) = self.root_of(path) else {
            return;
        };
        let parents = path
            .ancestors()
            .skip(1)
            .take_while(|parent| parent.starts_with(&root));
        let fresh: Vec<_> = parents
            .filter(|parent| !self.expanded.contains(*parent))
            .map(Path::to_path_buf)
            .collect();
        if !fresh.is_empty() {
            self.expanded.extend(fresh);
            self.refresh(cx);
        }
        self.select(path.to_path_buf(), cx);
    }

    fn select(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if let Some(ix) = self.rows.iter().position(|row| row.path == path) {
            self.scroll.scroll_to_item(ix, ScrollStrategy::Center);
        }
        self.selected = Some(path);
        cx.notify();
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let at = self
            .selected
            .as_ref()
            .and_then(|path| self.rows.iter().position(|row| row.path == *path));
        let next = at.map_or(0, |at| {
            (at as isize + by).clamp(0, self.rows.len() as isize - 1) as usize
        });
        if let Some(path) = self.rows.get(next).map(|row| row.path.clone()) {
            self.select(path, cx);
        }
    }

    fn current(&self) -> Option<Row> {
        let path = self.selected.as_ref()?;
        self.rows.iter().find(|row| row.path == *path).cloned()
    }

    fn toggle(&mut self, path: &Path, open: Option<bool>, cx: &mut Context<Self>) {
        let was = self.expanded.contains(path);
        if open == Some(was) {
            return;
        }
        if was {
            self.expanded.remove(path);
        } else {
            self.expanded.insert(path.to_path_buf());
        }
        self.refresh(cx);
    }

    fn activate(&mut self, row: &Row, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = Some(row.path.clone());
        if row.folder {
            if self.is_root(&row.path) {
                let root = row.path.clone();
                act(window, cx, move |workspace, window, cx| {
                    workspace.turn_to(&root, window, cx)
                });
            }
            self.toggle(&row.path, None, cx);
        } else {
            let path = row.path.clone();
            act(window, cx, move |workspace, window, cx| {
                workspace.open(path, None, window, cx)
            });
        }
        cx.notify();
    }

    fn render_rows(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        range
            .filter_map(|ix| self.rows.get(ix).cloned())
            .map(|row| {
                let mark = self.changes.get(&row.path).copied();
                let open = row.folder.then(|| self.expanded.contains(&row.path));
                let (icon, color) = match open {
                    Some(open) => {
                        let usual = if open {
                            IconName::FolderOpen
                        } else {
                            IconName::Folder
                        };
                        let own = crate::settings::icons::folder(&row.name, open);
                        (own.unwrap_or(usual), Color::Muted)
                    }
                    None => file_icon(&row.name),
                };
                let text = match mark {
                    Some((_, color)) => color,
                    None if row.ignored => Color::Disabled,
                    None => Color::Default,
                };
                let (clicked, menu) = (row.clone(), row.clone());
                let root = self.root_of(&row.path).unwrap_or(Path::new("/").into());
                let top = self.is_root(&row.path);
                let current = self.open.as_ref() == Some(&row.path);
                let dragged = DraggedPath(row.path.clone());
                let into = match row.folder {
                    true => row.path.clone(),
                    false => row.path.parent().unwrap_or(&row.path).to_path_buf(),
                };
                let item =
                    ListItem::new(SharedString::from(row.path.to_string_lossy().into_owned()))
                        .skip_focus()
                        .depth(row.depth)
                        .toggle(open)
                        .selected(self.selected.as_ref() == Some(&row.path))
                        .in_list(&self.focus)
                        .start_slot(Icon::new(icon).size(IconSize::Small).color(if row.ignored {
                            Color::Disabled
                        } else {
                            color
                        }))
                        .child(
                            Label::new(row.name.clone())
                                .color(text)
                                .when(top, |this| this.medium())
                                .when(current, |this| this.semibold())
                                .truncate(),
                        )
                        .when_some(
                            mark.filter(|(code, _)| *code != ' '),
                            |this, (code, color)| {
                                this.end_slot(
                                    Label::new(code.to_string())
                                        .size(LabelSize::XSmall)
                                        .color(color)
                                        .mono(),
                                )
                            },
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            window.focus(&this.focus);
                            this.activate(&clicked, window, cx);
                        }))
                        .context_menu(move |menu_view, window, cx| {
                            row_menu(
                                menu_view,
                                menu.clone(),
                                mark.map(|(code, _)| code),
                                &root,
                                window,
                                cx,
                            )
                        });
                div()
                    .id(SharedString::from(format!("drag-{}", row.path.display())))
                    .relative()
                    .w_full()
                    .when(current, |this| {
                        this.child(
                            div()
                                .absolute()
                                .left_0()
                                .top(px(5.))
                                .bottom(px(5.))
                                .w(px(3.))
                                .rounded_full()
                                .bg(cx.theme().colors.accent),
                        )
                    })
                    .on_drag(dragged, |path, _, _, cx| cx.new(|_| path.clone()))
                    .drag_over::<DraggedPath>(|style, _, _, cx| {
                        style.bg(cx.theme().colors.accent.opacity(0.12))
                    })
                    .on_drop(move |path: &DraggedPath, window, cx| {
                        drop_into(path.0.clone(), &into, window, cx)
                    })
                    .child(item)
                    .into_any_element()
            })
            .collect()
    }
}

#[derive(Clone)]
pub struct DraggedPath(pub PathBuf);

impl Render for DraggedPath {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self
            .0
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let (icon, color) = file_icon(&name);
        h_flex()
            .font_ui(cx)
            .gap_1p5()
            .px_2()
            .py_1()
            .elevation_1(cx)
            .child(Icon::new(icon).size(IconSize::Small).color(color))
            .child(Label::new(name).size(LabelSize::Small))
    }
}

fn row_menu(
    menu: ContextMenu,
    row: Row,
    mark: Option<char>,
    root: &Path,
    window: &mut Window,
    cx: &App,
) -> ContextMenu {
    if row.path == root {
        return root_menu(menu, root);
    }
    let ai = settings::flag("ai", cx);
    let folder = if row.folder {
        row.path.clone()
    } else {
        row.path.parent().unwrap_or(&row.path).to_path_buf()
    };
    let path = row.path.clone();
    let relative = crate::os::slashed(path.strip_prefix(root).unwrap_or(&path));
    let go = |path: &Path,
              run: fn(&mut Workspace, PathBuf, &mut Window, &mut Context<Workspace>)| {
        let path = path.to_path_buf();
        move |window: &mut Window, cx: &mut App| {
            let path = path.clone();
            act(window, cx, move |workspace, window, cx| {
                run(workspace, path, window, cx)
            });
        }
    };
    let menu = if row.folder {
        menu
    } else {
        actions::add_to_menu(menu, &actions::for_file(&path, root, cx))
    };
    let (file_in, folder_in) = (folder.clone(), folder.clone());
    let menu = menu
        .entry("New file", Some(IconName::FilePlus), move |window, cx| {
            create(file_in.clone(), false, window, cx)
        })
        .entry(
            "New folder",
            Some(IconName::FolderPlus),
            move |window, cx| create(folder_in.clone(), true, window, cx),
        );
    let menu = actions::project_menu(menu, &folder, root).separator();
    let inside = relative.clone();
    let menu = menu.entry(
        "Open terminal here",
        Some(IconName::Terminal),
        go(&folder, |workspace, path, window, cx| {
            workspace.open_terminal_at(path, window, cx)
        }),
    );
    let menu = if row.folder {
        let menu = menu.entry(
            "Search in this folder",
            Some(IconName::Search),
            move |window, cx| {
                let include = format!("{inside}/");
                act(window, cx, move |workspace, window, cx| {
                    workspace.search_for("", &include, false, window, cx)
                });
            },
        );
        if path.join(".git").exists()
            || path.join("composer.json").is_file()
            || path.join("package.json").is_file()
        {
            menu.entry(
                "Open as a project",
                Some(IconName::FolderOpen),
                go(&path, |workspace, path, window, cx| {
                    workspace.enter(path, window, cx)
                }),
            )
        } else {
            menu
        }
    } else {
        let from = window
            .root::<Workspace>()
            .flatten()
            .and_then(|workspace| workspace.read(cx).compare_from.clone())
            .filter(|from| *from != path);
        let outside = [
            "png", "jpg", "jpeg", "gif", "webp", "svg", "ico", "avif", "bmp", "pdf", "html", "htm",
            "mp3", "mp4", "webm", "mov", "wav", "zip", "gz", "doc", "docx", "xls", "xlsx", "ods",
            "odt", "ppt", "pptx", "csv", "ttf", "otf", "woff", "woff2",
        ];
        let binary = path.extension().is_some_and(|extension| {
            outside
                .iter()
                .any(|one| extension.eq_ignore_ascii_case(one))
        });
        let menu = if binary {
            let path = path.clone();
            menu.entry(
                "Open with the default app",
                Some(IconName::ExternalLink),
                move |_, cx| cx.open_url(&crate::language::lsp::uri(&path)),
            )
        } else {
            menu
        };
        let tracked = !row.ignored && mark != Some('U');
        let has_git = root.ancestors().any(|folder| folder.join(".git").exists());
        let ignored = relative.clone();
        let own_root = root.to_path_buf();
        let (history, head) = (path.clone(), path.clone());
        let picked = path.clone();
        let ignorable = !tracked && !row.ignored;
        let git = move |menu: ContextMenu, _: &mut Window, _: &mut Context<ContextMenu>| {
            let (history, head) = (history.clone(), head.clone());
            let (line, ignore) = (format!("/{ignored}"), own_root.join(".gitignore"));
            let menu = if tracked {
                menu.entry(
                    "File history",
                    Some(IconName::History),
                    move |window, cx| {
                        let path = history.clone();
                        act(window, cx, move |workspace, window, cx| {
                            workspace.open_graph(Some(path), window, cx)
                        });
                    },
                )
            } else {
                menu
            };
            let menu = if tracked && mark.is_some() {
                menu.entry(
                    "Compare with the last commit",
                    Some(IconName::GitCompare),
                    move |window, cx| {
                        let path = head.clone();
                        act(window, cx, move |workspace, window, cx| {
                            workspace.diff_with_head(path, window, cx)
                        });
                    },
                )
            } else {
                menu
            };
            if !ignorable {
                return menu;
            }
            menu.entry(
                "Add to .gitignore",
                Some(IconName::EyeOff),
                move |window, cx| {
                    let mut text = std::fs::read_to_string(&ignore).unwrap_or_default();
                    let known = text.lines().any(|other| other.trim() == line);
                    if !known {
                        if !text.is_empty() && !text.ends_with('\n') {
                            text.push('\n');
                        }
                        text.push_str(&format!("{line}\n"));
                    }
                    let outcome = if known {
                        Ok(())
                    } else {
                        std::fs::write(&ignore, text)
                    };
                    act(window, cx, move |workspace, _, cx| {
                        match outcome {
                            Ok(()) => workspace.toast(
                                if known {
                                    "It was already ignored"
                                } else {
                                    "Added to .gitignore"
                                },
                                false,
                                cx,
                            ),
                            Err(error) => workspace.toast(format!(".gitignore: {error}"), true, cx),
                        }
                        workspace.refresh_files(cx);
                    });
                },
            )
        };
        let menu = if has_git && !row.ignored {
            menu.submenu("Git", Some(IconName::GitBranch), git)
        } else {
            menu
        };
        let menu = if binary {
            return end_menu(
                menu,
                &row,
                relative,
                ai,
                go(&path, |workspace, path, window, cx| {
                    workspace.add_to_agent(path, window, cx)
                }),
            );
        } else {
            menu
        };
        let menu = match from {
            Some(from) => {
                let name = from
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                let (label, right) = (format!("Compare with {name}"), picked.clone());
                menu.entry(label, Some(IconName::Columns2), move |window, cx| {
                    let (from, right, name) = (from.clone(), right.clone(), name.clone());
                    act(window, cx, move |workspace, window, cx| {
                        workspace.open_diff(
                            right.clone(),
                            &name,
                            Side::Disk(from),
                            Side::Disk(right),
                            window,
                            cx,
                        )
                    });
                })
            }
            None => menu,
        };
        menu.entry(
            "Choose to compare",
            Some(IconName::Columns2),
            go(&path, |workspace, path, _, cx| {
                workspace.compare_from = Some(path);
                workspace.toast("Now right click the other file", false, cx);
            }),
        )
    };
    end_menu(
        menu,
        &row,
        relative,
        ai,
        go(&path, |workspace, path, window, cx| {
            workspace.add_to_agent(path, window, cx)
        }),
    )
}

fn root_menu(menu: ContextMenu, root: &Path) -> ContextMenu {
    let [file, folder, terminal, gone, copied, shown] = std::array::from_fn(|_| root.to_path_buf());
    let menu = menu
        .entry("New file", Some(IconName::FilePlus), move |window, cx| {
            create(file.clone(), false, window, cx)
        })
        .entry(
            "New folder",
            Some(IconName::FolderPlus),
            move |window, cx| create(folder.clone(), true, window, cx),
        );
    actions::project_menu(menu, root, root)
        .separator()
        .entry(
            "Open terminal here",
            Some(IconName::Terminal),
            move |window, cx| {
                let path = terminal.clone();
                act(window, cx, move |workspace, window, cx| {
                    workspace.open_terminal_at(path, window, cx)
                })
            },
        )
        .entry("Copy path", Some(IconName::Copy), move |_, cx| {
            actions::copy(copied.to_string_lossy().into_owned(), cx)
        })
        .entry(
            "Show in the file manager",
            Some(IconName::FolderOpen),
            move |_, _| crate::os::reveal(&shown),
        )
        .separator()
        .action(
            "Add another project…",
            Some(IconName::FolderPlus),
            Box::new(workspace::AddFolder),
        )
        .entry(
            "Close this project",
            Some(IconName::Close),
            move |window, cx| {
                let path = gone.clone();
                act(window, cx, move |workspace, window, cx| {
                    workspace.remove_folder(path, window, cx)
                })
            },
        )
}

fn end_menu(
    menu: ContextMenu,
    row: &Row,
    relative: String,
    ai: bool,
    add: impl Fn(&mut Window, &mut App) + 'static,
) -> ContextMenu {
    let path = row.path.clone();
    let menu = if ai && !row.folder {
        menu.entry("Add to chat", Some(IconName::Sparkles), add)
    } else {
        menu
    };
    let (whole, short, shown) = (
        path.to_string_lossy().into_owned(),
        relative.clone(),
        path.clone(),
    );
    let (name, folder) = (row.name.to_string(), row.folder);
    let (twin, renamed, deleted, gone) = (path.clone(), path.clone(), path.clone(), path.clone());
    menu.separator()
        .entry("Copy path", Some(IconName::Copy), move |_, cx| {
            actions::copy(whole.clone(), cx)
        })
        .entry("Copy relative path", Some(IconName::Copy), move |_, cx| {
            actions::copy(short.clone(), cx)
        })
        .entry(
            "Show in the file manager",
            Some(IconName::FolderOpen),
            move |_, _| crate::os::reveal(&shown),
        )
        .separator()
        .entry("Duplicate", Some(IconName::Copy), move |window, cx| {
            duplicate(&twin, window, cx)
        })
        .entry("Rename", Some(IconName::Pencil), move |window, cx| {
            rename(renamed.clone(), window, cx)
        })
        .entry(
            "Change icon…",
            Some(IconName::Palette),
            move |window, cx| settings::icons::change(name.clone(), folder, window, cx),
        )
        .separator()
        .item(
            ContextMenuItem::new("Move to trash")
                .icon(IconName::Trash)
                .danger()
                .on_click(move |window, cx| trash(deleted.clone(), window, cx)),
        )
        .item(
            ContextMenuItem::new("Delete permanently")
                .icon(IconName::XCircle)
                .danger()
                .on_click(move |window, cx| delete_forever(gone.clone(), window, cx)),
        )
}

pub fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    if !from.is_dir() {
        return std::fs::copy(from, to).map(|_| ());
    }
    std::fs::create_dir(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        copy_tree(&entry.path(), &to.join(entry.file_name()))?;
    }
    Ok(())
}

pub fn duplicate(path: &Path, window: &mut Window, cx: &mut App) {
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let (stem, end) = if path.is_dir() {
        (name.as_str(), "")
    } else {
        name[1..]
            .find('.')
            .map_or((name.as_str(), ""), |at| name.split_at(at + 1))
    };
    let target = (1..)
        .map(|count| {
            path.with_file_name(format!(
                "{stem} copy{}{end}",
                if count > 1 {
                    format!(" {count}")
                } else {
                    String::new()
                }
            ))
        })
        .find(|target| !target.exists());
    let outcome = target.map_or(Ok(()), |target| copy_tree(path, &target));
    act(window, cx, move |workspace, _, cx| {
        if let Err(error) = outcome {
            workspace.toast(format!("{name}: {error}"), true, cx);
        }
        workspace.refresh_files(cx);
    });
}

pub fn home(path: &Path) -> PathBuf {
    path.parent().unwrap_or(path).into()
}

pub fn create(parent: PathBuf, folder: bool, window: &mut Window, cx: &mut App) {
    act(window, cx, move |workspace, window, cx| {
        let label = if folder {
            "Name of the new folder"
        } else {
            "Name of the new file"
        };
        workspace.ask(label, "", window, cx, move |name, workspace, window, cx| {
            let path = parent.join(&name);
            let made = if folder {
                std::fs::create_dir_all(&path)
            } else {
                path.parent()
                    .map_or(Ok(()), std::fs::create_dir_all)
                    .and_then(|_| std::fs::File::create_new(&path).map(|_| ()))
            };
            match made {
                Ok(()) if folder => workspace.refresh_files(cx),
                Ok(()) => {
                    workspace.refresh_files(cx);
                    workspace.open(path, None, window, cx);
                }
                Err(error) => {
                    workspace.toast(format!("{name} could not be created: {error}"), true, cx)
                }
            }
        });
    });
}

pub fn rename(path: PathBuf, window: &mut Window, cx: &mut App) {
    act(window, cx, move |workspace, window, cx| {
        let old = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        workspace.ask(
            "New name",
            &old,
            window,
            cx,
            move |name, workspace, window, cx| {
                let target = path.with_file_name(&name);
                if target.exists() {
                    workspace.toast(format!("{name} already exists"), true, cx);
                    return;
                }
                shift(path.clone(), target, workspace, window, cx);
            },
        );
    });
}

fn shift(
    from: PathBuf,
    to: PathBuf,
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let done = workspace.move_path(from, to, false, window, cx);
    cx.spawn(async move |workspace, cx| {
        if let Err(error) = done.await {
            workspace
                .update(cx, |workspace, cx| workspace.toast(error, true, cx))
                .ok();
        }
    })
    .detach();
}

fn drop_into(path: PathBuf, folder: &Path, window: &mut Window, cx: &mut App) {
    let Some(name) = path.file_name() else {
        return;
    };
    let target = folder.join(name);
    if target == path || folder.starts_with(&path) {
        return;
    }
    let answer = window.prompt(
        PromptLevel::Info,
        &format!(
            "Move “{}” to “{}”?",
            name.to_string_lossy(),
            folder.file_name().unwrap_or_default().to_string_lossy()
        ),
        Some("The imports that point to it are updated when the language server knows how."),
        &["Move", "Cancel"],
        cx,
    );
    window
        .spawn(cx, async move |cx| {
            if answer.await == Ok(0) {
                cx.update(|window, cx| {
                    act(window, cx, move |workspace: &mut Workspace, window, cx| {
                        shift(path, target, workspace, window, cx)
                    })
                })
                .ok();
            }
        })
        .detach();
}

fn delete_forever(path: PathBuf, window: &mut Window, cx: &mut App) {
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let folder = std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_dir());
    let detail = if folder {
        "The folder and everything inside it will be gone. This cannot be undone."
    } else {
        "It will not go to the trash. This cannot be undone."
    };
    let answer = window.prompt(
        PromptLevel::Critical,
        &format!("Delete “{name}” permanently?"),
        Some(detail),
        &["Delete permanently", "Cancel"],
        cx,
    );
    window
        .spawn(cx, async move |cx| {
            if answer.await != Ok(0) {
                return;
            }
            let removed = cx
                .background_executor()
                .spawn(async move {
                    if folder {
                        std::fs::remove_dir_all(&path)
                    } else {
                        std::fs::remove_file(&path)
                    }
                })
                .await;
            cx.update(|window, cx| {
                act(window, cx, move |workspace: &mut Workspace, _, cx| {
                    if let Err(error) = removed {
                        workspace.toast(format!("{name} was not deleted: {error}"), true, cx);
                    }
                    workspace.refresh_files(cx);
                })
            })
            .ok();
        })
        .detach();
}

pub fn trash(path: PathBuf, window: &mut Window, cx: &mut App) {
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let answer = window.prompt(
        PromptLevel::Warning,
        &format!("Move “{name}” to the trash?"),
        None,
        &["Move to trash", "Cancel"],
        cx,
    );
    window
        .spawn(cx, async move |cx| {
            if answer.await != Ok(0) {
                return;
            }
            let moved = cx
                .background_executor()
                .spawn(async move { crate::os::trash(&path) })
                .await;
            cx.update(|window, cx| {
                act(window, cx, move |workspace: &mut Workspace, _, cx| {
                    if let Err(error) = moved {
                        workspace.toast(
                            format!("{name} was not moved to the trash: {error}"),
                            true,
                            cx,
                        );
                    }
                    workspace.refresh_files(cx);
                })
            })
            .ok();
        })
        .detach();
}

impl Render for Explorer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let place = self.selected.as_ref().and_then(|path| self.root_of(path));
        let Some(root) = place.or_else(|| Some(self.folders.first()?.0.clone())) else {
            return div().size_full().child(
                EmptyState::new(
                    IconName::FolderOpen,
                    "No folder open",
                    "Open a project to browse its files.",
                )
                .action(
                    Button::new("open-folder", "Open folder")
                        .icon(IconName::FolderOpen)
                        .style(ButtonStyle::Filled)
                        .on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(workspace::OpenFolder), cx)
                        }),
                ),
            );
        };
        let name = if self.folders.len() > 1 {
            "EXPLORER".into()
        } else {
            root.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_uppercase()
        };
        let (file_root, folder_root) = (root.to_path_buf(), root.to_path_buf());
        v_flex()
            .size_full()
            .key_context("Explorer")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &Confirm, window, cx| {
                if let Some(row) = this.current() {
                    this.activate(&row, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Expand, _, cx| {
                if let Some(row) = this.current().filter(|row| row.folder) {
                    this.toggle(&row.path, Some(true), cx);
                }
            }))
            .on_action(cx.listener(|this, _: &Collapse, _, cx| {
                let Some(row) = this.current() else {
                    return;
                };
                if row.folder && this.expanded.contains(&row.path) {
                    this.toggle(&row.path, Some(false), cx);
                } else if let Some(parent) = row
                    .path
                    .parent()
                    .filter(|parent| this.rows.iter().any(|row| row.path == **parent))
                {
                    this.select(parent.to_path_buf(), cx);
                }
            }))
            .on_action(cx.listener(|this, _: &DeletePath, window, cx| {
                if let Some(row) = this.current().filter(|row| !this.is_root(&row.path)) {
                    trash(row.path, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &DeleteForever, window, cx| {
                if let Some(row) = this.current().filter(|row| !this.is_root(&row.path)) {
                    delete_forever(row.path, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &RenamePath, window, cx| {
                if let Some(row) = this.current().filter(|row| !this.is_root(&row.path)) {
                    rename(row.path, window, cx);
                }
            }))
            .child(
                SectionHeader::new(name)
                    .action(
                        IconButton::new("explorer-file", IconName::FilePlus)
                            .size(ButtonSize::Compact)
                            .tooltip("New file")
                            .on_click(move |_, window, cx| {
                                create(file_root.clone(), false, window, cx)
                            }),
                    )
                    .action(
                        IconButton::new("explorer-folder", IconName::FolderPlus)
                            .size(ButtonSize::Compact)
                            .tooltip("New folder")
                            .on_click(move |_, window, cx| {
                                create(folder_root.clone(), true, window, cx)
                            }),
                    )
                    .when(self.open.is_some(), |this| {
                        this.action(
                            IconButton::new("explorer-open", IconName::Target)
                                .size(ButtonSize::Compact)
                                .tooltip_with_action(
                                    "Show the open file",
                                    &workspace::RevealActive,
                                    cx,
                                )
                                .on_click(cx.listener(|this, _, _, cx| this.show_open(cx))),
                        )
                    })
                    .action(
                        IconButton::new("explorer-refresh", IconName::Refresh)
                            .size(ButtonSize::Compact)
                            .tooltip("Refresh")
                            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                    )
                    .action(
                        IconButton::new("explorer-collapse", IconName::Minimize2)
                            .size(ButtonSize::Compact)
                            .tooltip("Collapse all")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.expanded.clear();
                                this.refresh(cx);
                            })),
                    ),
            )
            .child(
                uniform_list(
                    "explorer-rows",
                    self.rows.len(),
                    cx.processor(|this, range: Range<usize>, _, cx| this.render_rows(range, cx)),
                )
                .track_scroll(self.scroll.clone())
                .size_full()
                .px_1p5()
                .pb_2()
                .into_any_element()
                .with_bar("explorer-bar", &self.scroll),
            )
    }
}
