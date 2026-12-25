use std::{
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{
    EventEmitter, FocusHandle, Focusable, ScrollStrategy, ScrollWheelEvent, Subscription,
    UniformListScrollHandle, uniform_list,
};
use ropey::Rope;
use similar::DiffTag;
use ui::{
    EmptyState,
    menu::{Confirm, SelectNext, SelectPrevious},
    prelude::*,
};

use crate::{
    editor::syntax::{Kind, Lang, Syntax},
    git::{
        self, Git, GitEvent,
        pulls::{
            CommentOnOld, MarkViewed, NextFile, PreviousFile, card::ThreadCard, view::PullView,
        },
    },
    viewer::markdown::{highlighted, runs},
    workspace::{Target, act},
};

const CONTEXT: usize = 4;
const REACH: usize = 3;
const HIGHLIGHT_LIMIT: usize = 2_000_000;

#[derive(Clone, PartialEq, Debug)]
pub enum Side {
    Empty,
    Object(String),
    Disk(PathBuf),
    Text(SharedString),
}

impl Side {
    fn read(&self, root: &Path) -> Result<(String, bool), String> {
        let bytes = match self {
            Self::Empty => return Ok((String::new(), false)),
            Self::Object(spec) => git::run_with(root, &["cat-file", "blob", spec], None)?,
            Self::Text(text) => return Ok((text.to_string(), false)),
            Self::Disk(path) => std::fs::read(path).unwrap_or_default(),
        };
        if bytes[..bytes.len().min(8000)].contains(&0) {
            return Err("This is a binary file, there is no text to compare.".into());
        }
        let text = String::from_utf8_lossy(&bytes);
        let exact = !text.contains('\r') && matches!(text, std::borrow::Cow::Borrowed(_));
        Ok((text.replace("\r\n", "\n"), exact))
    }
}

pub(super) struct Line {
    pub text: SharedString,
    pub runs: Box<[(u32, Kind)]>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Row {
    Pair(Option<usize>, Option<usize>),
    Same(usize, usize),
    Fold(usize, usize, usize),
}

struct Loaded {
    left: Vec<Line>,
    right: Vec<Line>,
    rows: Vec<Row>,
    patchable: bool,
    ends: (bool, bool),
    longest: usize,
}

fn patch(path: &str, loaded: &Loaded, old: Range<usize>, new: Range<usize>) -> String {
    let start = |range: &Range<usize>| {
        if range.is_empty() {
            range.start
        } else {
            range.start + 1
        }
    };
    let mut out = format!(
        "--- a/{path}\t\n+++ b/{path}\t\n@@ -{},{} +{},{} @@\n",
        start(&old),
        old.len(),
        start(&new),
        new.len()
    );
    for (sign, lines, range, ended) in [
        ('-', &loaded.left, old, loaded.ends.0),
        ('+', &loaded.right, new, loaded.ends.1),
    ] {
        for ix in range {
            out.push_str(&format!("{sign}{}\n", lines[ix].text));
            if ix + 1 == lines.len() && !ended {
                out.push_str("\\ No newline at end of file\n");
            }
        }
    }
    out
}

type Shown = std::rc::Rc<(Vec<Row>, usize, usize)>;

pub struct DiffView {
    pub title: SharedString,
    pub path: PathBuf,
    root: Arc<Path>,
    pub left: Side,
    pub right: Side,
    git: Entity<Git>,
    loaded: Result<Loaded, SharedString>,
    shown: Option<Shown>,
    split: bool,
    inline: bool,
    offset: Pixels,
    grabbed: Option<(Pixels, Pixels)>,
    measured: bool,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    review: Option<Review>,
    _subscription: Subscription,
}

struct Review {
    pull: Entity<PullView>,
    path: String,
    at: usize,
    _subscription: Subscription,
}

impl EventEmitter<()> for DiffView {}

impl Focusable for DiffView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

pub(super) fn lines(text: &str, lang: &'static Lang) -> Vec<Line> {
    let rope = Rope::from_str(text);
    let kinds = (text.len() < HIGHLIGHT_LIMIT)
        .then(|| Syntax::parse(&rope, lang, None).highlight(&rope, 0..text.len()));
    let mut at = 0;
    text.split_inclusive('\n')
        .map(|line| {
            let start = at;
            at += line.len();
            let line = line.trim_end_matches('\n');
            let runs = kinds.as_ref().map(|kinds| {
                let runs = runs(&kinds[start..start + line.len()]).into_iter();
                runs.map(|(range, kind)| (range.end as u32, kind)).collect()
            });
            Line {
                text: line.to_string().into(),
                runs: runs.unwrap_or_default(),
            }
        })
        .collect()
}

fn rows(left: &str, right: &str) -> Vec<Row> {
    let diff = similar::TextDiff::from_lines(left, right);
    let ops = diff.ops();
    let mut out = Vec::new();
    for (ix, op) in ops.iter().enumerate() {
        let (old, new) = (op.old_range(), op.new_range());
        if op.tag() != DiffTag::Equal {
            for at in 0..old.len().max(new.len()) {
                let pick = |range: &Range<usize>| (at < range.len()).then(|| range.start + at);
                out.push(Row::Pair(pick(&old), pick(&new)));
            }
            continue;
        }
        let head = if ix == 0 { 0 } else { CONTEXT };
        let tail = if ix + 1 == ops.len() { 0 } else { CONTEXT };
        let same = |range: Range<usize>| range.map(|at| Row::Same(old.start + at, new.start + at));
        if old.len() <= head + tail + 1 {
            out.extend(same(0..old.len()));
        } else {
            out.extend(same(0..head));
            out.push(Row::Fold(
                old.start + head,
                new.start + head,
                old.len() - head - tail,
            ));
            out.extend(same(old.len() - tail..old.len()));
        }
    }
    out
}

impl DiffView {
    pub fn new(
        title: String,
        path: PathBuf,
        root: Arc<Path>,
        left: Side,
        right: Side,
        git: &Entity<Git>,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription = cx.subscribe(git, |this, _, event, cx| {
            let live = |side: &Side| {
                matches!(side, Side::Disk(_))
                    || matches!(side, Side::Object(spec) if spec.starts_with(':'))
            };
            if matches!(event, GitEvent::Changed) && (live(&this.left) || live(&this.right)) {
                this.load(false, cx);
            }
        });
        let mut this = Self {
            title: title.into(),
            path,
            root,
            left,
            right,
            git: git.clone(),
            loaded: Err("Loading…".into()),
            shown: None,
            split: true,
            inline: false,
            offset: px(0.),
            grabbed: None,
            measured: false,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            review: None,
            _subscription: subscription,
        };
        this.load(true, cx);
        this
    }

    pub fn inline(
        title: String,
        path: PathBuf,
        root: Arc<Path>,
        left: Side,
        right: Side,
        git: &Entity<Git>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            split: false,
            inline: true,
            ..Self::new(title, path, root, left, right, git, cx)
        }
    }

    pub fn review(&mut self, pull: Entity<PullView>, path: String, cx: &mut Context<Self>) {
        if self
            .review
            .as_ref()
            .is_some_and(|review| review.pull == pull)
        {
            return;
        }
        self.review = Some(Review {
            _subscription: cx.observe(&pull, |_, _, cx| cx.notify()),
            pull,
            path,
            at: 0,
        });
        cx.notify();
    }

    fn spot(rows: &[Row], ix: usize, left: bool) -> Option<usize> {
        let near = ix.saturating_sub(REACH)..(ix + REACH + 1).min(rows.len());
        if !rows[near].iter().any(|row| matches!(row, Row::Pair(..))) {
            return None;
        }
        match (*rows.get(ix)?, left) {
            (Row::Pair(Some(line), _), true) | (Row::Pair(_, Some(line)), false) => Some(line + 1),
            (Row::Same(_, line), false) => Some(line + 1),
            _ => None,
        }
    }

    fn move_line(&mut self, by: isize, cx: &mut Context<Self>) {
        let Some(shown) = self.shown() else {
            return;
        };
        let last = shown.0.len().saturating_sub(1);
        if let Some(review) = &mut self.review {
            review.at = review.at.saturating_add_signed(by).min(last);
            self.scroll
                .scroll_to_item(review.at, ScrollStrategy::Center);
            cx.notify();
        }
    }

    fn comment(&mut self, left: Option<bool>, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(shown), Some(review)) = (self.shown(), &self.review) else {
            return;
        };
        let rows = &shown.0;
        let sides = left.map_or(vec![false, true], |left| vec![left]);
        let Some((left, line)) = sides
            .into_iter()
            .find_map(|left| Some((left, Self::spot(rows, review.at, left)?)))
        else {
            return;
        };
        let list = self.scroll.0.borrow().base_handle.clone();
        let (bounds, height) = (list.bounds(), ui::mono_line_height(cx));
        let across = if self.split && !left { 0.5 } else { 0. };
        let position = gpui::point(
            bounds.left() + bounds.size.width * across + px(52.),
            bounds.top() + list.offset().y + height * (review.at + 1) as f32,
        );
        let (pull, path) = (review.pull.clone(), review.path.clone());
        let card = cx.new(|cx| ThreadCard::new(pull, path, left, line, cx));
        ui::show_overlay(card, position, gpui::Corner::TopLeft, window, cx);
    }

    fn step_file(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(review) = &self.review {
            let path = review.path.clone();
            review
                .pull
                .update(cx, |pull, cx| pull.step(&path, by, window, cx));
        }
    }

    fn mark_viewed(&mut self, cx: &mut Context<Self>) {
        if let Some(review) = &self.review {
            let path = review.path.clone();
            review
                .pull
                .update(cx, |pull, cx| pull.mark_viewed(path, cx));
        }
    }

    fn render_marks(&self, rows: &[Row], ix: usize, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(review) = &self.review else {
            return Vec::new();
        };
        [true, false]
            .into_iter()
            .filter_map(|left| {
                let line = match (rows[ix], left) {
                    (Row::Pair(Some(line), _) | Row::Same(line, _), true)
                    | (Row::Pair(_, Some(line)) | Row::Same(_, line), false) => line + 1,
                    _ => return None,
                };
                let mark = review.pull.read(cx).mark_at(&review.path, left, line);
                if mark.is_none() {
                    Self::spot(rows, ix, left)?;
                }
                Some(
                    h_flex()
                        .id(("diff-comment", ix * 2 + left as usize))
                        .absolute()
                        .top_0()
                        .h_full()
                        .left(relative(if self.split && !left { 0.5 } else { 0. }))
                        .when(self.split && !left, |this| this.ml(px(-20.)))
                        .px_1()
                        .rounded_sm()
                        .font_ui(cx)
                        .cursor_pointer()
                        .bg(cx.theme().colors.element_selected)
                        .when(mark.is_none(), |this| {
                            this.opacity(0.)
                                .group_hover("diff-row", |style| style.opacity(1.))
                        })
                        .child(
                            Icon::new(if mark.is_some() {
                                IconName::MessageSquare
                            } else {
                                IconName::Plus
                            })
                            .size(IconSize::XSmall)
                            .color(mark.unwrap_or(Color::Muted)),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(review) = &mut this.review {
                                review.at = ix;
                            }
                            this.comment(Some(left), window, cx);
                            cx.notify();
                        }))
                        .into_any_element(),
                )
            })
            .collect()
    }

    fn load(&mut self, first: bool, cx: &mut Context<Self>) {
        let (root, left, right) = (self.root.clone(), self.left.clone(), self.right.clone());
        let lang = Lang::for_path(&self.path);
        let work = git::query(cx, move || {
            let ((old, exact_old), (new, exact_new)) = (left.read(&root)?, right.read(&root)?);
            let longest = old
                .lines()
                .chain(new.lines())
                .map(|line| line.chars().count() + line.matches('\t').count() * 3)
                .max()
                .unwrap_or(0);
            Ok::<_, String>(Loaded {
                longest,
                left: lines(&old, lang),
                right: lines(&new, lang),
                rows: rows(&old, &new),
                patchable: exact_old && exact_new,
                ends: (old.ends_with('\n'), new.ends_with('\n')),
            })
        });
        cx.spawn(async move |this, cx| {
            let loaded = work.await;
            this.update(cx, |this, cx| {
                let expanded = this.loaded.as_ref().is_ok_and(|old| {
                    loaded.as_ref().is_ok_and(|new| {
                        old.left.len() == new.left.len()
                            && old.right.len() == new.right.len()
                            && old
                                .left
                                .iter()
                                .zip(&new.left)
                                .all(|(a, b)| a.text == b.text)
                            && old
                                .right
                                .iter()
                                .zip(&new.right)
                                .all(|(a, b)| a.text == b.text)
                    })
                });
                if !expanded {
                    this.loaded = loaded.map_err(Into::into);
                    this.shown = None;
                }
                if let (Ok(loaded), Some(review)) = (&this.loaded, &mut this.review) {
                    let mut rows = loaded.rows.iter();
                    review.at = rows
                        .position(|row| matches!(row, Row::Pair(..)))
                        .unwrap_or(0);
                }
                if first {
                    this.step(true, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(all) = self.shown() else {
            return;
        };
        let shown = &all.0;
        let changed = |ix: usize| {
            shown
                .get(ix)
                .is_some_and(|row| matches!(row, Row::Pair(..)))
        };
        let starts: Vec<usize> = (0..shown.len())
            .filter(|ix| changed(*ix) && (*ix == 0 || !changed(ix - 1)))
            .collect();
        let offset = -self.scroll.0.borrow().base_handle.offset().y;
        let at = (offset / ui::mono_line_height(cx)).round() as usize + CONTEXT;
        let next = if forward {
            starts
                .iter()
                .find(|start| **start > at || (at == CONTEXT && **start <= at))
                .or(starts.first())
        } else {
            starts
                .iter()
                .rev()
                .find(|start| **start < at)
                .or(starts.last())
        };
        if let Some(next) = next {
            self.scroll
                .scroll_to_item_strict(next.saturating_sub(CONTEXT), ScrollStrategy::Top);
            cx.notify();
        }
    }

    fn overflow(&self, window: &Window, cx: &App) -> (Pixels, Pixels) {
        let font = window
            .text_system()
            .resolve_font(&gpui::font(cx.theme().fonts.mono.clone()));
        let size = ui::mono_text_size(cx);
        let advance = window
            .text_system()
            .em_advance(font, size)
            .unwrap_or(size * 0.6);
        let content =
            advance * (self.loaded.as_ref().map_or(0, |loaded| loaded.longest) + 8) as f32;
        let width = self.scroll.0.borrow().base_handle.bounds().size.width;
        let view = if self.split {
            width / 2. - px(52.)
        } else {
            width - px(96.)
        };
        (view.max(px(1.)), content)
    }

    fn render_scrollbar(
        &self,
        view: Pixels,
        content: Pixels,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        (content > view && view > px(1.)).then(|| {
            let colors = cx.theme().colors;
            div()
                .id("diff-track")
                .relative()
                .flex_none()
                .w_full()
                .h(px(12.))
                .border_t_1()
                .border_color(colors.border_variant)
                .child(
                    div()
                        .id("diff-thumb")
                        .absolute()
                        .top(px(2.))
                        .h(px(7.))
                        .left(relative(self.offset / content))
                        .w(relative(view / content))
                        .rounded_full()
                        .bg(colors.text.opacity(0.18))
                        .hover(|style| style.bg(colors.text.opacity(0.32)))
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|this, event: &gpui::MouseDownEvent, _, _| {
                                this.grabbed = Some((event.position.x, this.offset));
                            }),
                        )
                        .on_drag(
                            DraggedResize {
                                id: "diff-thumb".into(),
                            },
                            |_, _, _, cx| cx.new(|_| gpui::EmptyView),
                        ),
                )
                .on_drag_move(cx.listener(
                    move |this, event: &gpui::DragMoveEvent<DraggedResize>, _, cx| {
                        if let Some((x, offset)) =
                            this.grabbed.filter(|_| event.drag(cx).id == "diff-thumb")
                        {
                            let moved =
                                (event.event.position.x - x) * (content / event.bounds.size.width);
                            this.offset = (offset + moved).clamp(px(0.), content - view);
                            cx.notify();
                        }
                    },
                ))
                .into_any_element()
        })
    }

    fn shown(&mut self) -> Option<Shown> {
        if self.shown.is_none() {
            let rows = self.lay_out(self.loaded.as_ref().ok()?);
            let count = |pick: fn(&Row) -> bool| rows.iter().filter(|row| pick(row)).count();
            let added = count(|row| matches!(row, Row::Pair(_, Some(_))));
            let removed = count(|row| matches!(row, Row::Pair(Some(_), _)));
            self.shown = Some((rows, added, removed).into());
        }
        self.shown.clone()
    }

    fn lay_out(&self, loaded: &Loaded) -> Vec<Row> {
        if self.split {
            return loaded.rows.clone();
        }
        loaded
            .rows
            .chunk_by(|a, b| matches!(a, Row::Pair(..)) && matches!(b, Row::Pair(..)))
            .flat_map(|chunk| match chunk[0] {
                Row::Pair(..) => {
                    let side = |pick: fn(Row) -> Option<Row>| {
                        chunk.iter().copied().filter_map(pick).collect::<Vec<_>>()
                    };
                    let mut both = side(|row| match row {
                        Row::Pair(Some(left), _) => Some(Row::Pair(Some(left), None)),
                        _ => None,
                    });
                    both.extend(side(|row| match row {
                        Row::Pair(_, Some(right)) => Some(Row::Pair(None, Some(right))),
                        _ => None,
                    }));
                    both
                }
                row => vec![row],
            })
            .collect()
    }

    fn expand(&mut self, left: usize, cx: &mut Context<Self>) {
        if let Ok(loaded) = &mut self.loaded
            && let Some(at) = loaded
                .rows
                .iter()
                .position(|row| matches!(row, Row::Fold(start, ..) if *start == left))
            && let Row::Fold(old, new, count) = loaded.rows[at]
        {
            loaded
                .rows
                .splice(at..=at, (0..count).map(|ix| Row::Same(old + ix, new + ix)));
            self.shown = None;
            cx.notify();
        }
    }

    fn hunk_at(loaded: &Loaded, rows: &[Row], ix: usize) -> Option<(Range<usize>, Range<usize>)> {
        let changed = |ix: usize| matches!(rows.get(ix), Some(Row::Pair(..)));
        if !changed(ix) || (ix > 0 && changed(ix - 1)) || !loaded.patchable {
            return None;
        }
        let (mut old, mut new) = match ix.checked_sub(1).map(|ix| rows[ix]) {
            Some(Row::Same(left, right)) => (left + 1..left + 1, right + 1..right + 1),
            Some(Row::Fold(left, right, count)) => {
                (left + count..left + count, right + count..right + count)
            }
            _ => (0..0, 0..0),
        };
        for row in rows[ix..]
            .iter()
            .take_while(|row| matches!(row, Row::Pair(..)))
        {
            if let Row::Pair(left, right) = row {
                old.end += left.is_some() as usize;
                new.end += right.is_some() as usize;
            }
        }
        Some((old, new))
    }

    fn apply(
        &mut self,
        flags: &[&str],
        old: Range<usize>,
        new: Range<usize>,
        cx: &mut Context<Self>,
    ) {
        let (Ok(loaded), Ok(path)) = (&self.loaded, self.path.strip_prefix(&self.root)) else {
            return;
        };
        let text = patch(&path.to_string_lossy(), loaded, old, new);
        let root = self.root.clone();
        let flags = git::args(flags);
        let work = git::query(cx, move || {
            let mut args = vec!["apply", "--unidiff-zero", "--whitespace=nowarn"];
            args.extend(flags.iter().map(String::as_str));
            git::run_with(&root, &args, Some(text))
        });
        let git = self.git.clone();
        cx.spawn(async move |_, cx| {
            let outcome = work.await;
            git.update(cx, |git, cx| {
                if let Err(error) = outcome {
                    cx.emit(GitEvent::Failed(error));
                }
                git.refresh(cx);
            })
            .ok();
        })
        .detach();
    }

    fn render_hunk_actions(
        &self,
        ix: usize,
        old: Range<usize>,
        new: Range<usize>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        type Choice = (&'static str, IconName, &'static [&'static str]);
        let choices: &[Choice] = match (&self.left, &self.right) {
            (Side::Object(left), Side::Disk(_)) if left.starts_with(':') => &[
                ("Stage", IconName::Plus, &["--cached"]),
                ("Discard", IconName::Undo, &["--reverse"]),
            ],
            (Side::Object(left), Side::Object(right))
                if left.starts_with("HEAD:") && right.starts_with(':') =>
            {
                &[("Unstage", IconName::Minus, &["--cached", "--reverse"])]
            }
            _ => return None,
        };
        Some(
            h_flex()
                .absolute()
                .right_2()
                .top_0()
                .gap_1()
                .font_ui(cx)
                .children(choices.iter().enumerate().map(|(at, (label, icon, flags))| {
                    let (old, new) = (old.clone(), new.clone());
                    Button::new(SharedString::from(format!("hunk-{ix}-{at}")), *label)
                        .icon(*icon)
                        .size(ButtonSize::Compact)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let (old, new) = (old.clone(), new.clone());
                            if *label != "Discard" {
                                this.apply(flags, old, new, cx);
                                return;
                            }
                            let answer = window.prompt(
                                gpui::PromptLevel::Warning,
                                "Discard this change?",
                                Some("The lines go back to the last staged version. This cannot be undone."),
                                &["Discard", "Cancel"],
                                cx,
                            );
                            cx.spawn(async move |this, cx| {
                                if answer.await == Ok(0) {
                                    this.update(cx, |this, cx| this.apply(flags, old, new, cx)).ok();
                                }
                            })
                            .detach();
                        }))
                }))
                .into_any_element(),
        )
    }

    fn render_cell(
        &self,
        numbers: &[Option<usize>],
        line: Option<(&Line, Option<Hsla>)>,
        cx: &App,
    ) -> Div {
        let colors = cx.theme().colors;
        let tint = line.as_ref().and_then(|(_, tint)| *tint);
        h_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .map(|this| match (&line, tint) {
                (None, _) => this.bg(colors.element.opacity(0.35)),
                (_, Some(tint)) => this.bg(tint.opacity(0.13)),
                _ => this,
            })
            .children(numbers.iter().map(|number| {
                div()
                    .flex_none()
                    .w(px(44.))
                    .pr_2()
                    .text_right()
                    .text_color(tint.map_or(colors.editor_line_number, |tint| tint.opacity(0.8)))
                    .child(number.map_or(String::new(), |number| (number + 1).to_string()))
            }))
            .children(line.map(|(line, _)| {
                div().flex_1().min_w_0().h_full().overflow_hidden().child(
                    div()
                        .ml(-self.offset)
                        .pl_2()
                        .whitespace_nowrap()
                        .child(highlighted(line.text.clone(), &line.runs, cx)),
                )
            }))
    }

    fn render_rows(
        &self,
        rows: &[Row],
        range: Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Ok(loaded) = &self.loaded else {
            return Vec::new();
        };
        let colors = cx.theme().colors;
        let height = ui::mono_line_height(cx);
        let first = range.start;
        let here = self.review.as_ref().map(|review| review.at);
        rows[range]
            .iter()
            .enumerate()
            .map(|(at, row)| {
                let actions = Self::hunk_at(loaded, &loaded.rows, first + at)
                    .filter(|_| self.split)
                    .and_then(|(old, new)| self.render_hunk_actions(first + at, old, new, cx));
                let base = h_flex().w_full().h(height);
                let body = match *row {
                    Row::Fold(left, _, count) => base
                        .id(("diff-fold", left))
                        .justify_center()
                        .gap_2()
                        .font_ui(cx)
                        .bg(colors.element.opacity(0.6))
                        .cursor_pointer()
                        .hover(|style| style.bg(colors.element_selected))
                        .child(Icon::new(IconName::ArrowUpDown).size(IconSize::XSmall))
                        .child(
                            Label::new(format!("{count} unchanged lines"))
                                .size(LabelSize::XSmall)
                                .color(Color::Muted),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| this.expand(left, cx)))
                        .into_any_element(),
                    Row::Same(left, right) if self.split => base
                        .child(self.render_cell(
                            &[Some(left)],
                            Some((&loaded.left[left], None)),
                            cx,
                        ))
                        .child(div().w(px(1.)).h_full().bg(colors.border_variant))
                        .child(self.render_cell(
                            &[Some(right)],
                            Some((&loaded.right[right], None)),
                            cx,
                        ))
                        .into_any_element(),
                    Row::Pair(left, right) if self.split => base
                        .child(self.render_cell(
                            &[left],
                            left.map(|ix| (&loaded.left[ix], Some(colors.danger))),
                            cx,
                        ))
                        .child(div().w(px(1.)).h_full().bg(colors.border_variant))
                        .child(self.render_cell(
                            &[right],
                            right.map(|ix| (&loaded.right[ix], Some(colors.success))),
                            cx,
                        ))
                        .into_any_element(),
                    Row::Same(left, right) => base
                        .child(self.render_cell(
                            &[Some(left), Some(right)],
                            Some((&loaded.right[right], None)),
                            cx,
                        ))
                        .into_any_element(),
                    Row::Pair(left, right) => {
                        let line = match (left, right) {
                            (Some(ix), _) => Some((&loaded.left[ix], Some(colors.danger))),
                            (_, Some(ix)) => Some((&loaded.right[ix], Some(colors.success))),
                            _ => None,
                        };
                        base.child(self.render_cell(&[left, right], line, cx))
                            .into_any_element()
                    }
                };
                div()
                    .relative()
                    .w_full()
                    .h(height)
                    .group("diff-row")
                    .child(body)
                    .when(here == Some(first + at), |this| {
                        this.child(
                            div()
                                .absolute()
                                .inset_0()
                                .border_y_1()
                                .border_color(colors.accent),
                        )
                    })
                    .children(self.render_marks(rows, first + at, cx))
                    .children(actions)
                    .into_any_element()
            })
            .collect()
    }
}

impl Render for DiffView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (view, content) = self.overflow(window, cx);
        self.offset = self.offset.min((content - view).max(px(0.)));
        if self.loaded.is_ok() && !std::mem::replace(&mut self.measured, view > px(1.)) {
            window.request_animation_frame();
        }
        let scrollbar = self
            .shown()
            .is_some_and(|shown| shown.1 + shown.2 > 0)
            .then(|| self.render_scrollbar(view, content, cx))
            .flatten();
        let colors = cx.theme().colors;
        let path = self.path.clone();
        let viewed = self
            .review
            .as_ref()
            .map(|review| review.pull.read(cx).is_viewed(&review.path));
        let shown = self.shown();
        let (added, removed) = shown.as_ref().map_or((0, 0), |shown| (shown.1, shown.2));
        let rows = self.loaded.as_ref().map(|_| shown);
        let name = crate::os::slashed(path.strip_prefix(&self.root).unwrap_or(&path));
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .when(self.review.is_some(), |this| {
                this.key_context("Review")
                    .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.move_line(1, cx)))
                    .on_action(
                        cx.listener(|this, _: &SelectPrevious, _, cx| this.move_line(-1, cx)),
                    )
                    .on_action(
                        cx.listener(|this, _: &Confirm, window, cx| this.comment(None, window, cx)),
                    )
                    .on_action(cx.listener(|this, _: &CommentOnOld, window, cx| {
                        this.comment(Some(true), window, cx)
                    }))
                    .on_action(
                        cx.listener(|this, _: &NextFile, window, cx| this.step_file(1, window, cx)),
                    )
                    .on_action(cx.listener(|this, _: &PreviousFile, window, cx| {
                        this.step_file(-1, window, cx)
                    }))
                    .on_action(cx.listener(|this, _: &MarkViewed, _, cx| this.mark_viewed(cx)))
            })
            .bg(colors.editor)
            .child(
                h_flex()
                    .flex_none()
                    .h(ui::toolbar_height(cx))
                    .px_2()
                    .gap_2()
                    .border_b_1()
                    .border_color(colors.border_variant)
                    .child(
                        div().min_w_0().px_1().child(
                            Label::new(name)
                                .size(LabelSize::Small)
                                .color(Color::Muted)
                                .truncate(),
                        ),
                    )
                    .child(
                        Label::new(format!("+{added}"))
                            .size(LabelSize::XSmall)
                            .color(Color::Success)
                            .mono(),
                    )
                    .child(
                        Label::new(format!("−{removed}"))
                            .size(LabelSize::XSmall)
                            .color(Color::Danger)
                            .mono(),
                    )
                    .child(div().flex_1())
                    .children(viewed.map(|viewed| {
                        h_flex()
                            .gap_1()
                            .child(
                                Checkbox::new("review-viewed", viewed)
                                    .label("Viewed")
                                    .on_click(cx.listener(|this, _, _, cx| this.mark_viewed(cx))),
                            )
                            .child(
                                Button::new("review-next", "Next file")
                                    .size(ButtonSize::Compact)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.step_file(1, window, cx)
                                    })),
                            )
                    }))
                    .child(
                        IconButton::new("diff-previous", IconName::ArrowUp)
                            .size(ButtonSize::Compact)
                            .tooltip("Previous change")
                            .on_click(cx.listener(|this, _, _, cx| this.step(false, cx))),
                    )
                    .child(
                        IconButton::new("diff-next", IconName::ArrowDown)
                            .size(ButtonSize::Compact)
                            .tooltip("Next change")
                            .on_click(cx.listener(|this, _, _, cx| this.step(true, cx))),
                    )
                    .child(
                        IconButton::new("diff-split", IconName::Columns2)
                            .size(ButtonSize::Compact)
                            .selected(self.split)
                            .tooltip("Side by side")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.split = !this.split;
                                this.shown = None;
                                cx.notify();
                            })),
                    )
                    .when(self.inline, |this| this.mr(rems_from_px(30.)))
                    .child(
                        Button::new("diff-open", "Open file")
                            .icon(IconName::FileCode)
                            .size(ButtonSize::Compact)
                            .on_click(move |_, window, cx| {
                                let path = path.clone();
                                act(window, cx, move |workspace, window, cx| {
                                    workspace.open(path, None::<Target>, window, cx)
                                });
                            }),
                    ),
            )
            .child(match rows {
                Err(message) => {
                    EmptyState::new(IconName::GitCompare, message.clone(), "").into_any_element()
                }
                Ok(_) if added + removed == 0 => EmptyState::new(
                    IconName::CheckCircle,
                    "No changes",
                    "Both versions are the same.",
                )
                .into_any_element(),
                Ok(shown) => div()
                    .id("diff-body")
                    .flex_1()
                    .min_h_0()
                    .font_mono(cx)
                    .text_size(ui::mono_text_size(cx))
                    .line_height(ui::mono_line_height(cx))
                    .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, window, cx| {
                        let delta = event.delta.pixel_delta(window.line_height());
                        let sideways = if event.modifiers.shift && delta.x == px(0.) {
                            delta.y
                        } else {
                            delta.x
                        };
                        if sideways != px(0.) {
                            let (view, content) = this.overflow(window, cx);
                            this.offset = (this.offset - sideways)
                                .clamp(px(0.), (content - view).max(px(0.)));
                            cx.notify();
                        }
                    }))
                    .child(
                        uniform_list(
                            "diff-rows",
                            shown.as_ref().map_or(0, |shown| shown.0.len()),
                            cx.processor(move |this, range: Range<usize>, _, cx| {
                                shown.as_ref().map_or(Vec::new(), |shown| {
                                    this.render_rows(&shown.0, range, cx)
                                })
                            }),
                        )
                        .track_scroll(self.scroll.clone())
                        .size_full()
                        .map(|mut list| {
                            list.style().restrict_scroll_to_axis = Some(true);
                            list
                        }),
                    )
                    .into_any_element(),
            })
            .children(scrollbar)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hunk_patches() {
        let (left, right) = ("a\nb\nc", "a\nB\nc\nd\n");
        let lang = Lang::for_path("x.txt".as_ref());
        let loaded = Loaded {
            left: lines(left, lang),
            right: lines(right, lang),
            rows: rows(left, right),
            patchable: true,
            ends: (false, true),
            longest: 1,
        };
        let (old, new) = DiffView::hunk_at(&loaded, &loaded.rows, 1).unwrap();
        assert_eq!((old.clone(), new.clone()), (1..3, 1..4));
        let text = patch("x.txt", &loaded, old, new);
        assert!(
            text.ends_with("@@ -2,2 +2,3 @@\n-b\n-c\n\\ No newline at end of file\n+B\n+c\n+d\n"),
            "{text}"
        );
    }

    #[test]
    fn folds_unchanged_lines() {
        let left: String = (0..40).map(|ix| format!("{ix}\n")).collect();
        let right = left.replace("20\n", "twenty\nmore\n");
        let rows = rows(&left, &right);
        assert_eq!(rows[0], Row::Fold(0, 0, 16));
        assert_eq!(rows[1], Row::Same(16, 16));
        assert_eq!(rows[5], Row::Pair(Some(20), Some(20)));
        assert_eq!(rows[6], Row::Pair(None, Some(21)));
        assert_eq!(rows.last(), Some(&Row::Fold(25, 26, 15)));
    }
}
