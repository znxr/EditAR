use std::{
    ops::Range,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use gpui::{
    FocusHandle, Focusable, HighlightStyle, Subscription, Task, UniformListScrollHandle,
    uniform_list,
};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use regex::Regex;
use ui::{Clipped, CountBadge, EmptyState, ListItem, SectionHeader, WithBar, prelude::*};

use crate::{
    editor::{self, excerpts::Wanted, shape::Shape, syntax::Lang},
    git,
    workspace::{EditResults, Target, act},
};

const MAX_MATCHES: usize = 5_000;
const MAX_FILE: u64 = 4_000_000;

#[derive(Clone)]
pub enum Finder {
    Text(Regex),
    Shape(Arc<Shape>),
}

impl Finder {
    pub fn find(&self, path: &Path, text: &str) -> Vec<Range<usize>> {
        match self {
            Self::Text(pattern) => {
                let hits = pattern.find_iter(text).map(|hit| hit.range());
                hits.filter(|hit| !hit.is_empty()).collect()
            }
            Self::Shape(shape) => shape.find(text, Lang::for_path(path).comment),
        }
    }

    pub fn change(&self, path: &Path, text: &str, with: &str) -> String {
        match self {
            Self::Text(pattern) => pattern.replace_all(text, with).into_owned(),
            Self::Shape(shape) => shape.rewrite(text, Lang::for_path(path).comment, with),
        }
    }
}

struct Match {
    line: usize,
    column: usize,
    text: SharedString,
    range: Range<usize>,
}

struct Found {
    path: PathBuf,
    name: SharedString,
    folder: SharedString,
    matches: Vec<Match>,
    closed: bool,
}

pub struct Search {
    folders: Vec<(String, Arc<Path>)>,
    query: Entity<TextInput>,
    include: Entity<TextInput>,
    case: bool,
    word: bool,
    regex: bool,
    shape: bool,
    with: Entity<TextInput>,
    files: Vec<Found>,
    status: SharedString,
    cancel: Arc<AtomicBool>,
    task: Option<Task<()>>,
    wish: Entity<TextInput>,
    wishing: bool,
    thinking: Option<Task<()>>,
    about: Option<(SharedString, bool)>,
    scroll: UniformListScrollHandle,
    _subscriptions: [Subscription; 4],
}

impl Focusable for Search {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.query.focus_handle(cx)
    }
}

impl Search {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("Search in files")
                .icon(IconName::Search)
        });
        let include = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("Only paths with, e.g. app/ or .blade.php")
                .icon(IconName::Filter)
        });
        let wish = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("Describe it, e.g. emails in quotes")
                .icon(IconName::Sparkles)
        });
        let changed =
            [&query, &include].map(|input| cx.subscribe(input, |this, _, _, cx| this.run(cx)));
        let [first, second] = changed;
        let third = cx.subscribe(&wish, |this, _, event, cx| {
            if *event == TextInputEvent::Submitted {
                this.imagine(cx)
            }
        });
        let with = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("Change to, e.g. total($2, $1)")
                .icon(IconName::Pencil)
        });
        let fourth = cx.subscribe(&with, |_, _, event, cx| {
            if *event == TextInputEvent::Submitted {
                cx.defer(|cx| cx.dispatch_action(&EditResults))
            }
        });
        let subscriptions = [first, second, third, fourth];
        Self {
            folders: Vec::new(),
            query,
            include,
            case: false,
            word: false,
            regex: false,
            shape: false,
            with,
            files: Vec::new(),
            status: "".into(),
            cancel: Default::default(),
            task: None,
            wish,
            wishing: false,
            thinking: None,
            about: None,
            scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }

    pub fn set_folders(&mut self, folders: Vec<(String, Arc<Path>)>, cx: &mut Context<Self>) {
        self.folders = folders;
        self.run(cx);
    }

    pub fn look_for(&mut self, text: &str, include: &str, regex: bool, cx: &mut Context<Self>) {
        self.regex = regex;
        self.shape = false;
        self.include
            .update(cx, |input, cx| input.set_text(include, cx));
        self.seed(text.into(), cx);
    }

    pub fn seed(&mut self, text: String, cx: &mut Context<Self>) {
        self.query.update(cx, |input, cx| {
            input.set_text(text, cx);
            input.mark_all(cx);
        });
        self.run(cx);
    }

    fn imagine(&mut self, cx: &mut Context<Self>) {
        let wish = self.wish.read(cx).text().trim().to_string();
        if wish.is_empty() {
            return;
        }
        self.about = None;
        self.thinking = Some(cx.spawn(async move |this, cx| {
            let mut prompt = format!("Write a regular expression to search the lines of a project. It must be valid for the Rust regex crate: no look-around and no backreferences. Reply only with JSON: {{\"regex\": \"…\", \"include\": \"\", \"about\": \"what it finds, in one short sentence, in the language of the request\"}}. “include” is empty, or pieces of paths separated by commas if the request names file types or folders, like .php,app/.\nRequest: {wish}");
            let mut outcome = Err("The agent did not return a valid expression".to_string());
            for _ in 0..2 {
                let answer = match crate::git::writer::ask(prompt.clone(), |_, _| {}, cx).await {
                    Ok(answer) => answer,
                    Err(error) => {
                        outcome = Err(error);
                        break;
                    }
                };
                let found = answer.find('{').zip(answer.rfind('}')).and_then(|(from, to)| serde_json::from_str::<serde_json::Value>(answer.get(from..=to)?).ok());
                let Some(found) = found else { continue };
                let text = |key: &str| found[key].as_str().unwrap_or_default().to_string();
                match editor::pattern(&text("regex"), false, false, true) {
                    Ok(_) if !text("regex").is_empty() => {
                        outcome = Ok((text("regex"), text("include"), text("about")));
                        break;
                    }
                    Ok(_) => {}
                    Err(error) => prompt.push_str(&format!("\nYour answer {} was not valid: {error}", text("regex"))),
                }
            }
            this.update(cx, |this, cx| {
                this.thinking = None;
                match outcome {
                    Ok((regex, include, about)) => {
                        this.about = Some((about.into(), false));
                        this.word = false;
                        this.look_for(&regex, &include, true, cx);
                    }
                    Err(error) => this.about = Some((error.into(), true)),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn run(&mut self, cx: &mut Context<Self>) {
        self.cancel.store(true, Ordering::Relaxed);
        let query = self.query.read(cx).text().to_string();
        if self.folders.is_empty() || query.is_empty() {
            self.files.clear();
            self.status = "".into();
            self.task = None;
            cx.notify();
            return;
        }
        let Some(pattern) = self.finder(&query) else {
            self.status = if self.shape {
                "Write some code, with $1 for any piece".into()
            } else {
                "Invalid regular expression".into()
            };
            cx.notify();
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();
        let include = self.include.read(cx).text().trim().to_string();
        let folders: Vec<_> = self
            .folders
            .iter()
            .map(|(label, root)| {
                (
                    label.clone(),
                    root.clone(),
                    excluded(root, &crate::settings::of(root, "exclude", cx)),
                )
            })
            .collect();
        self.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            let files = cx
                .background_executor()
                .spawn(async move {
                    let mut found: Vec<Found> = Vec::new();
                    for (label, root, hidden) in folders {
                        for file in find(&label, &root, hidden, &pattern, &include, &cancel) {
                            if !found.iter().any(|known| known.path == file.path) {
                                found.push(file);
                            }
                        }
                    }
                    found
                })
                .await;
            this.update(cx, |this, cx| {
                let count: usize = files.iter().map(|file| file.matches.len()).sum();
                let limited = if count >= MAX_MATCHES { "+" } else { "" };
                this.status = match count {
                    0 => "No results".into(),
                    _ => format!("{count}{limited} results in {} files", files.len()).into(),
                };
                this.files = files;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    pub fn by_shape(&mut self, cx: &mut Context<Self>) {
        self.shape = true;
        self.run(cx);
    }

    fn finder(&self, query: &str) -> Option<Finder> {
        if self.shape {
            return Some(Finder::Shape(Arc::new(Shape::new(query)?)));
        }
        let pattern = editor::pattern(query, self.case, self.word, self.regex);
        pattern.ok().map(Finder::Text)
    }

    pub fn change(&self, cx: &App) -> Option<String> {
        let with = self.with.read(cx).text().to_string();
        (self.shape && !with.is_empty()).then_some(with)
    }

    pub fn wanted(&self, cx: &App) -> Option<(SharedString, Vec<Wanted>, Finder)> {
        let query = self.query.read(cx).text().to_string();
        let pattern = self.finder(&query)?;
        let files = self.files.iter().map(|file| Wanted {
            path: file.path.clone(),
            label: format!("{}/{}", file.folder, file.name)
                .trim_start_matches('/')
                .into(),
            text: None,
        });
        let short: String = query.chars().take(24).collect();
        (!self.files.is_empty())
            .then(|| (format!("Results: {short}").into(), files.collect(), pattern))
    }

    fn rows(&self) -> Vec<(usize, Option<usize>)> {
        self.files
            .iter()
            .enumerate()
            .flat_map(|(file, found)| {
                let count = if found.closed { 0 } else { found.matches.len() };
                std::iter::once((file, None)).chain((0..count).map(move |ix| (file, Some(ix))))
            })
            .collect()
    }

    fn render_row(
        &self,
        ix: usize,
        row: (usize, Option<usize>),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors;
        let file = &self.files[row.0];
        let Some(hit) = row.1.map(|at| &file.matches[at]) else {
            let (icon, color) = crate::explorer::file_icon(&file.name);
            let at = row.0;
            return ListItem::new(("search-file", ix))
                .toggle(Some(!file.closed))
                .start_slot(Icon::new(icon).size(IconSize::Small).color(color))
                .child(Label::new(file.name.clone()))
                .child(
                    Label::new(file.folder.clone())
                        .size(LabelSize::XSmall)
                        .color(Color::Placeholder)
                        .truncate(),
                )
                .end_slot(CountBadge::new(file.matches.len()).color(Color::Muted))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.files[at].closed = !this.files[at].closed;
                    cx.notify();
                }))
                .into_any_element();
        };
        let style = HighlightStyle {
            background_color: Some(colors.accent.opacity(0.28)),
            color: Some(colors.text),
            ..Default::default()
        };
        let (path, target) = (file.path.clone(), Target::Line(hit.line, hit.column));
        ListItem::new(("search-hit", ix))
            .depth(1)
            .child(
                div()
                    .font_mono(cx)
                    .text_size(LabelSize::Small.px())
                    .text_color(colors.text_muted)
                    .overflow_hidden()
                    .child(
                        Clipped::new(hit.text.clone()).highlights(vec![(hit.range.clone(), style)]),
                    ),
            )
            .on_click(move |_, window, cx| {
                let (path, target) = (path.clone(), target.clone());
                act(window, cx, move |workspace, window, cx| {
                    workspace.open(path, Some(target), window, cx)
                });
            })
            .into_any_element()
    }
}

fn find(
    label: &str,
    root: &Path,
    hidden: Gitignore,
    pattern: &Finder,
    include: &str,
    cancel: &AtomicBool,
) -> Vec<Found> {
    let found = Mutex::new(Vec::new());
    let total = AtomicUsize::new(0);
    let parts: Vec<&str> = include
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect();
    walker(root, hidden).build_parallel().run(|| {
        Box::new(|entry| {
            if cancel.load(Ordering::Relaxed) || total.load(Ordering::Relaxed) >= MAX_MATCHES {
                return ignore::WalkState::Quit;
            }
            let Ok(entry) = entry else {
                return ignore::WalkState::Continue;
            };
            let small = entry
                .metadata()
                .is_ok_and(|data| data.is_file() && data.len() <= MAX_FILE);
            let relative = crate::os::slashed(
                &Path::new(label).join(entry.path().strip_prefix(root).unwrap_or(entry.path())),
            );
            if !small || !(parts.is_empty() || parts.iter().any(|part| relative.contains(part))) {
                return ignore::WalkState::Continue;
            }
            let Ok(text) = std::fs::read_to_string(entry.path()) else {
                return ignore::WalkState::Continue;
            };
            let matches = matches(&text, pattern.find(entry.path(), &text));
            if !matches.is_empty() {
                total.fetch_add(matches.len(), Ordering::Relaxed);
                let (folder, name) = relative.rsplit_once('/').unwrap_or(("", &relative));
                if let Ok(mut found) = found.lock() {
                    found.push(Found {
                        path: entry.path().to_path_buf(),
                        name: name.to_string().into(),
                        folder: folder.to_string().into(),
                        matches,
                        closed: false,
                    });
                }
            }
            ignore::WalkState::Continue
        })
    });
    let mut found = found.into_inner().unwrap_or_default();
    found.sort_by(|a, b| a.path.cmp(&b.path));
    found
}

pub fn excluded(root: &Path, patterns: &serde_json::Value) -> Gitignore {
    let mut builder = GitignoreBuilder::new(root);
    for pattern in crate::language::lsp::strings(patterns).unwrap_or_default() {
        let _ = builder.add_line(None, &pattern);
    }
    builder.build().unwrap_or(Gitignore::empty())
}

pub fn walker(root: &Path, hidden: Gitignore) -> ignore::WalkBuilder {
    let mut walker = ignore::WalkBuilder::new(root);
    walker
        .hidden(false)
        .require_git(false)
        .filter_entry(move |entry| {
            entry.file_name() != ".git"
                && !hidden
                    .matched(
                        entry.path(),
                        entry.file_type().is_some_and(|kind| kind.is_dir()),
                    )
                    .is_ignore()
        });
    walker
}

fn matches(text: &str, hits: Vec<Range<usize>>) -> Vec<Match> {
    const BEFORE: usize = 40;
    const WIDTH: usize = 240;
    let mut out = Vec::new();
    let (mut line, mut start) = (1, 0);
    for found in hits.into_iter().take(1_000) {
        while let Some(end) = text[start..found.start].find('\n') {
            start += end + 1;
            line += 1;
        }
        let end = text[found.start..]
            .find('\n')
            .map_or(text.len(), |ix| found.start + ix);
        let lead = text[start..found.start].len() - text[start..found.start].trim_start().len();
        let mut from = (start + lead).max(found.start.saturating_sub(BEFORE));
        while !text.is_char_boundary(from) {
            from += 1;
        }
        let mut to = end.min(from + WIDTH);
        while !text.is_char_boundary(to) {
            to -= 1;
        }
        out.push(Match {
            line,
            column: text[start..found.start].chars().count() + 1,
            text: text[from..to].trim_end_matches('\r').to_string().into(),
            range: found.start - from..(found.end.min(to).max(found.start) - from),
        });
    }
    for hit in &mut out {
        hit.range.end = hit.range.end.min(hit.text.len());
        hit.range.start = hit.range.start.min(hit.range.end);
    }
    out
}

impl Render for Search {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.rows();
        let count = rows.len();
        let ai = crate::settings::flag("ai", cx);
        let toggle = |id: &'static str,
                      label: &'static str,
                      tip: &'static str,
                      on: bool,
                      cx: &mut Context<Self>| {
            Button::new(id, label)
                .style(ButtonStyle::Ghost)
                .size(ButtonSize::Compact)
                .selected(on)
                .tooltip(tip)
                .on_click(cx.listener(move |this, _, _, cx| {
                    match id {
                        "search-case" => this.case = !this.case,
                        "search-word" => this.word = !this.word,
                        "search-shape" => this.shape = !this.shape,
                        _ => this.regex = !this.regex,
                    }
                    this.run(cx);
                }))
        };
        v_flex()
            .size_full()
            .child(
                SectionHeader::new("SEARCH")
                    .when(count > 0, |this| {
                        this.action(
                            IconButton::new("search-edit", IconName::Pencil)
                                .size(ButtonSize::Compact)
                                .tooltip_with_action("Edit the results together", &EditResults, cx)
                                .on_click(|_, window, cx| {
                                    window.dispatch_action(Box::new(EditResults), cx)
                                }),
                        )
                    })
                    .when(!self.shape, |this| {
                        this.action(toggle("search-case", "Aa", "Match case", self.case, cx))
                            .action(toggle("search-word", "W", "Whole word", self.word, cx))
                            .action(toggle(
                                "search-regex",
                                ".*",
                                "Regular expression",
                                self.regex,
                                cx,
                            ))
                    })
                    .action(toggle(
                        "search-shape",
                        "$1",
                        "By structure: $1 and $2 are any piece of code, $* is anything",
                        self.shape,
                        cx,
                    ))
                    .when(ai, |this| {
                        this.action(
                            IconButton::new("search-wish", IconName::Sparkles)
                                .size(ButtonSize::Compact)
                                .selected(self.wishing)
                                .tooltip("Describe it and the agent writes the regular expression")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.wishing = !this.wishing;
                                    let target = if this.wishing {
                                        &this.wish
                                    } else {
                                        &this.query
                                    };
                                    target.read(cx).focus(window);
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(
                v_flex()
                    .flex_none()
                    .px_2()
                    .pb_2()
                    .gap_1p5()
                    .when(ai && self.wishing, |this| {
                        this.child(self.wish.clone())
                            .when(self.thinking.is_some(), |this| {
                                this.child(
                                    h_flex()
                                        .px_1()
                                        .gap_2()
                                        .child(
                                            Spinner::new()
                                                .id("search-thinking")
                                                .size(IconSize::XSmall),
                                        )
                                        .child(
                                            div().flex_1().child(
                                                Label::new("Writing the expression…")
                                                    .size(LabelSize::XSmall)
                                                    .color(Color::Muted),
                                            ),
                                        )
                                        .child(
                                            Button::new("search-wish-stop", "Cancel")
                                                .size(ButtonSize::Compact)
                                                .style(ButtonStyle::Ghost)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.thinking = None;
                                                    cx.notify();
                                                })),
                                        ),
                                )
                            })
                            .children(self.about.clone().map(|(text, failed)| {
                                div()
                                    .px_1()
                                    .text_size(LabelSize::XSmall.px())
                                    .line_height(rems_from_px(15.))
                                    .text_color(if failed {
                                        cx.theme().colors.danger
                                    } else {
                                        cx.theme().colors.text_muted
                                    })
                                    .child(text)
                            }))
                    })
                    .child(self.query.clone())
                    .when(self.shape, |this| this.child(self.with.clone()))
                    .child(self.include.clone())
                    .when(!self.status.is_empty(), |this| {
                        this.child(
                            div().px_1().child(
                                Label::new(self.status.clone())
                                    .size(LabelSize::XSmall)
                                    .color(Color::Muted),
                            ),
                        )
                    }),
            )
            .map(|this| {
                if count == 0 {
                    let title = if self.status.is_empty() {
                        "Search the project"
                    } else {
                        "Nothing found"
                    };
                    this.child(EmptyState::new(
                        IconName::Search,
                        title,
                        "Files ignored by Git are skipped.",
                    ))
                } else {
                    this.child(
                        uniform_list(
                            "search-rows",
                            count,
                            cx.processor(move |this, range: Range<usize>, _, cx| {
                                range
                                    .filter_map(|ix| Some(this.render_row(ix, *rows.get(ix)?, cx)))
                                    .collect::<Vec<_>>()
                            }),
                        )
                        .track_scroll(self.scroll.clone())
                        .size_full()
                        .px_1p5()
                        .pb_2()
                        .into_any_element()
                        .with_bar("search-bar", &self.scroll),
                    )
                }
            })
    }
}

pub fn list_files(root: Arc<Path>, cx: &App) -> Task<Vec<String>> {
    let hidden = excluded(&root, &crate::settings::of(&root, "exclude", cx));
    git::query(cx, move || {
        let files = Mutex::new(Vec::new());
        walker(&root, hidden).build_parallel().run(|| {
            Box::new(|entry| {
                if let Ok(entry) = entry
                    && entry.file_type().is_some_and(|kind| kind.is_file())
                    && let Ok(path) = entry.path().strip_prefix(&root)
                    && let Ok(mut files) = files.lock()
                {
                    files.push(crate::os::slashed(path));
                }
                ignore::WalkState::Continue
            })
        });
        let mut files = files.into_inner().unwrap_or_default();
        files.sort_unstable();
        files
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_lines_and_columns() {
        let pattern = editor::pattern("ñu", false, false, false).unwrap();
        let text = "a\n\n    xx ñu yy ñu\nñu";
        let hits = Finder::Text(pattern).find("a".as_ref(), text);
        let hits = matches(text, hits);
        assert_eq!(
            hits.iter()
                .map(|hit| (hit.line, hit.column))
                .collect::<Vec<_>>(),
            [(3, 8), (3, 14), (4, 1)]
        );
        assert_eq!(&hits[1].text[hits[1].range.clone()], "ñu");
    }
}
