use std::{
    collections::HashMap,
    io::{Read, Seek, SeekFrom},
    ops::Range,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
    time::Duration,
};

use gpui::{
    Animation, AnimationExt, ClipboardItem, DragMoveEvent, FocusHandle, Focusable, PromptLevel,
    Subscription, Task, UniformListScrollHandle, ease_out_quint, uniform_list,
};
use regex::{Regex, RegexBuilder};
use ui::{
    EmptyState, ResizeHandle, WithBar,
    menu::{SelectNext, SelectPrevious},
    prelude::*,
};

use crate::{
    viewer::markdown::{self, Segment},
    workspace::{Target, act},
};

const MAX_READ: u64 = 32 * 1024 * 1024;
const LEVELS: [(&str, Level); 5] = [
    ("Errors", Level::Error),
    ("Warnings", Level::Warning),
    ("Info", Level::Info),
    ("Debug", Level::Debug),
    ("Other", Level::Other),
];

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Level {
    Error,
    Warning,
    Info,
    Debug,
    Other,
}

impl Level {
    fn parse(word: &str) -> Self {
        match word.to_uppercase().as_str() {
            "EMERGENCY" | "EMERG" | "ALERT" | "CRITICAL" | "CRIT" | "FATAL" | "ERROR" | "ERR"
            | "SEVERE" => Self::Error,
            "WARNING" | "WARN" => Self::Warning,
            "NOTICE" | "INFO" => Self::Info,
            "DEBUG" | "TRACE" | "VERBOSE" => Self::Debug,
            _ => Self::Other,
        }
    }

    fn color(self) -> Color {
        match self {
            Self::Error => Color::Danger,
            Self::Warning => Color::Warning,
            Self::Info => Color::Info,
            Self::Debug | Self::Other => Color::Muted,
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
struct Entry {
    range: Range<usize>,
    level: Level,
    tag: SharedString,
    time: SharedString,
    message: SharedString,
}

const WORDS: &str = "EMERGENCY|EMERG|ALERT|CRITICAL|CRIT|FATAL|ERROR|ERR|SEVERE|WARNING|WARN|NOTICE|INFO|DEBUG|TRACE|VERBOSE";

static HEADER: LazyLock<Regex> = LazyLock::new(|| {
    let time = r"\d{4}[-/]\d{2}[-/]\d{2}[T ]\d{2}:\d{2}:\d{2}(?:[.,]\d+)?(?: ?(?:Z|UTC|[+-]\d{2}:?\d{2}))?";
    Regex::new(&format!(
        r"(?i)^\[?({time})\]?:?\s*(?:\[?(?:([\w-]+)\.)?({WORDS})\]?\b\s*:?)?\s*(.*)$"
    ))
    .expect("valid pattern")
});
static WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!(r"(?i)\b({WORDS})\b")).expect("valid pattern"));
static FRAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^#(\d+) (?:(.+?)\((\d+)\): )?(.*)$").expect("valid pattern"));
static PLACE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(/[^\s:()]+):(\d+)").expect("valid pattern"));
static CLASS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\[object\] \(([\w\\]+)\(code: [^)]*\): (.*?)(?: at (/[^\s]+):(\d+)\))?$")
        .expect("valid pattern")
});

fn short(text: &str) -> SharedString {
    let context = text
        .find(" {\"")
        .filter(|ix| text[*ix..].contains("\"exception\":\"[object]"));
    let text = text[..context.unwrap_or(text.len())].trim();
    text.chars().take(400).collect::<String>().into()
}

fn json_entry(line: &str, range: Range<usize>) -> Option<Entry> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    let pick = |names: &[&str]| {
        names.iter().find_map(|name| match &value[name] {
            serde_json::Value::String(text) => Some(text.clone()),
            serde_json::Value::Number(number) => Some(number.to_string()),
            _ => None,
        })
    };
    let level = pick(&["level_name", "severity", "level", "lvl"]).unwrap_or_default();
    let level = match level.parse::<u64>() {
        Ok(number) if (50..100).contains(&number) || number >= 400 => "error".into(),
        Ok(40 | 300) => "warning".into(),
        Ok(30 | 200 | 250) => "info".into(),
        Ok(_) => "debug".into(),
        Err(_) => level,
    };
    Some(Entry {
        range,
        level: Level::parse(&level),
        tag: level.to_uppercase().into(),
        time: pick(&["datetime", "timestamp", "time", "ts", "@timestamp"])
            .unwrap_or_default()
            .chars()
            .take(23)
            .collect::<String>()
            .into(),
        message: short(&pick(&["message", "msg", "error"])?),
    })
}

fn parse(text: &str, offset: usize, dated: &mut bool) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    let mut at = offset;
    for line in text.split_inclusive('\n') {
        let range = at..at + line.len();
        at = range.end;
        let body = line.trim_end();
        let first = body.as_bytes().first().copied().unwrap_or(b' ');
        if (first == b'[' || first.is_ascii_digit())
            && let Some(found) = HEADER.captures(body)
        {
            *dated = true;
            let rest = found.get(4).map_or("", |part| part.as_str());
            let word = found.get(3).map(|part| part.as_str()).or_else(|| {
                WORD.find(&rest[..rest.floor_char_boundary(160)])
                    .map(|part| part.as_str())
            });
            out.push(Entry {
                range,
                level: word.map_or(Level::Other, Level::parse),
                tag: word.unwrap_or("LOG").to_uppercase().into(),
                time: found[1].chars().take(23).collect::<String>().into(),
                message: short(rest),
            });
            continue;
        }
        if first == b'{'
            && let Some(entry) = json_entry(body, range.clone())
        {
            *dated = true;
            out.push(entry);
            continue;
        }
        if *dated && let Some(last) = out.last_mut() {
            last.range.end = range.end;
            if last.message.is_empty() {
                last.message = short(body);
            }
            continue;
        }
        if body.trim().is_empty() {
            continue;
        }
        let word = WORD
            .find(&body[..body.floor_char_boundary(160)])
            .map(|part| part.as_str());
        out.push(Entry {
            range,
            level: word.map_or(Level::Other, Level::parse),
            tag: word.unwrap_or("LOG").to_uppercase().into(),
            time: "".into(),
            message: short(body),
        });
    }
    out
}

struct Frame {
    number: String,
    place: Option<(PathBuf, usize)>,
    call: String,
}

struct Detail {
    title: String,
    class: Option<String>,
    place: Option<(PathBuf, usize)>,
    frames: Vec<Frame>,
    rest: Vec<Segment>,
}

fn detail(raw: &str, message: &str) -> Detail {
    let header = raw.lines().next().unwrap_or_default();
    let object = raw
        .lines()
        .find_map(|line| CLASS.captures(line.trim_end_matches(['"', '}'])));
    let class = object.as_ref().map(|found| found[1].to_string());
    let place = object
        .as_ref()
        .and_then(|found| {
            Some((
                found.get(3)?.as_str().into(),
                found.get(4)?.as_str().parse().ok()?,
            ))
        })
        .or_else(|| {
            PLACE
                .captures(raw)
                .and_then(|found| Some((found[1].into(), found[2].parse().ok()?)))
        });
    let mut frames = Vec::new();
    let mut rest = String::new();
    for line in raw.lines().skip(1) {
        match FRAME.captures(line.trim()) {
            Some(found) => frames.push(Frame {
                number: found[1].into(),
                place: found.get(2).zip(found.get(3)).and_then(|(path, line)| {
                    Some((path.as_str().into(), line.as_str().parse().ok()?))
                }),
                call: found[4].trim_end_matches("\"}").to_string(),
            }),
            None if line.trim().is_empty()
                || line.contains("[stacktrace]")
                || line.trim() == "\"}" => {}
            None => {
                rest.push_str(line);
                rest.push('\n');
            }
        }
    }
    let context = header
        .find('{')
        .filter(|_| !header.contains("{\"exception\""))
        .and_then(|ix| {
            let value: serde_json::Value = serde_json::from_str(header[ix..].trim()).ok()?;
            serde_json::to_string_pretty(&value).ok()
        });
    let title = match (&context, message.find(" {")) {
        (Some(_), Some(ix)) => message[..ix].to_string(),
        _ => message.to_string(),
    };
    let mut segments = Vec::new();
    segments.extend(context.map(|context| markdown::code_segment(&context, "json")));
    if !rest.trim().is_empty() {
        segments.push(markdown::code_segment(rest.trim_end(), "log"));
    }
    Detail {
        title,
        class,
        place,
        frames,
        rest: segments,
    }
}

pub fn find_file(root: Option<&Path>, path: &Path) -> Option<PathBuf> {
    if path.is_file() && root.is_none_or(|root| path.starts_with(root)) {
        return Some(path.to_path_buf());
    }
    let root = root?;
    let parts: Vec<_> = path.components().skip(1).collect();
    (0..parts.len())
        .map(|skip| root.join(parts[skip..].iter().collect::<PathBuf>()))
        .find(|path| path.is_file())
        .or_else(|| path.is_file().then(|| path.to_path_buf()))
}

pub struct LogView {
    pub path: PathBuf,
    root: Option<Arc<Path>>,
    text: String,
    end: u64,
    cut: bool,
    dated: bool,
    entries: Vec<Entry>,
    shown: Vec<(usize, usize)>,
    hidden: Vec<Level>,
    search: Entity<TextInput>,
    grouped: bool,
    oldest_first: bool,
    selected: Option<usize>,
    detail: Option<Detail>,
    height: Option<Pixels>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    _poll: Task<()>,
    _subscription: Subscription,
}

impl Focusable for LogView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn read(path: &Path, from: u64) -> std::io::Result<(String, u64, bool)> {
    let mut file = std::fs::File::open(path)?;
    let length = file.metadata()?.len();
    let start = from.max(length.saturating_sub(MAX_READ));
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(MAX_READ + 1024).read_to_end(&mut bytes)?;
    let end = start + bytes.len() as u64;
    let cut = start > from;
    if cut {
        let line = bytes
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(0, |ix| ix + 1);
        bytes.drain(..line);
    }
    Ok((String::from_utf8_lossy(&bytes).into_owned(), end, cut))
}

impl LogView {
    pub fn new(path: PathBuf, root: Option<Arc<Path>>, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("Search messages and traces")
                .icon(IconName::Search)
                .compact()
        });
        let subscription = cx.subscribe(&search, |this, _, _, cx| {
            this.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
            this.filter(cx)
        });
        let watched = path.clone();
        let poll = cx.spawn(async move |this, cx| {
            loop {
                let Ok(from) = this.read_with(cx, |this, _| this.end) else {
                    return;
                };
                let path = watched.clone();
                let loaded = cx
                    .background_executor()
                    .spawn(async move {
                        let length = std::fs::metadata(&path).map_or(0, |data| data.len());
                        match length.cmp(&from) {
                            std::cmp::Ordering::Equal => None,
                            std::cmp::Ordering::Less => Some((true, read(&path, 0))),
                            std::cmp::Ordering::Greater => Some((from == 0, read(&path, from))),
                        }
                    })
                    .await;
                if let Some((fresh, Ok((text, end, cut)))) = loaded {
                    let updated = this.update(cx, |this, cx| {
                        this.receive(text, end, cut, fresh || cut, cx)
                    });
                    if updated.is_err() {
                        return;
                    }
                }
                cx.background_executor()
                    .timer(Duration::from_millis(1000))
                    .await;
            }
        });
        Self {
            path,
            root,
            text: String::new(),
            end: 0,
            cut: false,
            dated: false,
            entries: Vec::new(),
            shown: Vec::new(),
            hidden: Vec::new(),
            search,
            grouped: false,
            oldest_first: false,
            selected: None,
            detail: None,
            height: None,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            _poll: poll,
            _subscription: subscription,
        }
    }

    fn receive(&mut self, text: String, end: u64, cut: bool, fresh: bool, cx: &mut Context<Self>) {
        if fresh || self.text.len() > 2 * MAX_READ as usize {
            self.text.clear();
            self.entries.clear();
            self.selected = None;
            self.detail = None;
            self.dated = false;
            self.cut = cut;
        }
        self.end = end;
        self.text.push_str(&text);
        let from = self.entries.pop().map_or(0, |entry| entry.range.start);
        let fresh = parse(&self.text[from..], from, &mut self.dated);
        self.entries.extend(fresh);
        self.filter(cx);
    }

    fn filter(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).text().trim().to_string();
        let pattern = (!query.is_empty())
            .then(|| {
                RegexBuilder::new(&regex::escape(&query))
                    .case_insensitive(true)
                    .build()
                    .ok()
            })
            .flatten();
        let hits = |entry: &Entry| {
            !self.hidden.contains(&entry.level)
                && pattern
                    .as_ref()
                    .is_none_or(|pattern| pattern.is_match(&self.text[entry.range.clone()]))
        };
        let mut shown: Vec<(usize, usize)> = (0..self.entries.len())
            .rev()
            .filter(|ix| hits(&self.entries[*ix]))
            .map(|ix| (ix, 1))
            .collect();
        if self.grouped {
            let mut places: HashMap<&SharedString, usize> = HashMap::new();
            let mut groups: Vec<(usize, usize)> = Vec::new();
            for (ix, _) in &shown {
                match places.get(&self.entries[*ix].message) {
                    Some(place) => groups[*place].1 += 1,
                    None => {
                        places.insert(&self.entries[*ix].message, groups.len());
                        groups.push((*ix, 1));
                    }
                }
            }
            shown = groups;
        }
        if self.oldest_first {
            shown.reverse();
        }
        self.shown = shown;
        cx.notify();
    }

    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(entry) = self.entries.get(ix) else {
            return;
        };
        self.selected = Some(ix);
        self.detail = Some(detail(&self.text[entry.range.clone()], &entry.message));
        cx.notify();
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let at = self
            .selected
            .and_then(|selected| self.shown.iter().position(|(ix, _)| *ix == selected));
        let next = at.map_or(0, |at| {
            at.saturating_add_signed(by)
                .min(self.shown.len().saturating_sub(1))
        });
        if let Some((ix, _)) = self.shown.get(next).copied() {
            self.scroll
                .scroll_to_item(next, gpui::ScrollStrategy::Center);
            self.select(ix, cx);
        }
    }

    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("Empty “{name}”?"),
            Some("Every entry is deleted from the file. This cannot be undone."),
            &["Empty the log", "Cancel"],
            cx,
        );
        let path = self.path.clone();
        cx.spawn_in(window, async move |_, cx| {
            if answer.await == Ok(0)
                && let Err(error) = std::fs::OpenOptions::new()
                    .write(true)
                    .truncate(true)
                    .open(&path)
            {
                cx.update(|window, cx| {
                    act(window, cx, move |workspace, _, cx| {
                        workspace.toast(format!("The log could not be emptied: {error}"), true, cx)
                    })
                })
                .ok();
            }
        })
        .detach();
    }

    fn render_rows(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let colors = cx.theme().colors;
        range
            .filter_map(|row| {
                let (ix, count) = *self.shown.get(row)?;
                let entry = self.entries.get(ix)?;
                let color = entry.level.color();
                Some(
                    h_flex()
                        .id(("log", row))
                        .w_full()
                        .h(ui::fit(28., 23.))
                        .px_3()
                        .gap_3()
                        .cursor_pointer()
                        .map(|this| {
                            if self.selected == Some(ix) {
                                this.bg(colors.element_selected)
                            } else {
                                this.hover(|style| style.bg(colors.element_hover))
                            }
                        })
                        .child(
                            div()
                                .flex_none()
                                .w(px(3.))
                                .h(rems_from_px(16.))
                                .rounded_full()
                                .bg(color.hsla(cx)),
                        )
                        .child(
                            div().flex_none().w(rems_from_px(150.)).child(
                                Label::new(entry.time.clone())
                                    .size(LabelSize::XSmall)
                                    .color(Color::Muted)
                                    .mono(),
                            ),
                        )
                        .child(
                            div().flex_none().w(rems_from_px(74.)).child(
                                Label::new(entry.tag.clone())
                                    .size(LabelSize::XSmall)
                                    .semibold()
                                    .color(color),
                            ),
                        )
                        .child(
                            div().flex_1().min_w_0().child(
                                Label::new(entry.message.clone())
                                    .size(LabelSize::Small)
                                    .truncate(),
                            ),
                        )
                        .when(count > 1, |this| {
                            this.child(
                                div().px_1p5().rounded_md().bg(colors.element).child(
                                    Label::new(format!("×{count}"))
                                        .size(LabelSize::XSmall)
                                        .color(Color::Muted),
                                ),
                            )
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            window.focus(&this.focus);
                            this.select(ix, cx);
                        }))
                        .into_any_element(),
                )
            })
            .collect()
    }

    fn place(&self, id: ElementId, path: &Path, line: usize, cx: &App) -> AnyElement {
        let colors = cx.theme().colors;
        let file = find_file(self.root.as_deref(), path);
        let own = !path
            .components()
            .any(|part| part.as_os_str() == "vendor" || part.as_os_str() == "node_modules");
        let shown = match (&file, &self.root) {
            (Some(file), Some(root)) => file
                .strip_prefix(root)
                .unwrap_or(file)
                .display()
                .to_string(),
            _ => path.display().to_string(),
        };
        div()
            .id(id)
            .font_mono(cx)
            .text_size(LabelSize::Small.px())
            .text_color(match (&file, own) {
                (Some(_), true) => colors.text_accent,
                (_, true) => colors.text,
                _ => colors.text_muted,
            })
            .child(format!("{shown}:{line}"))
            .when_some(file, |this, file| {
                this.cursor_pointer()
                    .hover(|style| style.underline())
                    .on_click(move |_, window, cx| {
                        let file = file.clone();
                        act(window, cx, move |workspace, window, cx| {
                            workspace.open(file, Some(Target::Line(line, 1)), window, cx)
                        });
                    })
            })
            .into_any_element()
    }

    fn render_detail(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let entry = self.entries.get(self.selected?)?;
        let detail = self.detail.as_ref()?;
        let colors = cx.theme().colors;
        let raw = self.text[entry.range.clone()].trim_end().to_string();
        let height = self.height.unwrap_or(window.viewport_size().height * 0.48);
        let question: String = raw.chars().take(6000).collect();
        let body =
            v_flex()
                .id("log-detail")
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scroll()
                .p_4()
                .gap_3()
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Label::new(entry.tag.clone())
                                .size(LabelSize::Small)
                                .semibold()
                                .color(entry.level.color()),
                        )
                        .child(
                            Label::new(entry.time.clone())
                                .size(LabelSize::Small)
                                .color(Color::Muted)
                                .mono(),
                        )
                        .children(detail.class.clone().map(|class| {
                            Label::new(class)
                                .size(LabelSize::Small)
                                .color(Color::Accent)
                                .mono()
                        })),
                )
                .child(
                    div()
                        .text_size(rems_from_px(14.))
                        .line_height(rems_from_px(21.))
                        .font_weight(FontWeight::MEDIUM)
                        .child(detail.title.clone()),
                )
                .children(
                    detail
                        .place
                        .as_ref()
                        .map(|(path, line)| self.place("log-place".into(), path, *line, cx)),
                )
                .when(!detail.rest.is_empty(), |this| {
                    this.child(markdown::render(
                        "log-rest".into(),
                        &detail.rest,
                        &mut crate::agent::prose::Weave::loose(window),
                        cx,
                    ))
                })
                .when(!detail.frames.is_empty(), |this| {
                    this.child(
                        Label::new("Stack trace")
                            .size(LabelSize::XSmall)
                            .semibold()
                            .color(Color::Muted),
                    )
                    .child(
                        v_flex()
                            .gap_1()
                            .children(detail.frames.iter().take(200).enumerate().map(
                                |(ix, frame)| {
                                    h_flex()
                                        .items_start()
                                        .gap_3()
                                        .child(
                                            div().flex_none().w(rems_from_px(26.)).child(
                                                Label::new(frame.number.clone())
                                                    .size(LabelSize::XSmall)
                                                    .color(Color::Placeholder)
                                                    .mono(),
                                            ),
                                        )
                                        .child(
                                            v_flex()
                                                .flex_1()
                                                .min_w_0()
                                                .children(frame.place.as_ref().map(
                                                    |(path, line)| {
                                                        self.place(
                                                            ("log-frame", ix).into(),
                                                            path,
                                                            *line,
                                                            cx,
                                                        )
                                                    },
                                                ))
                                                .child(
                                                    Label::new(frame.call.clone())
                                                        .size(LabelSize::XSmall)
                                                        .color(Color::Muted)
                                                        .mono()
                                                        .truncate(),
                                                ),
                                        )
                                },
                            )),
                    )
                });
        let panel = v_flex()
            .flex_none()
            .w_full()
            .overflow_hidden()
            .bg(colors.surface)
            .child(ResizeHandle::horizontal("log-detail"))
            .child(
                h_flex()
                    .flex_none()
                    .px_2()
                    .pt_1()
                    .gap_1()
                    .justify_end()
                    .child(Button::new("log-ask", "Ask agent").icon(IconName::Sparkles).size(ButtonSize::Compact).style(ButtonStyle::Ghost).on_click(
                        move |_, window, cx| {
                            let text = format!("Find the cause of this log entry and fix it:\n\n```\n{question}\n```");
                            act(window, cx, move |workspace, window, cx| workspace.draft_for_agent(text, window, cx));
                        },
                    ))
                    .child(IconButton::new("log-copy", IconName::Copy).size(ButtonSize::Compact).tooltip("Copy the whole entry").on_click(
                        move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(raw.clone())),
                    ))
                    .child(IconButton::new("log-close", IconName::Close).size(ButtonSize::Compact).tooltip("Close").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.selected = None;
                            cx.notify();
                        }),
                    )),
            )
            .child(body);
        Some(rise("log-rise", panel, height))
    }
}

pub fn rise(id: &'static str, panel: Div, height: Pixels) -> AnyElement {
    let animation = Animation::new(Duration::from_millis(220)).with_easing(ease_out_quint());
    panel
        .with_animation(id, animation, move |panel, progress| {
            panel.h(height * progress)
        })
        .into_any_element()
}

impl Render for LogView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let mut counts: HashMap<Level, usize> = HashMap::new();
        for entry in &self.entries {
            *counts.entry(entry.level).or_default() += 1;
        }
        let levels = LEVELS
            .into_iter()
            .filter(|(_, level)| counts.contains_key(level))
            .map(|(name, level)| {
                let on = !self.hidden.contains(&level);
                h_flex()
                    .id(name)
                    .h(rems_from_px(24.))
                    .px_2()
                    .gap_1p5()
                    .rounded_md()
                    .border_1()
                    .border_color(if on {
                        colors.border
                    } else {
                        colors.border_variant
                    })
                    .when(on, |this| this.bg(colors.element))
                    .when(!on, |this| this.opacity(0.5))
                    .cursor_pointer()
                    .child(div().size(px(7.)).rounded_full().bg(level.color().hsla(cx)))
                    .child(Label::new(name).size(LabelSize::Small))
                    .child(
                        Label::new(counts[&level].to_string())
                            .size(LabelSize::XSmall)
                            .color(Color::Muted),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        match this.hidden.iter().position(|hidden| *hidden == level) {
                            Some(ix) => {
                                this.hidden.remove(ix);
                            }
                            None => this.hidden.push(level),
                        }
                        this.filter(cx);
                    }))
            });
        let levels: Vec<_> = levels.collect();
        let count = self.shown.len();
        v_flex()
            .size_full()
            .key_context("LogView")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &crate::editor::Find, window, cx| {
                this.search.read(cx).focus(window)
            }))
            .bg(colors.editor)
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.step(-1, cx)))
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<DraggedResize>, _, cx| {
                    if event.drag(cx).id.as_ref() == "log-detail" {
                        this.height = Some(
                            (event.bounds.bottom() - event.event.position.y)
                                .clamp(px(120.), event.bounds.size.height - px(120.)),
                        );
                        cx.notify();
                    }
                }),
            )
            .child(
                h_flex()
                    .flex_none()
                    .h(ui::density_rems(44., 34., cx))
                    .px_3()
                    .gap_2()
                    .overflow_hidden()
                    .border_b_1()
                    .border_color(colors.border_variant)
                    .children(levels)
                    .child(div().flex_1())
                    .when(self.cut, |this| {
                        this.child(
                            Label::new("Last 32 MB")
                                .size(LabelSize::XSmall)
                                .color(Color::Warning),
                        )
                    })
                    .child(
                        div()
                            .w(rems_from_px(260.))
                            .min_w(rems_from_px(120.))
                            .child(self.search.clone()),
                    )
                    .child(
                        IconButton::new("log-group", IconName::Layers)
                            .size(ButtonSize::Compact)
                            .selected(self.grouped)
                            .tooltip("Group repeated messages")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.grouped = !this.grouped;
                                this.filter(cx);
                            })),
                    )
                    .child(
                        IconButton::new(
                            "log-order",
                            if self.oldest_first {
                                IconName::SortAsc
                            } else {
                                IconName::SortDesc
                            },
                        )
                        .size(ButtonSize::Compact)
                        .tooltip(if self.oldest_first {
                            "Oldest first"
                        } else {
                            "Newest first"
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.oldest_first = !this.oldest_first;
                            this.filter(cx);
                        })),
                    )
                    .child(
                        IconButton::new("log-clear", IconName::Trash)
                            .size(ButtonSize::Compact)
                            .tooltip("Empty the log file")
                            .on_click(cx.listener(|this, _, window, cx| this.clear(window, cx))),
                    ),
            )
            .child(if count == 0 {
                let (title, text) = match (self.end, self.entries.is_empty()) {
                    (0, _) => ("The log is empty", "New entries appear here on their own."),
                    (_, true) => ("No entries", "Nothing in this file looks like a log entry."),
                    _ => (
                        "Nothing matches",
                        "Change the search or turn a level back on.",
                    ),
                };
                div()
                    .flex_1()
                    .child(EmptyState::new(IconName::List, title, text))
                    .into_any_element()
            } else {
                uniform_list(
                    "log-rows",
                    count,
                    cx.processor(|this, range: Range<usize>, _, cx| this.render_rows(range, cx)),
                )
                .track_scroll(self.scroll.clone())
                .size_full()
                .into_any_element()
                .with_bar("log-bar", &self.scroll)
                .into_any_element()
            })
            .children(self.render_detail(window, cx))
    }
}

pub fn is_log(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    name.ends_with(".log")
        || name.contains(".log.") && name.chars().next_back().is_some_and(|c| c.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LARAVEL: &str = "[2026-12-18 10:00:00] local.ERROR: Call to a member {\"userId\":4,\"exception\":\"[object] (Error(code: 0): Call to a member at /var/www/app/Models/User.php:12)\n[stacktrace]\n#0 /var/www/vendor/laravel/x.php(33): App\\\\User->go()\n#1 {main}\n\"} \n[2026-12-18 10:00:01] local.INFO: Saved {\"id\":7} \n";

    #[test]
    fn laravel() {
        let mut dated = false;
        let entries = parse(LARAVEL, 0, &mut dated);
        assert_eq!(entries.len(), 2);
        assert_eq!(
            (entries[0].level, entries[0].tag.as_ref()),
            (Level::Error, "ERROR")
        );
        assert_eq!(entries[0].time, "2026-12-18 10:00:00");
        let found = detail(&LARAVEL[entries[0].range.clone()], &entries[0].message);
        assert_eq!(found.class.as_deref(), Some("Error"));
        assert_eq!(
            found.place,
            Some(("/var/www/app/Models/User.php".into(), 12))
        );
        assert_eq!(found.frames.len(), 2);
        assert_eq!(
            found.frames[0].place,
            Some(("/var/www/vendor/laravel/x.php".into(), 33))
        );
        let info = detail(&LARAVEL[entries[1].range.clone()], &entries[1].message);
        assert_eq!(info.title, "Saved");
        assert_eq!(info.rest.len(), 1);
    }

    #[test]
    fn other_formats() {
        let mut dated = false;
        let lines = parse("starting\nWARN: slow\n", 0, &mut dated);
        assert_eq!(
            lines.iter().map(|entry| entry.level).collect::<Vec<_>>(),
            [Level::Other, Level::Warning]
        );
        let json = parse(
            "{\"level\":50,\"time\":1,\"msg\":\"boom\"}\n2026-12-18T10:00:00.123Z error: bad\n  at x\n",
            0,
            &mut dated,
        );
        assert_eq!(json.len(), 2);
        assert_eq!(json[0].message, "boom");
        assert_eq!((json[0].level, json[1].level), (Level::Error, Level::Error));
        assert_eq!(json[1].time, "2026-12-18T10:00:00.123");
    }

    #[test]
    fn container_paths_map_to_the_project() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        assert_eq!(
            find_file(Some(root), "/var/www/html/src/main.rs".as_ref()),
            Some(root.join("src/main.rs"))
        );
        assert_eq!(find_file(Some(root), "/var/www/nope.rs".as_ref()), None);
    }
}
