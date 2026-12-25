use std::{
    cell::Cell,
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use gpui::{
    Bounds, DragMoveEvent, FocusHandle, Focusable, KeyDownEvent, Task, canvas, fill, point, size,
};
use similar::{Algorithm, DiffTag, TextDiff};
use ui::{DraggedResize, EmptyState, prelude::*};

use super::{Git, hunks};
use crate::{
    editor::Editor,
    git,
    workspace::{act, history},
};

const MOST: &str = "-n3000";
const PACE: Duration = Duration::from_millis(450);

#[derive(Clone, Debug, PartialEq)]
enum Source {
    Commit(SharedString, String),
    Saved(PathBuf),
    Now,
}

#[derive(Clone, Debug)]
struct Frame {
    source: Source,
    time: i64,
    title: SharedString,
    who: SharedString,
    size: usize,
}

fn read_log(text: &str, path: &str) -> Vec<Frame> {
    let mut path = path.to_string();
    let mut frames: Vec<_> = text
        .split('\x1e')
        .filter_map(|record| {
            let mut parts = record.split('\0').map(|part| part.trim_start_matches('\n'));
            let mut head = parts.next()?.splitn(4, '\x1f');
            let mut next = || head.next().map(str::to_string);
            let (hash, who, time, title) = (next()?, next()?, next()?, next()?);
            let mut size = 0;
            let mut before = None;
            while let Some(part) = parts.next() {
                let mut counts = part.splitn(3, '\t');
                let (Some(new), Some(gone), Some(name)) =
                    (counts.next(), counts.next(), counts.next())
                else {
                    continue;
                };
                size = new.parse().unwrap_or(0) + gone.parse().unwrap_or(0);
                if name.is_empty() {
                    before = parts.next().map(str::to_string);
                    path = parts.next()?.to_string();
                } else {
                    path = name.to_string();
                }
            }
            let frame = Frame {
                source: Source::Commit(hash.into(), path.clone()),
                time: time.parse().ok()?,
                title: title.into(),
                who: who.into(),
                size,
            };
            if let Some(before) = before {
                path = before;
            }
            Some(frame)
        })
        .collect();
    frames.reverse();
    frames
}

fn weave(commits: Vec<Frame>, saves: Vec<Frame>) -> Vec<Frame> {
    let mut saves = saves.into_iter().peekable();
    let mut out = Vec::new();
    for commit in commits {
        while let Some(save) = saves.next_if(|save| save.time < commit.time) {
            out.push(save);
        }
        out.push(commit);
    }
    out.extend(saves);
    out
}

fn without_echoes(frames: Vec<Frame>, now: &str, read: impl Fn(&Source) -> String) -> Vec<Frame> {
    let mut out: Vec<Frame> = Vec::new();
    let is_save = |frame: &Frame| matches!(frame.source, Source::Saved(_));
    for frame in frames {
        let echo = is_save(&frame)
            && out
                .last()
                .is_some_and(|last| read(&last.source) == read(&frame.source));
        if !echo {
            out.push(frame);
        }
    }
    out.pop_if(|last| is_save(last) && read(&last.source) == now);
    out
}

fn place_in(now: &[&str], old: &[&str], wanted: &Range<usize>) -> Range<usize> {
    let ops = TextDiff::configure()
        .algorithm(Algorithm::Patience)
        .timeout(Duration::from_millis(500))
        .diff_slices(old, now)
        .ops()
        .to_vec();
    let mut start = now.len();
    let mut pairs = Vec::new();
    let mut new = vec![true; now.len()];
    for op in &ops {
        let (from, to) = (op.old_range(), op.new_range());
        if op.tag() == DiffTag::Equal {
            pairs.extend(from.clone().zip(to.clone()));
            new[to.clone()].fill(false);
        } else if from.len() == to.len() && from.start <= wanted.start && wanted.end <= from.end {
            let at = to.start + wanted.start - from.start;
            return at..at + wanted.len();
        }
        if from.contains(&wanted.start) {
            start = (to.start + wanted.start - from.start).min(to.end);
        }
    }
    let solid = |line: &str| line.contains(char::is_alphanumeric);
    let count = old[wanted.clone()]
        .iter()
        .filter(|line| solid(line))
        .count();
    pairs.retain(|(line, _)| wanted.contains(line) && solid(old[*line]));
    let (Some(first), Some(last)) = (pairs.first(), pairs.last()) else {
        return start..start;
    };
    if pairs.len() * 2 <= count {
        return start..start;
    }
    let changed = |ix: usize| new.get(ix) == Some(&true) && !now[ix].is_empty();
    let (mut from, mut to) = (first.1, last.1 + 1);
    for line in old[wanted.start..first.0].iter().rev() {
        if from > 0 && (now[from - 1] == *line || changed(from - 1)) {
            from -= 1;
        }
    }
    for line in &old[last.0 + 1..wanted.end] {
        match now[to..].iter().position(|other| other == line) {
            Some(more) => to += more + 1,
            None => to += changed(to) as usize,
        }
    }
    let gaps = |lines: &[&str]| lines.iter().filter(|line| line.is_empty()).count();
    if gaps(&now[from..to]) > gaps(&old[wanted.clone()]) {
        return start..start;
    }
    from..to
}

fn bring_back(now: &str, old: &str, wanted: Option<&Range<usize>>) -> String {
    let Some(wanted) = wanted else {
        return old.to_string();
    };
    let (mut lines, old): (Vec<_>, Vec<_>) = (now.split('\n').collect(), old.split('\n').collect());
    let place = place_in(&lines, &old, wanted);
    lines.splice(place, old[wanted.clone()].iter().copied());
    lines.join("\n")
}

fn text_of(source: &Source, root: Option<&Path>, now: &str) -> String {
    let text = match source {
        Source::Now => return now.to_string(),
        Source::Saved(path) => std::fs::read_to_string(path).unwrap_or_default(),
        Source::Commit(hash, path) => root
            .and_then(|root| git::run(root, &["cat-file", "blob", &format!("{hash}:{path}")]).ok())
            .unwrap_or_default(),
    };
    text.replace("\r\n", "\n")
}

pub struct FilmView {
    pub path: PathBuf,
    root: Option<Arc<Path>>,
    now: Arc<str>,
    frames: Vec<Frame>,
    at: usize,
    shown: Option<usize>,
    counts: (usize, usize),
    issue: Option<SharedString>,
    editor: Entity<Editor>,
    bar: Rc<Cell<Bounds<Pixels>>>,
    loading: Option<Task<()>>,
    playing: Option<Task<()>>,
    focus: FocusHandle,
}

impl Focusable for FilmView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl FilmView {
    pub fn new(path: PathBuf, now: String, git: Entity<Git>, cx: &mut Context<Self>) -> Self {
        let place = git.read(cx).root.clone().zip(git.read(cx).relative(&path));
        let root = place.as_ref().map(|(root, _)| root.clone());
        let editor = cx.new(|cx| {
            let mut editor = Editor::new(None, "", None, git, cx);
            editor.set_language(crate::editor::syntax::Lang::for_path(&path), cx);
            (editor.suggests, editor.readonly) = (false, true);
            editor
        });
        let (file, text, top) = (path.clone(), now.clone(), root.clone());
        let work = git::query(cx, move || {
            let commits = place.map(|(root, path)| {
                let args = [
                    "log",
                    "--follow",
                    MOST,
                    "--numstat",
                    "-z",
                    "--format=%x1e%H%x1f%an%x1f%ct%x1f%s",
                    "--",
                    &path,
                ];
                git::run(&root, &args).map(|text| read_log(&text, &path))
            });
            let saves = history::saves(&file).into_iter().map(|(time, file)| Frame {
                source: Source::Saved(file),
                time,
                title: "Saved on this computer".into(),
                who: "".into(),
                size: 0,
            });
            let (commits, issue) = match commits {
                Some(Ok(commits)) => (commits, None),
                Some(Err(error)) => (Vec::new(), Some(error)),
                None => Default::default(),
            };
            let frames = weave(commits, saves.collect());
            let mut frames = without_echoes(frames, &text, |source| {
                text_of(source, top.as_deref(), &text)
            });
            frames.push(Frame {
                source: Source::Now,
                time: 0,
                title: "As it is now".into(),
                who: "".into(),
                size: 0,
            });
            (frames, issue)
        });
        let loading = cx.spawn(async move |this, cx| {
            let (frames, issue) = work.await;
            this.update(cx, |this, cx| {
                this.loading = None;
                this.at = frames.len() - 1;
                this.frames = frames;
                this.issue = issue.map(Into::into);
                this.load(cx);
                cx.notify();
            })
            .ok();
        });
        Self {
            path,
            root,
            now: now.into(),
            frames: Vec::new(),
            at: 0,
            shown: None,
            counts: (0, 0),
            issue: None,
            editor,
            bar: Rc::default(),
            loading: Some(loading),
            playing: None,
            focus: cx.focus_handle().tab_stop(true),
        }
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        if self.loading.is_some() || self.shown == Some(self.at) || self.frames.is_empty() {
            return;
        }
        let at = self.at;
        let source = |ix: usize| self.frames[ix].source.clone();
        let (before, here) = (at.checked_sub(1).map(source), source(at));
        let (root, now) = (self.root.clone(), self.now.clone());
        let work = git::query(cx, move || {
            let read = |source: &Source| text_of(source, root.as_deref(), &now);
            let (old, new) = (before.as_ref().map(read), read(&here));
            let changes = hunks(&old.unwrap_or_default(), &new);
            (new, changes)
        });
        self.loading = Some(cx.spawn(async move |this, cx| {
            let (text, changes) = work.await;
            this.update(cx, |this, cx| {
                this.counts = changes.iter().fold((0, 0), |sum, hunk| {
                    (sum.0 + hunk.lines.len(), sum.1 + hunk.base.len())
                });
                this.editor
                    .update(cx, |editor, cx| editor.show_text(&text, changes, cx));
                (this.loading, this.shown) = (None, Some(at));
                this.load(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    fn go(&mut self, at: usize, cx: &mut Context<Self>) {
        self.at = at.min(self.frames.len().saturating_sub(1));
        self.load(cx);
        cx.notify();
    }

    fn go_near(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let bar = self.bar.get();
        let part = ((x - bar.left()) / bar.size.width.max(px(1.))).clamp(0., 1.);
        self.playing = None;
        self.go((part * self.frames.len() as f32) as usize, cx);
    }

    fn play(&mut self, cx: &mut Context<Self>) {
        if self.playing.take().is_none() {
            if self.at + 1 >= self.frames.len() {
                self.go(0, cx);
            }
            self.playing = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(PACE).await;
                    let more = this.update(cx, |this, cx| {
                        if this.shown == Some(this.at) {
                            this.go(this.at + 1, cx);
                        }
                        let more = this.at + 1 < this.frames.len();
                        if !more {
                            this.playing = None;
                        }
                        more
                    });
                    if !more.unwrap_or(false) {
                        break;
                    }
                }
            }));
        }
        cx.notify();
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) || event.keystroke.modifiers.modified() {
            return;
        }
        let last = self.frames.len().saturating_sub(1);
        let at = match event.keystroke.key.as_str() {
            "left" => self.at.saturating_sub(1),
            "right" => self.at + 1,
            "pageup" => self.at.saturating_sub(10),
            "pagedown" => self.at + 10,
            "home" => 0,
            "end" => last,
            "space" => {
                cx.stop_propagation();
                return self.play(cx);
            }
            _ => return,
        };
        cx.stop_propagation();
        self.playing = None;
        self.go(at, cx);
    }

    fn wanted(&self, cx: &App) -> Option<Range<usize>> {
        let buffer = &self.editor.read(cx).buffer;
        let range = buffer.selections[0].range();
        (!range.is_empty()).then(|| buffer.line_of(range.start)..buffer.line_of(range.end - 1) + 1)
    }

    fn restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let old = self.editor.read(cx).buffer.rope.to_string();
        let (path, wanted) = (self.path.clone(), self.wanted(cx));
        act(window, cx, move |workspace, window, cx| {
            workspace.open(path.clone(), None, window, cx);
            let editor = workspace.active_editor();
            let Some(editor) = editor.filter(|one| one.read(cx).path.as_ref() == Some(&path))
            else {
                return;
            };
            let now = editor.read(cx).buffer.rope.to_string();
            let text = bring_back(&now, &old, wanted.as_ref());
            if text == now {
                return workspace.toast("The file already has it", false, cx);
            }
            editor.update(cx, |editor, cx| {
                editor.buffer.replace_all(&text);
                editor.edited(cx);
            });
            workspace.toast("It is back. Save to keep it, or undo", false, cx);
        });
    }

    fn render_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme().colors;
        let bars: Vec<_> = self
            .frames
            .iter()
            .map(|frame| match frame.source {
                Source::Commit(..) => (
                    0.3 + 0.7 * ((frame.size as f32 + 1.).ln() / 7.).min(1.),
                    colors.accent,
                ),
                Source::Saved(_) => (0.3, colors.warning),
                Source::Now => (1., colors.success),
            })
            .collect();
        let (at, bounds) = (self.at, self.bar.clone());
        let head = colors.text;
        div()
            .id("film-bar")
            .flex_none()
            .w_full()
            .h(px(44.))
            .px_3()
            .py_1()
            .cursor_pointer()
            .child(
                canvas(
                    move |own, _, _| bounds.set(own),
                    move |own, _, window, _| {
                        let step = own.size.width / bars.len().max(1) as f32;
                        for (ix, (tall, color)) in bars.iter().enumerate() {
                            let here = ix == at;
                            let wide = (step - px(1.)).clamp(px(1.), px(10.));
                            let tall = own.size.height * *tall;
                            let x = own.left() + step * ix as f32 + (step - wide) / 2.;
                            let bar = Bounds::new(point(x, own.bottom() - tall), size(wide, tall));
                            let color = if here { *color } else { color.opacity(0.4) };
                            window.paint_quad(fill(bar, color).corner_radii(px(1.)));
                            if here {
                                let line = Bounds::new(
                                    point(x + wide / 2. - px(1.), own.top()),
                                    size(px(2.), own.size.height),
                                );
                                window.paint_quad(fill(line, head));
                            }
                        }
                    },
                )
                .size_full(),
            )
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                    window.focus(&this.focus);
                    this.go_near(event.position.x, cx);
                }),
            )
            .on_drag(
                DraggedResize {
                    id: "film-bar".into(),
                },
                |_, _, _, cx| cx.new(|_| gpui::EmptyView),
            )
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<DraggedResize>, _, cx| {
                    if event.drag(cx).id == "film-bar" {
                        this.go_near(event.event.position.x, cx);
                    }
                }),
            )
    }
}

impl Render for FilmView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let body = v_flex()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .bg(colors.editor);
        let Some(frame) = self.frames.get(self.at).cloned() else {
            return body.child(EmptyState::new(IconName::History, "Loading…", ""));
        };
        let commit = match &frame.source {
            Source::Commit(hash, _) => Some(hash.clone()),
            _ => None,
        };
        let when = match (&frame.source, frame.who.is_empty()) {
            (Source::Now, _) => String::new(),
            (_, true) => git::ago(frame.time),
            _ => format!("{} · {}", frame.who, git::ago(frame.time)),
        };
        let part = self.wanted(cx).is_some();
        let small = |text: String, color| Label::new(text).size(LabelSize::XSmall).color(color);
        let focused = self.focus.is_focused(window);
        body.child(
            h_flex()
                .flex_none()
                .h(ui::toolbar_height(cx))
                .px_2()
                .gap_2()
                .child(
                    IconButton::new(
                        "film-play",
                        if self.playing.is_some() {
                            IconName::Pause
                        } else {
                            IconName::Play
                        },
                    )
                    .size(ButtonSize::Compact)
                    .tooltip("Play, or press Space")
                    .on_click(cx.listener(|this, _, window, cx| {
                        window.focus(&this.focus);
                        this.play(cx)
                    })),
                )
                .child(
                    small(
                        format!("{} of {}", self.at + 1, self.frames.len()),
                        Color::Placeholder,
                    )
                    .mono(),
                )
                .child(
                    div().min_w_0().child(
                        Label::new(frame.title.clone())
                            .size(LabelSize::Small)
                            .truncate(),
                    ),
                )
                .child(small(when, Color::Muted))
                .child(small(format!("+{}", self.counts.0), Color::Success).mono())
                .child(small(format!("−{}", self.counts.1), Color::Danger).mono())
                .children(
                    self.issue
                        .clone()
                        .map(|issue| small(issue.into(), Color::Warning)),
                )
                .child(div().flex_1())
                .children(commit.map(|hash| {
                    Button::new("film-commit", "See the commit")
                        .icon(IconName::GitBranch)
                        .size(ButtonSize::Compact)
                        .on_click(move |_, window, cx| {
                            let hash = hash.clone();
                            act(window, cx, move |workspace, window, cx| {
                                workspace.reveal_commit(hash, window, cx)
                            })
                        })
                }))
                .when(frame.source != Source::Now, |this| {
                    this.child(
                        Button::new(
                            "film-restore",
                            if part {
                                "Bring back the selection"
                            } else {
                                "Bring back this version"
                            },
                        )
                        .style(ButtonStyle::Filled)
                        .icon(IconName::Undo)
                        .size(ButtonSize::Compact)
                        .disabled(self.shown != Some(self.at))
                        .on_click(cx.listener(|this, _, window, cx| this.restore(window, cx))),
                    )
                }),
        )
        .child(
            div()
                .border_b_1()
                .border_color(if focused {
                    colors.accent
                } else {
                    colors.border_variant
                })
                .child(self.render_bar(cx)),
        )
        .child(div().flex_1().min_h_0().child(self.editor.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_a_file_through_its_names() {
        let log = "\x1ec\x1fAna\x1f30\x1fthird\0\n4\t1\tsrc/new.rs\0\
                   \x1em\x1fAna\x1f25\x1fmerge\0\
                   \x1eb\x1fLeo\x1f20\x1fmove it\0\n0\t0\t\0old.rs\0src/new.rs\0\
                   \x1ea\x1fAna\x1f10\x1ffirst\0\n9\t0\told.rs\0";
        let frames = read_log(log, "src/new.rs");
        let names: Vec<_> = frames
            .iter()
            .map(|frame| match &frame.source {
                Source::Commit(hash, path) => format!("{hash} {path} {}", frame.size),
                _ => String::new(),
            })
            .collect();
        assert_eq!(
            names,
            [
                "a old.rs 9",
                "b src/new.rs 0",
                "m src/new.rs 0",
                "c src/new.rs 5"
            ]
        );
        let save = |time| Frame {
            source: Source::Saved("x".into()),
            time,
            title: "".into(),
            who: "".into(),
            size: 0,
        };
        let all = weave(frames, vec![save(15), save(40)]);
        let times: Vec<_> = all.iter().map(|frame| frame.time).collect();
        assert_eq!(times, [10, 15, 20, 25, 30, 40]);
        let kept = |now: &str| {
            let read = |source: &Source| match source {
                Source::Commit(hash, _) if hash == "a" => "x".into(),
                Source::Commit(..) => "y".into(),
                _ => "x".to_string(),
            };
            without_echoes(all.clone(), now, read).len()
        };
        assert_eq!((kept("z"), kept("x")), (5, 4));
    }

    #[test]
    fn brings_back_only_what_is_chosen() {
        let old = "const TAX = 1;\n\nfn a() {\n  one();\n}\n\nfn b() {\n  two();\n}\n";
        let many: String = (0..9)
            .map(|ix| format!("\nfn s{ix}() {{\n  step({ix});\n}}\n"))
            .collect();
        let now = format!("const TAX = 2;\n\nfn a() {{\n  one();\n  more();\n}}\n{many}");
        assert_eq!(bring_back(&now, old, None), old);
        assert_eq!(
            bring_back(&now, old, Some(&(0..1))),
            now.replace("TAX = 2", "TAX = 1")
        );
        assert_eq!(
            bring_back(&now, old, Some(&(2..5))),
            now.replace("  more();\n", "")
        );
        let renamed = now
            .replace("fn a()", "fn a(x)")
            .replace("  more();\n", "  two();\n");
        let two = "fn a() {\n  one();\n  two();\n}\n";
        assert_eq!(
            bring_back(&renamed, two, Some(&(0..4))),
            now.replace("  more();\n", "  two();\n")
        );
        let apart = "fn a() {\n  one();\n}\n\nfn s8() {\n  step(8);\n}\n";
        let back = bring_back(&now, apart, Some(&(0..7)));
        assert!(
            (0..9).all(|ix| back.contains(&format!("step({ix})"))),
            "{back}"
        );
        let back = bring_back(&now, old, Some(&(6..9)));
        assert!(back.contains("\nfn b() {\n  two();\n}\n"), "{back}");
        assert_eq!(back.replacen("fn b() {\n  two();\n}\n", "", 1), now);
        assert_eq!(bring_back(&back, old, Some(&(6..9))), back);
        assert_eq!(bring_back("a", "a\nb", Some(&(1..2))), "a\nb");
    }
}
