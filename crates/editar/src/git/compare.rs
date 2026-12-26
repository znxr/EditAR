use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    path::PathBuf,
};

use gpui::{FocusHandle, Focusable, Subscription, UniformListScrollHandle, uniform_list};
use serde_json::{Value, json};
use ui::{
    EmptyState, ListItem, SectionHeader,
    menu::{Confirm, SelectNext, SelectPrevious},
    prelude::*,
};

use crate::{
    explorer::file_icon,
    git::diff::Side,
    git::{self, Git, GitEvent},
    palette::Item as Entry,
    settings,
    workspace::act,
};

#[derive(Clone, PartialEq, Debug)]
pub struct File {
    pub path: String,
    pub old: String,
    pub status: char,
    pub added: usize,
    pub removed: usize,
}

pub fn parse(names: &str, counts: &str, untracked: &str) -> Vec<File> {
    let counts = git::parse_numstat(counts);
    let mut records = names.split('\0');
    let mut out = Vec::new();
    while let Some(status) = records.next().filter(|status| !status.is_empty()) {
        let letter = status.chars().next().unwrap_or('M');
        let Some(old) = records.next() else {
            break;
        };
        let path = if matches!(letter, 'R' | 'C') {
            records.next().unwrap_or(old)
        } else {
            old
        };
        let (added, removed) = counts.get(path).copied().unwrap_or_default();
        out.push(File {
            path: path.into(),
            old: old.into(),
            status: letter,
            added,
            removed,
        });
    }
    out.extend(
        untracked
            .split('\0')
            .filter(|path| !path.is_empty())
            .map(|path| File {
                path: path.into(),
                old: path.into(),
                status: 'U',
                added: 0,
                removed: 0,
            }),
    );
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out.dedup_by(|a, b| a.path == b.path);
    out
}

#[derive(Clone)]
enum Row {
    Folder {
        path: String,
        name: String,
        depth: usize,
        count: usize,
    },
    File(File, usize),
}

fn tree(files: &[File], closed: &HashSet<String>) -> Vec<Row> {
    fn walk(
        files: &[File],
        prefix: &str,
        depth: usize,
        closed: &HashSet<String>,
        out: &mut Vec<Row>,
    ) {
        let mut at = 0;
        let mut plain = Vec::new();
        while at < files.len() {
            let rest = &files[at].path[prefix.len()..];
            let Some((folder, _)) = rest.split_once('/') else {
                plain.push(files[at].clone());
                at += 1;
                continue;
            };
            let mut path = format!("{prefix}{folder}/");
            let end = at
                + files[at..]
                    .iter()
                    .take_while(|file| file.path.starts_with(&path))
                    .count();
            let group = &files[at..end];
            while let Some((next, _)) = group[0].path[path.len()..].split_once('/') {
                let deeper = format!("{path}{next}/");
                if !group.iter().all(|file| file.path.starts_with(&deeper)) {
                    break;
                }
                path = deeper;
            }
            let name = path[prefix.len()..path.len() - 1].to_string();
            out.push(Row::Folder {
                path: path.clone(),
                name,
                depth,
                count: group.len(),
            });
            if !closed.contains(&path) {
                walk(group, &path, depth + 1, closed, out);
            }
            at = end;
        }
        out.extend(plain.into_iter().map(|file| Row::File(file, depth)));
    }
    let mut out = Vec::new();
    walk(files, "", 0, closed, &mut out);
    out
}

struct Loaded {
    from: String,
    files: Vec<File>,
    ahead: usize,
    behind: usize,
}

fn load(
    root: &std::path::Path,
    base: Option<String>,
    fork: bool,
) -> Result<(String, Loaded), String> {
    let exists = |name: &str| {
        git::run(
            root,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{name}^{{commit}}"),
            ],
        )
        .is_ok()
    };
    let base = match base.filter(|base| exists(base)) {
        Some(base) => base,
        None => {
            let head = git::run(
                root,
                &[
                    "symbolic-ref",
                    "--quiet",
                    "--short",
                    "refs/remotes/origin/HEAD",
                ],
            )
            .map(|name| name.trim().to_string());
            let names = [
                "origin/main",
                "origin/master",
                "origin/develop",
                "main",
                "master",
                "develop",
            ];
            head.ok()
                .filter(|name| exists(name))
                .or_else(|| {
                    names
                        .iter()
                        .find(|name| exists(name))
                        .map(|name| name.to_string())
                })
                .ok_or("Choose a branch to compare with")?
        }
    };
    let from = if fork {
        git::run(root, &["merge-base", &base, "HEAD"]).map(|hash| hash.trim().to_string())
    } else {
        git::run(root, &["rev-parse", &format!("{base}^{{commit}}")])
            .map(|hash| hash.trim().to_string())
    };
    let from = from.map_err(|_| format!("{base} shares no history with this branch"))?;
    let (names, counts, untracked, sides) = std::thread::scope(|scope| {
        let names =
            scope.spawn(|| git::run(root, &["diff", "--name-status", "-z", "-M", &from, "--"]));
        let counts =
            scope.spawn(|| git::run(root, &["diff", "--numstat", "-z", "-M", &from, "--"]));
        let untracked = scope.spawn(|| {
            git::run(
                root,
                &[
                    "ls-files",
                    "--others",
                    "--exclude-standard",
                    "-z",
                    "--full-name",
                    ":/",
                ],
            )
            .or_else(|_| git::run(root, &["ls-files", "--others", "--exclude-standard", "-z"]))
        });
        let sides = git::run(
            root,
            &[
                "rev-list",
                "--left-right",
                "--count",
                &format!("{base}...HEAD"),
            ],
        );
        (names.join(), counts.join(), untracked.join(), sides)
    });
    let names = names.map_err(|_| "Git stopped")??;
    let counts = counts.map_err(|_| "Git stopped")?.unwrap_or_default();
    let untracked = untracked.map_err(|_| "Git stopped")?.unwrap_or_default();
    let sides = sides.unwrap_or_default();
    let mut sides = sides
        .split_whitespace()
        .map(|count| count.parse().unwrap_or(0));
    let (behind, ahead) = (sides.next().unwrap_or(0), sides.next().unwrap_or(0));
    Ok((
        base,
        Loaded {
            from,
            files: parse(&names, &counts, &untracked),
            ahead,
            behind,
        },
    ))
}

pub struct ComparePanel {
    git: Entity<Git>,
    base: Option<String>,
    fork: bool,
    flat: bool,
    loaded: Option<Result<Loaded, SharedString>>,
    seen: HashMap<String, (usize, usize)>,
    closed: HashSet<String>,
    rows: Vec<Row>,
    selected: Option<String>,
    filter: Entity<TextInput>,
    pub visible: bool,
    generation: usize,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    _subscriptions: [Subscription; 2],
}

impl Focusable for ComparePanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ComparePanel {
    pub fn new(git: Entity<Git>, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("Filter files")
                .icon(IconName::Search)
                .compact()
        });
        let subscriptions = [
            cx.subscribe(&git, |this, _, event, cx| {
                if matches!(event, GitEvent::Changed) && this.visible {
                    this.refresh(cx);
                }
            }),
            cx.subscribe(&filter, |this, _, _, cx| this.lay_out(cx)),
        ];
        Self {
            git,
            base: None,
            fork: true,
            flat: false,
            loaded: None,
            seen: HashMap::new(),
            closed: HashSet::new(),
            rows: Vec::new(),
            selected: None,
            filter,
            visible: false,
            generation: 0,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle().tab_stop(true),
            _subscriptions: subscriptions,
        }
    }

    fn key(&self, cx: &App) -> Option<String> {
        self.git
            .read(cx)
            .root
            .as_ref()
            .map(|root| root.to_string_lossy().into_owned())
    }

    pub fn show(&mut self, cx: &mut Context<Self>) {
        self.visible = true;
        if self.loaded.is_none()
            && let Some(key) = self.key(cx)
        {
            let saved = settings::state()["compare"][&key].clone();
            self.base = saved["base"].as_str().map(str::to_string);
            self.fork = saved["fork"] != json!(false);
            self.flat = saved["flat"] == json!(true);
            let pair =
                |value: &Value| Some((value[0].as_u64()? as usize, value[1].as_u64()? as usize));
            self.seen = saved["seen"]
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(path, value)| Some((path.clone(), pair(value)?)))
                .collect();
        }
        self.refresh(cx);
    }

    fn remember(&self, cx: &App) {
        let Some(key) = self.key(cx) else {
            return;
        };
        let seen: serde_json::Map<_, _> = self
            .seen
            .iter()
            .map(|(path, (added, removed))| (path.clone(), json!([added, removed])))
            .collect();
        let (base, fork, flat) = (self.base.clone(), self.fork, self.flat);
        settings::update_state(|state| {
            if !state["compare"].is_object() {
                state["compare"] = json!({});
            }
            state["compare"][key] =
                json!({ "base": base, "fork": fork, "flat": flat, "seen": seen });
        });
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.git.read(cx).root.clone() else {
            self.loaded = Some(Err("This folder is not a Git repository".into()));
            cx.notify();
            return;
        };
        self.generation += 1;
        let generation = self.generation;
        let (base, fork) = (self.base.clone(), self.fork);
        let work = git::query(cx, move || load(&root, base, fork));
        cx.spawn(async move |this, cx| {
            let outcome = work.await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.loaded = Some(match outcome {
                    Ok((base, loaded)) => {
                        this.base = Some(base);
                        this.seen.retain(|path, counts| {
                            loaded.files.iter().any(|file| {
                                file.path == *path && (file.added, file.removed) == *counts
                            })
                        });
                        Ok(loaded)
                    }
                    Err(error) => Err(error.into()),
                });
                this.lay_out(cx);
            })
            .ok();
        })
        .detach();
    }

    fn lay_out(&mut self, cx: &mut Context<Self>) {
        let query = self.filter.read(cx).text().trim().to_lowercase();
        let files: Vec<File> = match &self.loaded {
            Some(Ok(loaded)) => loaded
                .files
                .iter()
                .filter(|file| file.path.to_lowercase().contains(&query))
                .cloned()
                .collect(),
            _ => Vec::new(),
        };
        self.rows = if self.flat {
            files.into_iter().map(|file| Row::File(file, 0)).collect()
        } else {
            tree(&files, &self.closed)
        };
        cx.notify();
    }

    pub fn set_base(&mut self, base: String, cx: &mut Context<Self>) {
        self.base = Some(base);
        self.seen.clear();
        self.remember(cx);
        self.refresh(cx);
    }

    fn open(&mut self, file: &File, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(Ok(loaded)), Some(root)) = (&self.loaded, self.git.read(cx).root.clone()) else {
            return;
        };
        self.selected = Some(file.path.clone());
        let left = if matches!(file.status, 'A' | 'U') {
            Side::Empty
        } else {
            Side::Object(format!("{}:{}", loaded.from, file.old))
        };
        let path: PathBuf = root.join(&file.path);
        let right = if file.status == 'D' {
            Side::Empty
        } else {
            Side::Disk(path.clone())
        };
        let note = self.base.clone().unwrap_or_default();
        act(window, cx, move |workspace, window, cx| {
            workspace.open_diff(path, &note, left, right, window, cx)
        });
        cx.notify();
    }

    fn step(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let files: Vec<File> = self
            .rows
            .iter()
            .filter_map(|row| {
                if let Row::File(file, _) = row {
                    Some(file.clone())
                } else {
                    None
                }
            })
            .collect();
        if files.is_empty() {
            return;
        }
        let at = self
            .selected
            .as_ref()
            .and_then(|path| files.iter().position(|file| file.path == *path));
        let next = at.map_or(0, |at| {
            (at as isize + by).clamp(0, files.len() as isize - 1) as usize
        });
        self.open(&files[next].clone(), window, cx);
        let focus = self.focus.clone();
        act(window, cx, move |_, window, _| window.focus(&focus));
        if let Some(row) = self
            .rows
            .iter()
            .position(|row| matches!(row, Row::File(file, _) if file.path == files[next].path))
        {
            self.scroll
                .scroll_to_item(row, gpui::ScrollStrategy::Center);
        }
    }

    fn mark(&mut self, file: &File, cx: &mut Context<Self>) {
        if self.seen.remove(&file.path).is_none() {
            self.seen
                .insert(file.path.clone(), (file.added, file.removed));
        }
        self.remember(cx);
        cx.notify();
    }

    pub fn pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.git.read(cx).root.clone() else {
            return;
        };
        let format =
            "--format=%(refname:short)%1f%(committerdate:relative)%1f%(subject)%1f%(refname)";
        let found = git::query(cx, move || {
            git::run(
                &root,
                &[
                    "for-each-ref",
                    "--sort=-committerdate",
                    format,
                    "refs/heads",
                    "refs/remotes",
                    "refs/tags",
                ],
            )
        });
        let weak = cx.weak_entity();
        cx.spawn_in(window, async move |_, cx| {
            let found = found.await.unwrap_or_default();
            cx.update(|window, cx| {
                act(window, cx, move |workspace, window, cx| {
                    let entries = found.lines().filter_map(|line| {
                        let fields: Vec<&str> = line.split('\x1f').collect();
                        let [name, date, subject, full] = fields[..] else {
                            return None;
                        };
                        if full.ends_with("/HEAD") {
                            return None;
                        }
                        let icon = if full.starts_with("refs/tags") {
                            IconName::Tag
                        } else if full.starts_with("refs/remotes") {
                            IconName::Globe
                        } else {
                            IconName::GitBranch
                        };
                        let (weak, chosen) = (weak.clone(), name.to_string());
                        Some(Entry::new(
                            icon,
                            name.to_string(),
                            format!("{date}  {subject}"),
                            move |_, _, cx| {
                                weak.update(cx, |this, cx| this.set_base(chosen.clone(), cx))
                                    .ok();
                            },
                        ))
                    });
                    workspace.pick(
                        "Compare this branch with".into(),
                        entries.collect(),
                        window,
                        cx,
                    );
                });
            })
            .ok();
        })
        .detach();
    }

    fn render_row(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        match self.rows[ix].clone() {
            Row::Folder {
                path,
                name,
                depth,
                count,
            } => {
                let open = !self.closed.contains(&path);
                ListItem::new(("compare-folder", ix))
                    .skip_focus()
                    .depth(depth)
                    .toggle(Some(open))
                    .start_slot(
                        Icon::new(if open {
                            IconName::FolderOpen
                        } else {
                            IconName::Folder
                        })
                        .size(IconSize::Small)
                        .color(Color::Muted),
                    )
                    .child(Label::new(name).color(Color::Muted).truncate())
                    .end_slot(
                        Label::new(count.to_string())
                            .size(LabelSize::XSmall)
                            .color(Color::Placeholder),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.closed.remove(&path) {
                            this.closed.insert(path.clone());
                        }
                        this.lay_out(cx);
                    }))
                    .into_any_element()
            }
            Row::File(file, depth) => {
                let (folder, name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
                let (icon, color) = file_icon(name);
                let seen = self.seen.contains_key(&file.path);
                let mark = match file.status {
                    'A' | 'U' => Color::Success,
                    'D' => Color::Danger,
                    'R' | 'C' => Color::Info,
                    _ => Color::Warning,
                };
                let count = |text: String, color: Color| {
                    Label::new(text).size(LabelSize::XSmall).color(color).mono()
                };
                let (clicked, marked, menu_of) = (file.clone(), file.clone(), file.clone());
                let weak = cx.entity().downgrade();
                let root = self.git.read(cx).root.clone();
                let from = match &self.loaded {
                    Some(Ok(loaded)) => loaded.from.clone(),
                    _ => String::new(),
                };
                ListItem::new(("compare-file", ix))
                    .skip_focus()
                    .depth(depth)
                    .selected(self.selected.as_ref() == Some(&file.path))
                    .in_list(&self.focus)
                    .start_slot(Icon::new(icon).size(IconSize::Small).color(if seen {
                        Color::Disabled
                    } else {
                        color
                    }))
                    .child(Label::new(name.to_string()).truncate().color(if seen {
                        Color::Disabled
                    } else {
                        Color::Default
                    }))
                    .when(self.flat && !folder.is_empty(), |this| {
                        this.child(
                            div().min_w_0().child(
                                Label::new(folder.to_string())
                                    .size(LabelSize::XSmall)
                                    .color(Color::Placeholder)
                                    .truncate(),
                            ),
                        )
                    })
                    .end_slot(
                        h_flex()
                            .gap_1()
                            .when(file.added > 0, |this| {
                                this.child(count(format!("+{}", file.added), Color::Success))
                            })
                            .when(file.removed > 0, |this| {
                                this.child(count(format!("−{}", file.removed), Color::Danger))
                            })
                            .child(count(file.status.to_string(), mark))
                            .child(
                                div()
                                    .id(("compare-seen", ix))
                                    .size(rems_from_px(15.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_sm()
                                    .border_1()
                                    .border_color(if seen {
                                        colors.accent
                                    } else {
                                        colors.text_disabled
                                    })
                                    .when(seen, |this| {
                                        this.bg(colors.accent).child(
                                            Icon::new(IconName::Check)
                                                .size(IconSize::XSmall)
                                                .color(Color::OnAccent),
                                        )
                                    })
                                    .tooltip(Tooltip::text(if seen {
                                        "Reviewed"
                                    } else {
                                        "Mark as reviewed"
                                    }))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.mark(&marked, cx)
                                    })),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        window.focus(&this.focus);
                        this.open(&clicked, window, cx)
                    }))
                    .context_menu(move |menu, _, _| {
                        let Some(root) = root.clone() else {
                            return menu;
                        };
                        let path = root.join(&menu_of.path);
                        let (opened, copied, history) =
                            (path.clone(), menu_of.path.clone(), path.clone());
                        let menu = menu
                            .entry("Open file", Some(IconName::FileCode), move |window, cx| {
                                let path = opened.clone();
                                act(window, cx, move |workspace, window, cx| {
                                    workspace.open(path, None, window, cx)
                                })
                            })
                            .entry(
                                "File history",
                                Some(IconName::History),
                                move |window, cx| {
                                    let path = history.clone();
                                    act(window, cx, move |workspace, window, cx| {
                                        workspace.open_graph(Some(path), window, cx)
                                    })
                                },
                            )
                            .entry("Copy path", Some(IconName::Copy), move |_, cx| {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                    copied.clone(),
                                ))
                            });
                        if matches!(menu_of.status, 'A' | 'U') {
                            return menu;
                        }
                        let (restored, from, weak) =
                            (menu_of.old.clone(), from.clone(), weak.clone());
                        menu.separator().item(
                            ContextMenuItem::new("Restore the version of the other branch…")
                                .icon(IconName::Undo)
                                .danger()
                                .on_click(move |window, cx| {
                                    let answer = window.prompt(
                                        gpui::PromptLevel::Warning,
                                        &format!("Replace {restored} with the other version?"),
                                        Some("Your version of this file is overwritten."),
                                        &["Replace", "Cancel"],
                                        cx,
                                    );
                                    let (weak, command) = (
                                        weak.clone(),
                                        git::args(&["restore", "--source", &from, "--", &restored]),
                                    );
                                    cx.spawn(async move |cx| {
                                        if answer.await == Ok(0) {
                                            weak.update(cx, |this, cx| {
                                                this.git.update(cx, |git, cx| {
                                                    git.act("File restored", vec![command], cx)
                                                })
                                            })
                                            .ok();
                                        }
                                    })
                                    .detach();
                                }),
                        )
                    })
                    .into_any_element()
            }
        }
    }
}

impl Render for ComparePanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let head = self.git.read(cx).status.branch.clone();
        let (files, added, removed, ahead, behind) = match &self.loaded {
            Some(Ok(loaded)) => (
                loaded.files.len(),
                loaded.files.iter().map(|file| file.added).sum::<usize>(),
                loaded.files.iter().map(|file| file.removed).sum::<usize>(),
                loaded.ahead,
                loaded.behind,
            ),
            _ => (0, 0, 0, 0, 0),
        };
        let small =
            |text: String, color: Color| Label::new(text).size(LabelSize::XSmall).color(color);
        let count = self.rows.len();
        let reviewed = self.seen.len();
        let icon =
            |id: &'static str, icon: IconName| IconButton::new(id, icon).size(ButtonSize::Compact);
        v_flex()
            .size_full()
            .key_context("ComparePanel")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &crate::editor::Find, window, cx| {
                this.filter.read(cx).focus(window)
            }))
            .on_action(cx.listener(|this, _: &SelectNext, window, cx| this.step(1, window, cx)))
            .on_action(
                cx.listener(|this, _: &SelectPrevious, window, cx| this.step(-1, window, cx)),
            )
            .on_action(cx.listener(|this, _: &Confirm, _, cx| {
                let file = this.rows.iter().find_map(|row| match row {
                    Row::File(file, _) if Some(&file.path) == this.selected.as_ref() => {
                        Some(file.clone())
                    }
                    _ => None,
                });
                if let Some(file) = file {
                    this.mark(&file, cx);
                }
            }))
            .child(
                SectionHeader::new("COMPARE")
                    .action(
                        icon(
                            "compare-flat",
                            if self.flat {
                                IconName::ListTree
                            } else {
                                IconName::List
                            },
                        )
                        .tooltip(if self.flat {
                            "Show as a tree"
                        } else {
                            "Show as a list"
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.flat = !this.flat;
                            this.remember(cx);
                            this.lay_out(cx);
                        })),
                    )
                    .action(
                        icon("compare-refresh", IconName::Refresh)
                            .tooltip("Refresh")
                            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                    ),
            )
            .child(
                v_flex()
                    .flex_none()
                    .w_full()
                    .px_3()
                    .pb_2()
                    .gap_2()
                    .child(
                        Button::new(
                            "compare-base",
                            self.base.clone().unwrap_or("Choose a branch".into()),
                        )
                        .icon(IconName::GitBranch)
                        .end_icon(IconName::ChevronDown)
                        .full_width()
                        .tooltip("Change what to compare with")
                        .on_click(cx.listener(|this, _, window, cx| this.pick(window, cx))),
                    )
                    .child(
                        SegmentedControl::new("compare-mode")
                            .option("My changes", None)
                            .option("Everything", None)
                            .selected(!self.fork as usize)
                            .size(ButtonSize::Compact)
                            .full_width()
                            .on_select(cx.processor(|this, ix: usize, _, cx| {
                                this.fork = ix == 0;
                                this.remember(cx);
                                this.refresh(cx);
                            })),
                    )
                    .when(files > 0, |this| {
                        this.child(
                            h_flex()
                                .w_full()
                                .gap_2()
                                .child(small(format!("{files} files"), Color::Muted))
                                .child(small(format!("+{added}"), Color::Success).mono())
                                .child(small(format!("−{removed}"), Color::Danger).mono())
                                .child(div().flex_1())
                                .child(small(format!("{ahead}↑ {behind}↓"), Color::Placeholder)),
                        )
                        .child(
                            h_flex()
                                .w_full()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_1()
                                        .h(rems_from_px(4.))
                                        .rounded_full()
                                        .bg(colors.element)
                                        .child(
                                            div()
                                                .h_full()
                                                .rounded_full()
                                                .bg(colors.accent)
                                                .w(relative(reviewed as f32 / files as f32)),
                                        ),
                                )
                                .child(small(
                                    format!("{reviewed}/{files} reviewed"),
                                    Color::Placeholder,
                                )),
                        )
                        .child(self.filter.clone())
                    }),
            )
            .child(match &self.loaded {
                None => div()
                    .flex_1()
                    .child(EmptyState::new(IconName::GitCompare, "Comparing…", ""))
                    .into_any_element(),
                Some(Err(error)) => div()
                    .flex_1()
                    .child(EmptyState::new(
                        IconName::GitCompare,
                        "Nothing to compare",
                        error.clone(),
                    ))
                    .into_any_element(),
                Some(Ok(_)) if files == 0 => div()
                    .flex_1()
                    .child(EmptyState::new(
                        IconName::CheckCircle,
                        "No differences",
                        format!("{head} has the same files."),
                    ))
                    .into_any_element(),
                Some(Ok(_)) => div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        uniform_list(
                            "compare-rows",
                            count,
                            cx.processor(|this, range: Range<usize>, _, cx| {
                                range.map(|ix| this.render_row(ix, cx)).collect::<Vec<_>>()
                            }),
                        )
                        .track_scroll(self.scroll.clone())
                        .size_full()
                        .px_1p5()
                        .pb_2(),
                    )
                    .child(Scrollbar::new(
                        "compare-scroll",
                        self.scroll.0.borrow().base_handle.clone(),
                    ))
                    .into_any_element(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_tree() {
        let files = parse(
            "M\0app/Http/A.php\0R090\0app/Http/Old.php\0app/Http/B.php\0D\0x.txt\0",
            "3\t1\tapp/Http/A.php\0",
            "app/New.php\0",
        );
        assert_eq!(
            files
                .iter()
                .map(|file| (file.path.as_str(), file.status))
                .collect::<Vec<_>>(),
            [
                ("app/Http/A.php", 'M'),
                ("app/Http/B.php", 'R'),
                ("app/New.php", 'U'),
                ("x.txt", 'D')
            ]
        );
        assert_eq!(
            (files[0].added, files[0].removed, files[1].old.as_str()),
            (3, 1, "app/Http/Old.php")
        );
        let shown = |closed: &[&str]| {
            tree(
                &files,
                &closed.iter().map(|path| path.to_string()).collect(),
            )
            .iter()
            .map(|row| match row {
                Row::Folder {
                    name, depth, count, ..
                } => format!("{depth}{name}/{count}"),
                Row::File(file, depth) => format!("{depth}{}", file.path),
            })
            .collect::<Vec<_>>()
        };
        assert_eq!(
            shown(&[]),
            [
                "0app/3",
                "1Http/2",
                "2app/Http/A.php",
                "2app/Http/B.php",
                "1app/New.php",
                "0x.txt"
            ]
        );
        assert_eq!(shown(&["app/"]), ["0app/3", "0x.txt"]);
    }
}
