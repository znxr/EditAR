use std::{
    collections::HashMap,
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use gpui::{
    AnyView, ClipboardItem, FocusHandle, Focusable, FontStyle, HighlightStyle, KeyDownEvent,
    ListAlignment, ListOffset, ListState, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ObjectFit, StrikethroughStyle, Subscription, UnderlineStyle, WeakEntity, img,
    list,
};
use pulldown_cmark::{
    Alignment, BlockQuoteKind, CodeBlockKind, CowStr, Event, HeadingLevel, Options, Parser, Tag,
    TagEnd,
};
use regex::Regex;
use ui::{EmptyState, prelude::*};

use crate::{
    agent::prose::{self, Key, Page, Spot, Unit},
    editor::{Alternate, Editor, EditorEvent},
    settings,
    viewer::figures::{self, Figure},
    viewer::image_view::ImageView,
    viewer::markdown,
    workspace::act,
};

#[derive(Clone, Copy, Default, PartialEq)]
struct Look {
    bold: bool,
    italic: bool,
    strike: bool,
    code: bool,
}

#[derive(Clone, Default)]
struct Rich {
    text: String,
    math: Vec<(Range<usize>, String)>,
    looks: Vec<(Range<usize>, Look, Option<usize>)>,
    links: Vec<Arc<str>>,
}

enum Piece {
    Heading(u8, Rich),
    Text(Rich),
    Item {
        mark: Mark,
        depth: usize,
        body: Rich,
    },
    Code(
        SharedString,
        Vec<(Range<usize>, crate::editor::syntax::Kind)>,
    ),
    Math(String),
    Diagram(String),
    Image(String, String),
    Table(Vec<Alignment>, Vec<Vec<Rich>>),
    Rule,
}

#[derive(Clone)]
enum Mark {
    Bullet,
    Number(u64),
    Task(bool),
    None,
}

struct Block {
    piece: Piece,
    quote: usize,
    alert: Option<BlockQuoteKind>,
}

fn options() -> Options {
    Options::ENABLE_MATH
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_GFM
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS
}

fn attribute(html: &str, name: &str) -> Option<String> {
    let at = html.find(&format!("{name}="))? + name.len() + 1;
    let quote = html[at..].chars().next().filter(|c| "\"'".contains(*c))?;
    html[at + 1..].split(quote).next().map(str::to_string)
}

fn slug(text: &str) -> String {
    text.trim()
        .to_lowercase()
        .chars()
        .filter_map(|c| {
            if c == ' ' {
                Some('-')
            } else {
                (c.is_alphanumeric() || c == '-' || c == '_').then_some(c)
            }
        })
        .collect()
}

fn fence(info: &str) -> &str {
    info.split([' ', '{', ',']).next().unwrap_or_default()
}

fn parse(source: &str) -> (Vec<Block>, HashMap<String, usize>) {
    let mut anchors = HashMap::new();
    let mut out: Vec<Block> = Vec::new();
    let mut rich = Rich::default();
    let mut look = Look::default();
    let mut link: Option<usize> = None;
    let mut lists: Vec<Option<u64>> = Vec::new();
    let mut mark: Option<Mark> = None;
    let (mut quote, mut alert) = (0usize, None);
    let mut heading = 0u8;
    let mut code: Option<(String, String)> = None;
    let mut image: Option<(String, String)> = None;
    let mut table: Option<(Vec<Alignment>, Vec<Vec<Rich>>)> = None;
    let mut skip = false;
    let push_text = |rich: &mut Rich, text: &str, look: Look, link: Option<usize>| {
        let start = rich.text.len();
        rich.text.push_str(text);
        if look != Look::default() || link.is_some() {
            rich.looks.push((start..rich.text.len(), look, link));
        }
    };
    for event in Parser::new_ext(source, options()) {
        macro_rules! flush {
            () => {
                if !rich.text.trim().is_empty()
                    || matches!(mark, Some(Mark::Task(_) | Mark::Bullet | Mark::Number(_)))
                {
                    let body = std::mem::take(&mut rich);
                    if heading > 0 {
                        let name = slug(&body.text);
                        let twin = (1..)
                            .map(|ix| format!("{name}-{ix}"))
                            .find(|name| !anchors.contains_key(name))
                            .unwrap_or_default();
                        anchors.insert(
                            if anchors.contains_key(&name) {
                                twin
                            } else {
                                name
                            },
                            out.len(),
                        );
                    }
                    let piece = match (heading, lists.len()) {
                        (level, _) if level > 0 => Piece::Heading(level, body),
                        (_, 0) => Piece::Text(body),
                        (_, depth) => Piece::Item {
                            mark: mark.take().unwrap_or(Mark::None),
                            depth,
                            body,
                        },
                    };
                    out.push(Block {
                        piece,
                        quote,
                        alert,
                    });
                }
                rich = Rich::default();
            };
        }
        match event {
            Event::Start(tag) => match tag {
                Tag::Heading { level, .. } => {
                    flush!();
                    heading = match level {
                        HeadingLevel::H1 => 1,
                        HeadingLevel::H2 => 2,
                        HeadingLevel::H3 => 3,
                        HeadingLevel::H4 => 4,
                        _ => 5,
                    };
                }
                Tag::BlockQuote(kind) => {
                    flush!();
                    quote += 1;
                    alert = kind.or(alert);
                }
                Tag::CodeBlock(kind) => {
                    flush!();
                    code = Some((
                        if let CodeBlockKind::Fenced(info) = kind {
                            info.to_string()
                        } else {
                            String::new()
                        },
                        String::new(),
                    ));
                }
                Tag::List(start) => {
                    flush!();
                    lists.push(start);
                }
                Tag::Item => {
                    flush!();
                    mark = Some(match lists.last_mut() {
                        Some(Some(number)) => {
                            *number += 1;
                            Mark::Number(*number - 1)
                        }
                        _ => Mark::Bullet,
                    });
                }
                Tag::Table(alignment) => {
                    flush!();
                    table = Some((alignment, Vec::new()));
                }
                Tag::TableHead | Tag::TableRow => {
                    table.iter_mut().for_each(|(_, rows)| rows.push(Vec::new()))
                }
                Tag::Emphasis => look.italic = true,
                Tag::Strong => look.bold = true,
                Tag::Strikethrough => look.strike = true,
                Tag::Link { dest_url, .. } => {
                    rich.links.push(dest_url.to_string().into());
                    link = Some(rich.links.len() - 1);
                }
                Tag::Image { dest_url, .. } => image = Some((dest_url.to_string(), String::new())),
                Tag::MetadataBlock(_) => skip = true,
                Tag::FootnoteDefinition(name) => {
                    flush!();
                    anchors.insert(format!("note-{name}"), out.len());
                    push_text(
                        &mut rich,
                        &format!("{name}. "),
                        Look { bold: true, ..look },
                        None,
                    );
                }
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Heading(_) => {
                    flush!();
                    heading = 0;
                }
                TagEnd::Paragraph | TagEnd::Item => {
                    flush!();
                    if tag == TagEnd::Item {
                        mark = None;
                    }
                }
                TagEnd::BlockQuote(_) => {
                    flush!();
                    quote -= 1;
                    if quote == 0 {
                        alert = None;
                    }
                }
                TagEnd::CodeBlock => {
                    if let Some((info, text)) = code.take() {
                        let text = text.trim_end_matches('\n').to_string();
                        let piece = match (fence(&info), markdown::colored(&text, &info)) {
                            ("mermaid", _) => Piece::Diagram(text),
                            ("math" | "katex", _) => Piece::Math(text),
                            (_, (text, runs)) => Piece::Code(text, runs),
                        };
                        out.push(Block {
                            piece,
                            quote,
                            alert,
                        });
                    }
                }
                TagEnd::List(_) => {
                    flush!();
                    lists.pop();
                }
                TagEnd::TableCell => {
                    let cell = std::mem::take(&mut rich);
                    table
                        .iter_mut()
                        .filter_map(|(_, rows)| rows.last_mut())
                        .for_each(|row| row.push(cell.clone()));
                }
                TagEnd::Table => {
                    if let Some((alignment, rows)) = table.take() {
                        out.push(Block {
                            piece: Piece::Table(alignment, rows),
                            quote,
                            alert,
                        });
                    }
                }
                TagEnd::Emphasis => look.italic = false,
                TagEnd::Strong => look.bold = false,
                TagEnd::Strikethrough => look.strike = false,
                TagEnd::Link => link = None,
                TagEnd::Image => {
                    if let Some((source, label)) = image.take() {
                        let pending = std::mem::take(&mut rich);
                        if !pending.text.trim().is_empty() {
                            rich = pending;
                            flush!();
                        }
                        out.push(Block {
                            piece: Piece::Image(source, label),
                            quote,
                            alert,
                        });
                    }
                }
                TagEnd::MetadataBlock(_) => skip = false,
                _ => {}
            },
            Event::Text(text) if !skip => match (&mut code, &mut image) {
                (Some((_, body)), _) => body.push_str(&text),
                (_, Some((_, label))) => label.push_str(&text),
                _ => push_text(&mut rich, &text, look, link),
            },
            Event::Code(text) => push_text(&mut rich, &text, Look { code: true, ..look }, link),
            Event::SoftBreak => push_text(&mut rich, " ", look, link),
            Event::HardBreak => push_text(&mut rich, "\n", look, link),
            Event::DisplayMath(text) if heading == 0 && table.is_none() => {
                flush!();
                out.push(Block {
                    piece: Piece::Math(text.to_string()),
                    quote,
                    alert,
                });
            }
            Event::InlineMath(text) | Event::DisplayMath(text) => {
                let start = rich.text.len();
                rich.text.push_str(&format!("${text}$"));
                rich.math.push((start..rich.text.len(), text.to_string()));
            }
            Event::FootnoteReference(name) => {
                rich.links.push(format!("#note-{name}").into());
                let link = Some(rich.links.len() - 1);
                push_text(&mut rich, &format!("[{name}]"), look, link);
            }
            Event::Rule => out.push(Block {
                piece: Piece::Rule,
                quote,
                alert,
            }),
            Event::TaskListMarker(done) => mark = Some(Mark::Task(done)),
            Event::Html(html) | Event::InlineHtml(html) => {
                if html.contains("<img")
                    && let Some(source) = attribute(&html, "src")
                {
                    out.push(Block {
                        piece: Piece::Image(source, attribute(&html, "alt").unwrap_or_default()),
                        quote,
                        alert,
                    });
                } else if html.starts_with("<br") {
                    push_text(&mut rich, "\n", look, link);
                }
            }
            _ => {}
        }
    }
    if !rich.text.trim().is_empty() {
        out.push(Block {
            piece: Piece::Text(rich),
            quote,
            alert,
        });
    }
    (out, anchors)
}

impl Block {
    fn texts(&self) -> Vec<(usize, &str, Option<&Rich>)> {
        match &self.piece {
            Piece::Heading(_, rich) | Piece::Text(rich) | Piece::Item { body: rich, .. } => {
                vec![(0, rich.text.as_str(), Some(rich))]
            }
            Piece::Code(text, _) => vec![(0, text.as_ref(), None)],
            Piece::Table(_, rows) => rows
                .iter()
                .enumerate()
                .flat_map(|(line, row)| {
                    row.iter().enumerate().map(move |(column, cell)| {
                        (line * COLUMNS + column, cell.text.as_str(), Some(cell))
                    })
                })
                .collect(),
            _ => Vec::new(),
        }
    }
}

const COLUMNS: usize = 1000;

type Drawn = Option<Result<Figure, String>>;

pub struct MarkdownView {
    editor: WeakEntity<Editor>,
    version: Option<usize>,
    blocks: Rc<Vec<Block>>,
    anchors: HashMap<String, usize>,
    list: ListState,
    page: Page,
    picked: Option<(Spot, Spot)>,
    pattern: Option<Regex>,
    matches: Vec<(Key, Range<usize>)>,
    at: Option<usize>,
    settling: bool,
    dragging: bool,
    over: bool,
    figures: HashMap<(String, u32), Drawn>,
    look: (gpui::Hsla, gpui::Hsla),
    focus: FocusHandle,
    _subscription: Subscription,
}

impl Focusable for MarkdownView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl MarkdownView {
    fn new(editor: &Entity<Editor>, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            editor: editor.downgrade(),
            version: None,
            blocks: Rc::default(),
            anchors: HashMap::new(),
            page: Page::default(),
            picked: None,
            pattern: None,
            matches: Vec::new(),
            at: None,
            settling: false,
            dragging: false,
            over: false,
            figures: HashMap::new(),
            look: Default::default(),
            list: ListState::new(0, ListAlignment::Top, px(800.)),
            focus: cx.focus_handle(),
            _subscription: cx.observe(editor, |this, _, cx| this.sync(cx)),
        };
        this.sync(cx);
        this
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.upgrade() else {
            return;
        };
        let editor = editor.read(cx);
        let shown = self.version.is_none() || editor.show_form;
        if !shown || self.version == Some(editor.buffer.version) {
            return;
        }
        self.version = Some(editor.buffer.version);
        let (blocks, anchors) = parse(&editor.buffer.rope.to_string());
        (self.blocks, self.anchors, self.picked) = (Rc::new(blocks), anchors, None);
        self.look_up();
        if self.figures.len() > 400 {
            self.forget(cx);
        }
        let at = self.list.logical_scroll_top();
        self.list.reset(self.blocks.len());
        self.list.scroll_to(at);
        cx.notify();
    }

    fn folder(&self, cx: &App) -> PathBuf {
        let path = self
            .editor
            .read_with(cx, |editor, _| editor.path.clone())
            .ok()
            .flatten();
        path.and_then(|path| path.parent().map(Path::to_path_buf))
            .unwrap_or_default()
    }

    fn forget(&mut self, cx: &mut App) {
        for figure in self.figures.drain().filter_map(|(_, drawn)| drawn?.ok()) {
            figures::discard(figure.image, cx);
        }
    }

    fn math(
        &mut self,
        source: &str,
        display: bool,
        size: Pixels,
        window: &Window,
        cx: &App,
    ) -> Result<Figure, String> {
        let size = f32::from(size) * 1.12;
        let key = (source.to_string(), size.to_bits() ^ display as u32);
        let color = cx.theme().colors.text;
        let made = self.figures.entry(key).or_insert_with(|| {
            Some(
                figures::math(source, display, size, color).and_then(|(svg, depth)| {
                    figures::draw(&svg, depth, window.scale_factor().max(1.))
                }),
            )
        });
        made.clone().unwrap_or_else(|| Err(String::new()))
    }

    fn diagram(&mut self, source: &str, most: f32, scale: f32, cx: &mut Context<Self>) -> Drawn {
        let key = (source.to_string(), most.to_bits());
        if let Some(drawn) = self.figures.get(&key) {
            return drawn.clone();
        }
        self.figures.insert(key.clone(), None);
        let (colors, text) = (cx.theme().colors, source.to_string());
        let work = cx.background_spawn(async move {
            figures::diagram(&text, &colors)
                .and_then(|svg| figures::draw_within(&svg, most, scale.max(1.)))
        });
        cx.spawn(async move |this, cx| {
            let made = work.await;
            this.update(cx, |this, cx| {
                this.figures.insert(key, Some(made));
                cx.notify();
            })
            .ok();
        })
        .detach();
        None
    }

    fn follow(&mut self, target: &str, window: &mut Window, cx: &mut Context<Self>) {
        if target.contains("://") || target.starts_with("mailto:") {
            return crate::os::browse(target, cx);
        }
        let (file, place) = target.split_once('#').unwrap_or((target, ""));
        if file.is_empty() {
            if let Some(ix) = self.anchors.get(place).or(self.anchors.get(&slug(place))) {
                self.list.scroll_to(ListOffset {
                    item_ix: *ix,
                    offset_in_item: px(0.),
                });
                cx.notify();
            }
            return;
        }
        let file = file.replace("%20", " ");
        let folder = self.folder(cx);
        act(window, cx, move |workspace, window, cx| {
            match file
                .strip_prefix('/')
                .zip(workspace.root.as_deref())
                .map_or(folder.join(&file), |(inside, root)| root.join(inside))
                .canonicalize()
            {
                Ok(path) if path.is_file() => workspace.open(path, None, window, cx),
                Ok(path) => cx.reveal_path(path.as_path()),
                Err(_) => workspace.toast(format!("{file} does not exist"), true, cx),
            }
        });
    }

    fn link_at(&self, (key, at): Spot) -> Option<Arc<str>> {
        let rich = self
            .blocks
            .get(key.0)?
            .texts()
            .into_iter()
            .find(|(cell, ..)| *cell == key.1)?
            .2?;
        rich.looks
            .iter()
            .find(|(range, _, link)| link.is_some() && range.contains(&at))
            .and_then(|(.., link)| rich.links.get((*link)?).cloned())
    }

    fn range(&self) -> Option<(Spot, Spot)> {
        self.picked
            .map(|(a, b)| (a.min(b), a.max(b)))
            .filter(|(a, b)| a != b)
    }

    fn look_up(&mut self) {
        self.matches.clear();
        let Some(pattern) = &self.pattern else {
            self.at = None;
            return;
        };
        for (ix, block) in self.blocks.iter().enumerate() {
            for (cell, text, rich) in block.texts() {
                let drawn = |range: &Range<usize>| {
                    rich.is_some_and(|rich| {
                        rich.math
                            .iter()
                            .any(|(math, _)| math.start < range.end && range.start < math.end)
                    })
                };
                self.matches.extend(
                    pattern
                        .find_iter(text)
                        .map(|found| found.range())
                        .filter(|range| !range.is_empty() && !drawn(range))
                        .map(|range| ((ix, cell), range)),
                );
            }
        }
        self.at = self.at.filter(|at| *at < self.matches.len());
    }

    pub fn find(&mut self, pattern: Option<Regex>, cx: &mut Context<Self>) {
        self.pattern = pattern;
        self.look_up();
        cx.notify();
    }

    pub fn found(&self) -> (Option<usize>, usize) {
        (self.at, self.matches.len())
    }

    pub fn step(&mut self, forward: Option<bool>, cx: &mut Context<Self>) {
        let count = self.matches.len();
        if count == 0 {
            return;
        }
        let top = self.list.logical_scroll_top().item_ix;
        let near = self.matches.partition_point(|(key, _)| key.0 < top);
        self.at = Some(
            match (forward, self.at) {
                (Some(true), Some(at)) => at + 1,
                (Some(false), at) => at.unwrap_or(near) + count - 1,
                _ => near,
            } % count,
        );
        self.settling = !self.reveal();
        cx.notify();
    }

    fn reveal(&self) -> bool {
        let Some((key, range)) = self.at.and_then(|at| self.matches.get(at)) else {
            return true;
        };
        let view = self.list.viewport_bounds();
        let Some(place) = self.page.place(*key, range.start) else {
            self.list.scroll_to(ListOffset {
                item_ix: key.0,
                offset_in_item: px(0.),
            });
            return false;
        };
        if place.y < view.top() + px(60.) || place.y > view.bottom() - px(60.) {
            self.list
                .scroll_by(place.y - view.top() - view.size.height * 0.3);
        }
        true
    }

    fn lit(
        &self,
        key: Key,
        marks: Vec<(Range<usize>, HighlightStyle)>,
        cx: &App,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let color = cx.theme().colors.warning;
        let first = self.matches.partition_point(|(other, _)| *other < key);
        let found = self
            .matches
            .iter()
            .enumerate()
            .skip(first)
            .take_while(|(_, (other, _))| *other == key)
            .map(|(ix, (_, range))| {
                let strength = if self.at == Some(ix) { 0.6 } else { 0.28 };
                let style = HighlightStyle {
                    background_color: Some(color.opacity(strength)),
                    ..Default::default()
                };
                (range.clone(), style)
            });
        gpui::combine_highlights(marks, found).collect()
    }

    pub fn picked_text(&self) -> Option<String> {
        let (from, to) = self.range()?;
        let mut out = String::new();
        let mut last: Option<Key> = None;
        for (ix, block) in self
            .blocks
            .iter()
            .enumerate()
            .take(to.0.0 + 1)
            .skip(from.0.0)
        {
            for (cell, text, _) in block.texts() {
                let key = (ix, cell);
                if key < from.0 || key > to.0 {
                    continue;
                }
                if let Some(last) = last {
                    let tight = matches!(
                        (&self.blocks[last.0].piece, &block.piece),
                        (Piece::Item { .. }, Piece::Item { .. })
                    );
                    out.push_str(if last.0 != ix {
                        if tight { "\n" } else { "\n\n" }
                    } else if last.1 / COLUMNS == cell / COLUMNS {
                        "\t"
                    } else {
                        "\n"
                    });
                }
                let start = if key == from.0 {
                    from.1.min(text.len())
                } else {
                    0
                };
                let end = if key == to.0 {
                    to.1.min(text.len())
                } else {
                    text.len()
                };
                out.push_str(text.get(start..end).unwrap_or_default());
                last = Some(key);
            }
        }
        Some(out).filter(|out| !out.is_empty())
    }

    fn copy(&self, cx: &mut App) {
        if let Some(text) = self.picked_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn pick_all(&mut self, cx: &mut Context<Self>) {
        let mut all = self.blocks.iter().enumerate().flat_map(|(ix, block)| {
            block
                .texts()
                .into_iter()
                .map(move |(cell, text, _)| ((ix, cell), text.len()))
        });
        if let Some(first) = all.next() {
            self.picked = Some(((first.0, 0), all.next_back().unwrap_or(first)));
            cx.notify();
        }
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus);
        let Some((spot, _)) = self.page.spot(event.position) else {
            return;
        };
        let text = self
            .blocks
            .get(spot.0.0)
            .and_then(|block| {
                block
                    .texts()
                    .into_iter()
                    .find(|(cell, ..)| *cell == spot.0.1)
                    .map(|(_, text, _)| text.to_string())
            })
            .unwrap_or_default();
        self.picked = Some(match (event.click_count, self.picked) {
            (_, Some((from, _))) if event.modifiers.shift => (from, spot),
            (2, _) => {
                let word = prose::word(&text, spot.1.min(text.len()));
                ((spot.0, word.start), (spot.0, word.end))
            }
            (count, _) if count > 2 => ((spot.0, 0), (spot.0, text.len())),
            _ => (spot, spot),
        });
        self.dragging = event.click_count == 1;
        cx.notify();
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let spot = self.page.spot(event.position);
        if self.dragging && event.pressed_button == Some(MouseButton::Left) {
            let view = self.list.viewport_bounds();
            let past = if event.position.y < view.top() + px(24.) {
                event.position.y - view.top() - px(24.)
            } else {
                (event.position.y - view.bottom() + px(24.)).max(px(0.))
            };
            if past != px(0.) {
                self.list.scroll_by(past / 2.);
                let event = event.clone();
                cx.on_next_frame(window, move |this, window, cx| {
                    if this.dragging {
                        this.mouse_move(&event, window, cx)
                    }
                });
                cx.notify();
            }
            if let (Some((spot, _)), Some((_, to))) = (spot, &mut self.picked)
                && *to != spot
            {
                *to = spot;
                cx.notify();
            }
            return;
        }
        self.dragging = false;
        let over = spot.is_some_and(|(spot, exact)| exact && self.link_at(spot).is_some());
        if over != self.over {
            self.over = over;
            cx.notify();
        }
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let clicked = std::mem::take(&mut self.dragging) && self.range().is_none();
        if clicked
            && let Some((spot, true)) = self.page.spot(event.position)
            && let Some(link) = self.link_at(spot)
        {
            self.follow(&link, window, cx);
        }
    }

    fn menu(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus);
        let link = self
            .page
            .spot(event.position)
            .filter(|(_, exact)| *exact)
            .and_then(|(spot, _)| self.link_at(spot));
        let (picked, this) = (self.range().is_some(), cx.entity());
        ui::deploy_context_menu(event.position, window, cx, move |menu, _, _| {
            let menu = match link.clone() {
                Some(link) => {
                    let (view, target) = (this.clone(), link.clone());
                    menu.entry(
                        "Open link",
                        Some(IconName::ExternalLink),
                        move |window, cx| {
                            view.update(cx, |this, cx| this.follow(&target, window, cx))
                        },
                    )
                    .entry("Copy link", Some(IconName::Link), move |_, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(link.to_string()))
                    })
                    .separator()
                }
                None => menu,
            };
            let (copy, all) = (this.clone(), this.clone());
            menu.item(
                ui::ContextMenuItem::new("Copy")
                    .icon(IconName::Copy)
                    .key(format!("{} C", ui::MAIN_KEY))
                    .disabled(!picked)
                    .on_click(move |_, cx| copy.update(cx, |this, cx| this.copy(cx))),
            )
            .item(
                ui::ContextMenuItem::new("Select all")
                    .key(format!("{} A", ui::MAIN_KEY))
                    .on_click(move |_, cx| all.update(cx, |this, cx| this.pick_all(cx))),
            )
        });
    }

    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let held = event.keystroke.modifiers;
        let view = self.list.viewport_bounds().size.height;
        let scroll = |by: Pixels| self.list.scroll_by(by);
        match event.keystroke.key.as_str() {
            "c" if held.secondary() => self.copy(cx),
            "a" if held.secondary() => self.pick_all(cx),
            _ if held.control || held.alt || held.platform => return,
            "escape" if self.range().is_some() => self.picked = None,
            "up" => scroll(px(-60.)),
            "down" => scroll(px(60.)),
            "pageup" => scroll(-view * 0.9),
            "space" if held.shift => scroll(-view * 0.9),
            "pagedown" | "space" => scroll(view * 0.9),
            "home" => self.list.scroll_to(ListOffset::default()),
            "end" => self.list.scroll_to(ListOffset {
                item_ix: self.blocks.len(),
                offset_in_item: px(0.),
            }),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn rich(
        &mut self,
        key: Key,
        rich: &Rich,
        size: f32,
        line: f32,
        window: &mut Window,
        cx: &App,
    ) -> Div {
        let colors = cx.theme().colors;
        let rem = window.rem_size();
        let (size, line) = (
            rems_from_px(size).to_pixels(rem),
            rems_from_px(line).to_pixels(rem),
        );
        let mut marks: Vec<_> = rich
            .looks
            .iter()
            .map(|(range, look, link)| {
                let style = HighlightStyle {
                    font_weight: look.bold.then_some(FontWeight::SEMIBOLD),
                    font_style: look.italic.then_some(FontStyle::Italic),
                    strikethrough: look.strike.then_some(StrikethroughStyle {
                        thickness: px(1.),
                        color: None,
                    }),
                    background_color: look.code.then_some(colors.element),
                    color: if link.is_some() {
                        Some(colors.link)
                    } else if look.code {
                        Some(colors.text_accent)
                    } else {
                        None
                    },
                    underline: link.map(|_| UnderlineStyle {
                        thickness: px(1.),
                        color: Some(colors.link.opacity(0.5)),
                        wavy: false,
                    }),
                    ..Default::default()
                };
                (range.clone(), style)
            })
            .collect();
        let mut figures = Vec::new();
        for (range, source) in &rich.math {
            match self.math(source, false, size, window, cx) {
                Ok(figure) => figures.push((range.clone(), figure)),
                Err(_) => marks.push((
                    range.clone(),
                    HighlightStyle {
                        color: Some(colors.danger),
                        ..Default::default()
                    },
                )),
            }
        }
        marks.sort_by_key(|(range, _)| range.start);
        Unit {
            text: rich.text.clone(),
            marks: self.lit(key, marks, cx),
            figures,
            nowrap: false,
        }
        .render(key, &self.page, self.range(), size, line, window, cx)
    }

    fn render_block(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors;
        let blocks = self.blocks.clone();
        let Some(block) = blocks.get(ix) else {
            return div().into_any_element();
        };
        let body = match &block.piece {
            Piece::Heading(level, rich) => {
                let (size, space) = [(28., 22.), (21., 22.), (17., 16.), (15., 12.), (14., 10.)]
                    [*level as usize - 1];
                div()
                    .w_full()
                    .when(ix > 0, |this| this.pt(rems_from_px(space)))
                    .text_size(rems_from_px(size))
                    .line_height(rems_from_px(size * 1.35))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(*level < 3, |this| {
                        this.pb_2().border_b_1().border_color(colors.border_variant)
                    })
                    .child(self.rich((ix, 0), rich, size, size * 1.35, window, cx))
                    .into_any_element()
            }
            Piece::Text(rich) => div()
                .w_full()
                .child(self.rich((ix, 0), rich, 14., 23., window, cx))
                .into_any_element(),
            Piece::Item { mark, depth, body } => h_flex()
                .w_full()
                .items_start()
                .gap_2()
                .pl(rems_from_px(20. * (*depth as f32 - 1.) + 4.))
                .child(
                    h_flex()
                        .flex_none()
                        .h(rems_from_px(23.))
                        .min_w(rems_from_px(18.))
                        .justify_end()
                        .child(match mark {
                            Mark::Bullet => div()
                                .size(rems_from_px(5.))
                                .mr_1()
                                .rounded_full()
                                .map(|this| {
                                    if *depth % 2 == 1 {
                                        this.bg(colors.text_muted)
                                    } else {
                                        this.border_1().border_color(colors.text_muted)
                                    }
                                })
                                .into_any_element(),
                            Mark::Number(number) => Label::new(format!("{number}."))
                                .color(Color::Muted)
                                .into_any_element(),
                            Mark::Task(done) => Icon::new(if *done {
                                IconName::CheckCircle
                            } else {
                                IconName::Minus
                            })
                            .size(IconSize::Small)
                            .color(if *done {
                                Color::Success
                            } else {
                                Color::Placeholder
                            })
                            .into_any_element(),
                            Mark::None => div().into_any_element(),
                        }),
                )
                .child(div().flex_1().min_w_0().child(self.rich(
                    (ix, 0),
                    body,
                    14.,
                    23.,
                    window,
                    cx,
                )))
                .into_any_element(),
            Piece::Code(text, runs) => {
                let syntax = cx.theme().syntax;
                let marks = runs
                    .iter()
                    .map(|(range, kind)| (range.clone(), kind.color(&syntax).into()))
                    .collect();
                let rem = window.rem_size();
                let body = Unit {
                    text: text.to_string(),
                    marks: self.lit((ix, 0), marks, cx),
                    figures: Vec::new(),
                    nowrap: true,
                }
                .render(
                    (ix, 0),
                    &self.page,
                    self.range(),
                    rems_from_px(12.).to_pixels(rem),
                    rems_from_px(18.).to_pixels(rem),
                    window,
                    cx,
                );
                markdown::code_box(format!("preview-{ix}").into(), text.to_string(), body, cx)
            }
            Piece::Math(source) => match self.math(
                source,
                true,
                rems_from_px(15.).to_pixels(window.rem_size()),
                window,
                cx,
            ) {
                Ok(figure) => {
                    let copied = source.trim().to_string();
                    let group = SharedString::from(format!("math-{ix}"));
                    div()
                        .relative()
                        .group(group.clone())
                        .w_full()
                        .child(
                            div()
                                .id(("math", ix))
                                .w_full()
                                .py_1()
                                .overflow_x_scroll()
                                .child(
                                    div().flex().min_w_full().justify_center().child(
                                        img(figure.image)
                                            .flex_none()
                                            .w(px(figure.width))
                                            .h(px(figure.height)),
                                    ),
                                ),
                        )
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .right_0()
                                .invisible()
                                .group_hover(group, |style| style.visible())
                                .child(
                                    IconButton::new("copy-math", IconName::Copy)
                                        .size(ButtonSize::Compact)
                                        .style(ButtonStyle::Subtle)
                                        .tooltip("Copy the LaTeX")
                                        .on_click(move |_, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                copied.clone(),
                                            ))
                                        }),
                                ),
                        )
                        .into_any_element()
                }
                Err(error) => failed(source, &error, ix, cx),
            },
            Piece::Diagram(source) => match self.diagram(
                source,
                f32::from(rems_from_px(784.).to_pixels(window.rem_size())),
                window.scale_factor(),
                cx,
            ) {
                Some(Ok(figure)) => {
                    let (copied, drawn) = (source.clone(), source.clone());
                    let group = SharedString::from(format!("diagram-{ix}"));
                    div()
                        .relative()
                        .group(group.clone())
                        .w_full()
                        .p_4()
                        .rounded_md()
                        .border_1()
                        .border_color(colors.border_variant)
                        .flex()
                        .justify_center()
                        .child(img(figure.image).w(px(figure.width)).max_w_full())
                        .child(
                            h_flex()
                                .absolute()
                                .top_1()
                                .right_1()
                                .gap_0p5()
                                .invisible()
                                .group_hover(group, |style| style.visible())
                                .child(
                                    IconButton::new("copy-diagram", IconName::Copy)
                                        .size(ButtonSize::Compact)
                                        .style(ButtonStyle::Subtle)
                                        .tooltip("Copy the Mermaid text")
                                        .on_click(move |_, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                copied.clone(),
                                            ))
                                        }),
                                )
                                .child(
                                    IconButton::new("open-diagram", IconName::Maximize2)
                                        .size(ButtonSize::Compact)
                                        .style(ButtonStyle::Subtle)
                                        .tooltip("Open it to zoom and move")
                                        .on_click(move |_, window, cx| {
                                            let folder = settings::cache_dir().join("export");
                                            let path = folder.join(format!("diagram-{ix}.svg"));
                                            let made = figures::diagram(&drawn, &cx.theme().colors)
                                                .and_then(|svg| {
                                                    std::fs::create_dir_all(&folder)
                                                        .and_then(|_| std::fs::write(&path, svg))
                                                        .map_err(|error| error.to_string())
                                                });
                                            act(
                                                window,
                                                cx,
                                                move |workspace, window, cx| match made {
                                                    Ok(()) => {
                                                        workspace.open_view(path, true, window, cx)
                                                    }
                                                    Err(error) => workspace.toast(error, true, cx),
                                                },
                                            );
                                        }),
                                ),
                        )
                        .into_any_element()
                }
                Some(Err(error)) => failed(source, &error, ix, cx),
                None => h_flex()
                    .w_full()
                    .h(px(120.))
                    .justify_center()
                    .child(
                        Label::new("Drawing…")
                            .size(LabelSize::Small)
                            .color(Color::Placeholder),
                    )
                    .into_any_element(),
            },
            Piece::Image(source, label) => {
                let local = self.folder(cx).join(source.trim_start_matches("./"));
                if !source.contains("://") && local.is_file() {
                    img(local)
                        .max_w_full()
                        .max_h(px(560.))
                        .object_fit(ObjectFit::ScaleDown)
                        .into_any_element()
                } else {
                    let (url, text) = (
                        source.clone(),
                        if label.is_empty() {
                            source.clone()
                        } else {
                            label.clone()
                        },
                    );
                    h_flex()
                        .id(("image", ix))
                        .gap_1p5()
                        .px_2()
                        .h(rems_from_px(26.))
                        .rounded_md()
                        .bg(colors.element)
                        .cursor_pointer()
                        .child(
                            Icon::new(IconName::Eye)
                                .size(IconSize::Small)
                                .color(Color::Muted),
                        )
                        .child(Label::new(text).size(LabelSize::Small).color(Color::Muted))
                        .on_click(move |_, _, cx| crate::os::browse(&url, cx))
                        .into_any_element()
                }
            }
            Piece::Table(alignment, rows) => {
                let count = rows.iter().map(Vec::len).max().unwrap_or(0);
                let text = rems_from_px(14.).to_pixels(window.rem_size());
                let widths: Vec<f32> = (0..count)
                    .map(|column| {
                        let longest = rows
                            .iter()
                            .filter_map(|row| row.get(column))
                            .map(|cell| {
                                let plain = cell.text.chars().count()
                                    - cell
                                        .math
                                        .iter()
                                        .map(|(range, _)| cell.text[range.clone()].chars().count())
                                        .sum::<usize>();
                                let drawn: f32 = cell
                                    .math
                                    .iter()
                                    .filter_map(|(_, source)| {
                                        self.math(source, false, text, window, cx).ok()
                                    })
                                    .map(|figure| figure.width + 8.)
                                    .sum();
                                plain as f32 * 7.8 + drawn * 16. / f32::from(window.rem_size())
                            })
                            .fold(0f32, f32::max);
                        (longest + 28.).clamp(64., 420.)
                    })
                    .collect();
                let lines = rows
                    .iter()
                    .enumerate()
                    .map(|(line, row)| {
                        div()
                            .flex()
                            .when(line == 0, |this| {
                                this.bg(colors.element).font_weight(FontWeight::SEMIBOLD)
                            })
                            .when(line > 0, |this| {
                                this.border_t_1().border_color(colors.border_variant)
                            })
                            .children(
                                row.iter()
                                    .enumerate()
                                    .map(|(column, cell)| {
                                        div()
                                            .flex_none()
                                            .w(rems_from_px(widths[column]))
                                            .px_3()
                                            .py_1p5()
                                            .when(column > 0, |this| {
                                                this.border_l_1()
                                                    .border_color(colors.border_variant)
                                            })
                                            .flex()
                                            .when(
                                                alignment.get(column) == Some(&Alignment::Right),
                                                |this| this.justify_end(),
                                            )
                                            .when(
                                                alignment.get(column) == Some(&Alignment::Center),
                                                |this| this.justify_center(),
                                            )
                                            .child(self.rich(
                                                (ix, line * COLUMNS + column),
                                                cell,
                                                14.,
                                                23.,
                                                window,
                                                cx,
                                            ))
                                    })
                                    .collect::<Vec<_>>(),
                            )
                    })
                    .collect::<Vec<_>>();
                let table = v_flex()
                    .flex_none()
                    .rounded_md()
                    .border_1()
                    .border_color(colors.border_variant)
                    .overflow_hidden()
                    .children(lines);
                ui::Sideways::new(format!("preview-table-{ix}"), h_flex().child(table))
                    .into_any_element()
            }
            Piece::Rule => div()
                .w_full()
                .h(px(1.))
                .my_2()
                .bg(colors.border)
                .into_any_element(),
        };
        let shade = match block.alert {
            Some(BlockQuoteKind::Tip) => colors.success,
            Some(BlockQuoteKind::Important) => colors.accent,
            Some(BlockQuoteKind::Warning) => colors.warning,
            Some(BlockQuoteKind::Caution) => colors.danger,
            Some(BlockQuoteKind::Note) => colors.info,
            None => colors.border,
        };
        let first = block.alert.filter(|_| ix == 0 || blocks[ix - 1].quote == 0);
        let body = if block.quote > 0 {
            v_flex()
                .w_full()
                .pl_4()
                .py_0p5()
                .border_l_2()
                .border_color(shade)
                .when(block.alert.is_none(), |this| {
                    this.text_color(colors.text_muted)
                })
                .children(first.map(|kind| {
                    let (name, icon) = match kind {
                        BlockQuoteKind::Tip => ("Tip", IconName::Lightbulb),
                        BlockQuoteKind::Important => ("Important", IconName::MessageSquare),
                        BlockQuoteKind::Warning => ("Warning", IconName::AlertTriangle),
                        BlockQuoteKind::Caution => ("Caution", IconName::AlertCircle),
                        BlockQuoteKind::Note => ("Note", IconName::Info),
                    };
                    h_flex()
                        .gap_1p5()
                        .pb_1()
                        .child(
                            Icon::new(icon)
                                .size(IconSize::Small)
                                .color(Color::Custom(shade)),
                        )
                        .child(Label::new(name).semibold().color(Color::Custom(shade)))
                }))
                .child(body)
                .into_any_element()
        } else {
            body
        };
        let tight = matches!(block.piece, Piece::Item { .. })
            && blocks
                .get(ix + 1)
                .is_some_and(|next| matches!(next.piece, Piece::Item { .. }));
        div()
            .w_full()
            .px_10()
            .when(ix == 0, |this| this.pt_8())
            .when(ix + 1 == blocks.len(), |this| this.pb(px(120.)))
            .flex()
            .justify_center()
            .child(
                div()
                    .w_full()
                    .max_w(rems_from_px(820.))
                    .min_w_0()
                    .pb(rems_from_px(if tight { 3. } else { 12. }))
                    .child(body),
            )
            .into_any_element()
    }
}

fn failed(source: &str, error: &str, ix: usize, cx: &App) -> AnyElement {
    v_flex()
        .w_full()
        .gap_1()
        .child(markdown::code_box(
            format!("failed-{ix}").into(),
            source.to_string(),
            source.to_string(),
            cx,
        ))
        .child(
            Label::new(error.lines().next().unwrap_or_default().to_string())
                .size(LabelSize::Small)
                .color(Color::Danger),
        )
        .into_any_element()
}

impl Render for MarkdownView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        if std::mem::take(&mut self.settling) {
            cx.on_next_frame(window, |this, _, cx| {
                this.reveal();
                cx.notify();
            });
        }
        if self.look != (colors.text, colors.editor) {
            self.look = (colors.text, colors.editor);
            self.forget(cx);
        }
        self.page.clear();
        let body = div()
            .id("markdown-preview")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .size_full()
            .bg(colors.editor)
            .text_color(colors.text)
            .text_size(rems_from_px(14.))
            .line_height(rems_from_px(23.));
        if self.blocks.is_empty() {
            return body.child(EmptyState::new(
                IconName::FileText,
                "Nothing to preview yet",
                "Switch to Text and write something.",
            ));
        }
        body.map(|this| {
            if self.over {
                this.cursor_pointer()
            } else {
                this.cursor_text()
            }
        })
        .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
        .on_mouse_down(MouseButton::Right, cx.listener(Self::menu))
        .on_mouse_move(cx.listener(Self::mouse_move))
        .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
        .child(
            list(
                self.list.clone(),
                cx.processor(|this, ix, window, cx| this.render_block(ix, window, cx)),
            )
            .size_full(),
        )
    }
}

pub fn attach(editor: &Entity<Editor>, cx: &mut App) {
    let Some(path) = editor.read(cx).path.clone() else {
        return;
    };
    let markdown = editor.read(cx).buffer.lang.id == "markdown";
    let (view, focus, on): (AnyView, _, _) = if markdown {
        let view = cx.new(|cx| MarkdownView::new(editor, cx));
        let focus = view.read(cx).focus.clone();
        let filled = editor.read(cx).buffer.len() > 0;
        (
            view.into(),
            focus,
            filled && settings::flag("markdown_preview", cx),
        )
    } else if path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("svg"))
    {
        let view = cx.new(|cx| ImageView::new(path.clone(), cx));
        let focus = view.read(cx).focus.clone();
        let shown = view.downgrade();
        cx.subscribe(editor, move |_, event, cx| {
            if matches!(event, EditorEvent::Saved) {
                shown.update(cx, |view, cx| view.load(cx)).ok();
            }
        })
        .detach();
        (view.into(), focus, false)
    } else {
        return;
    };
    editor.update(cx, |editor, cx| {
        editor.form = Some(Alternate {
            name: "Preview",
            view,
            focus,
        });
        editor.show_form = on;
        cx.emit(EditorEvent::Changed);
    });
}

const STYLE: &str = "body{font:15px/1.65 system-ui,sans-serif;max-width:820px;margin:32px auto;padding:0 24px;color:#1f2328}h1,h2{border-bottom:1px solid #d8dee4;padding-bottom:.3em}pre{background:#f6f8fa;padding:14px;border-radius:8px;overflow:auto}code{font:13px ui-monospace,monospace;background:#f0f2f4;padding:.15em .35em;border-radius:5px}pre code{background:none;padding:0}table{border-collapse:collapse}td,th{border:1px solid #d0d7de;padding:6px 12px}blockquote{margin:0;padding-left:16px;border-left:3px solid #d0d7de;color:#59636e}img{max-width:100%}@media print{body{margin:0;max-width:none}}";

pub fn html(source: &str, title: &str, folder: &Path) -> String {
    let mut body = String::new();
    let drawn = |svg: Result<String, String>, text: &str| {
        Event::Html(CowStr::from(svg.unwrap_or_else(|_| {
            format!(
                "<code>{}</code>",
                text.replace('&', "&amp;").replace('<', "&lt;")
            )
        })))
    };
    let math = |text: &str, display: bool| {
        figures::math(text, display, 17., gpui::black()).map(|(svg, depth)| {
            if display {
                format!("<p style=\"text-align:center\">{svg}</p>")
            } else {
                svg.replacen(
                    "<svg",
                    &format!("<svg style=\"vertical-align:-{depth}px\""),
                    1,
                )
            }
        })
    };
    let mut figure: Option<(bool, String)> = None;
    let events = Parser::new_ext(source, options()).filter_map(|event| match event {
        Event::InlineMath(text) => Some(drawn(math(&text, false), &text)),
        Event::DisplayMath(text) => Some(drawn(math(&text, true), &text)),
        Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(ref info)))
            if ["mermaid", "math", "katex"].contains(&fence(info)) =>
        {
            figure = Some((fence(info) == "mermaid", String::new()));
            None
        }
        Event::Text(text) if figure.is_some() => {
            figure.iter_mut().for_each(|(_, body)| body.push_str(&text));
            None
        }
        Event::End(TagEnd::CodeBlock) if figure.is_some() => {
            let (diagram, text) = figure.take()?;
            Some(drawn(
                if diagram {
                    figures::diagram(&text, &figures::paper())
                        .map(|svg| format!("<p style=\"text-align:center\">{svg}</p>"))
                } else {
                    math(&text, true)
                },
                &text,
            ))
        }
        event => Some(event),
    });
    pulldown_cmark::html::push_html(&mut body, events);
    let escape = |text: &str| {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('"', "&quot;")
    };
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"script-src 'none'; object-src 'none'; frame-src 'none'\"><title>{}</title><base href=\"{}/\"><style>{STYLE}</style></head><body>{body}</body></html>",
        escape(title),
        crate::language::lsp::uri(folder),
    )
}

pub fn export_pdf(path: &Path) -> Result<PathBuf, String> {
    let source = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
    let title = path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let folder = settings::cache_dir().join("export");
    std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    let page = folder.join(format!("{title}.html"));
    std::fs::write(
        &page,
        html(&source, &title, path.parent().unwrap_or(Path::new("/"))),
    )
    .map_err(|error| error.to_string())?;
    let browsers = [
        "chromium",
        "google-chrome-stable",
        "google-chrome",
        "brave",
        "brave-browser",
        "microsoft-edge-stable",
        "vivaldi-stable",
    ];
    let installed: &[&str] = if cfg!(windows) {
        &[
            r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        ]
    } else if cfg!(target_os = "macos") {
        &[
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
        ]
    } else {
        &[]
    };
    let Some(browser) = browsers
        .iter()
        .find_map(|name| crate::os::on_path(name))
        .or_else(|| {
            installed
                .iter()
                .map(PathBuf::from)
                .find(|path| path.is_file())
        })
    else {
        return Ok(page);
    };
    let target = path.with_extension("pdf");
    let output = crate::os::command(browser)
        .args(["--headless", "--disable-gpu", "--no-pdf-header-footer"])
        .arg(format!(
            "--user-data-dir={}",
            folder.join("browser").display()
        ))
        .arg(format!("--print-to-pdf={}", target.display()))
        .arg(crate::language::lsp::uri(&page))
        .output()
        .map_err(|error| error.to_string())?;
    if target.is_file() && output.status.success() {
        Ok(target)
    } else {
        Err(String::from_utf8_lossy(&output.stderr)
            .lines()
            .last()
            .unwrap_or("the browser failed")
            .to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_markdown() {
        let (blocks, anchors) = parse(
            "---\nx: 1\n---\n# Hi *you*\n\nA [link](https://a.b) and `code`.\n\n- [x] done\n- one\n  - two\n\n> [!WARNING]\n> Careful\n\n| a | b |\n|---|--:|\n| 1 | 2 |\n\n```js\nlet a\n```\n\n![pic](a.png)\n\nArea $x^2$ of [^1]\n\n$$\na+b\n$$\n\n```mermaid\npie\n```\n\n[^1]: Note\n",
        );
        let kinds: Vec<_> = blocks
            .iter()
            .map(|block| match &block.piece {
                Piece::Heading(level, rich) => format!("h{level}:{}", rich.text),
                Piece::Text(rich) => format!("p:{}:{}", rich.text, rich.links.len()),
                Piece::Item { mark, depth, body } => format!(
                    "li{depth}{}:{}",
                    matches!(mark, Mark::Task(true)),
                    body.text
                ),
                Piece::Code(..) => "code".into(),
                Piece::Math(source) => format!("math:{}", source.trim()),
                Piece::Diagram(source) => format!("diagram:{source}"),
                Piece::Image(source, label) => format!("img:{source}:{label}"),
                Piece::Table(_, rows) => format!("table:{}", rows.len()),
                Piece::Rule => "hr".into(),
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "h1:Hi you",
                "p:A link and code.:1",
                "li1true:done",
                "li1false:one",
                "li2false:two",
                "p:Careful:0",
                "table:2",
                "code",
                "img:a.png:pic",
                "p:Area $x^2$ of [1]:1",
                "math:a+b",
                "diagram:pie",
                "p:1. Note:0"
            ]
        );
        assert_eq!(
            (
                anchors["hi-you"],
                anchors["note-1"],
                blocks[9].texts()[0].2.unwrap().math[0].0.clone()
            ),
            (0, 12, 5..10)
        );
        let page = html(
            "$x^2$\n\n```mermaid\nflowchart LR\n A --> B\n```",
            "A",
            Path::new("/tmp"),
        );
        assert!(page.matches("<svg").count() == 2 && !page.contains("```"));
        assert_eq!(blocks[5].alert, Some(BlockQuoteKind::Warning));
        assert!(html("# A", "A", Path::new("/tmp")).contains("<h1>A</h1>"));
    }
}
