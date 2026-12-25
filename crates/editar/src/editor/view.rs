use std::{ops::Range, rc::Rc, time::Instant};

use gpui::{
    Bounds, ContentMask, CursorStyle, DispatchPhase, ElementInputHandler, Entity, Hitbox,
    HitboxBehavior, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ScrollWheelEvent,
    ShapedLine, TextRun, UnderlineStyle, anchored, canvas, deferred, fill, font, point, size,
    uniform_list,
};
use ui::prelude::*;

use crate::{
    editor::buffer::{Buffer, Selection},
    editor::folds::{self, Hidden},
    editor::ghost,
    editor::syntax::{Kind, Scope},
    editor::*,
    git::commit_card::CommitCard,
    git::conflicts::{
        Keep, KeepBoth, KeepCurrent, KeepIncoming, NextConflict, PreviousConflict, at_caret,
    },
    git::{self, HunkKind},
    language::extras::Hint,
    settings,
    viewer::markdown,
};

const TEXT_INSET: Pixels = px(8.);
const TOP_PADDING: Pixels = px(8.);
const SCROLLBAR: Pixels = px(12.);
const ACROSS: Pixels = px(10.);
const DOTS: usize = 12;
const MAX_LINE: usize = 10_000;
const TAB: usize = 4;
const GLIDE: f32 = 0.045;
const HOVER_DELAY: std::time::Duration = std::time::Duration::from_millis(350);

struct Row {
    line: usize,
    start: usize,
    shaped: ShapedLine,
    map: Option<Vec<usize>>,
    len: usize,
    indent: usize,
    ahead: Vec<(usize, usize)>,
}

impl Row {
    fn x(&self, at: usize) -> Pixels {
        let raw = at.saturating_sub(self.start).min(self.len);
        self.shaped
            .x_for_index(self.map.as_ref().map_or(raw, |map| map[raw]))
    }

    fn shown(&self, at: usize) -> usize {
        let raw = at.saturating_sub(self.start).min(self.len);
        let hint = self.ahead.iter().find(|(at, _)| *at == raw);
        self.map.as_ref().map_or(raw, |map| map[raw]) + hint.map_or(0, |(_, len)| *len)
    }

    fn letter(&self, at: usize) -> Option<char> {
        at.checked_sub(self.start).filter(|raw| *raw < self.len)?;
        self.shaped.text.get(self.shown(at)..)?.chars().next()
    }

    fn offset(&self, x: Pixels) -> usize {
        let index = self
            .shaped
            .closest_index_for_x(x.max(px(0.)))
            .min(self.shaped.len());
        let raw = match &self.map {
            Some(map) => map.partition_point(|shown| *shown < index),
            None => index,
        };
        self.start + raw.min(self.len)
    }
}

type Spots = (
    Option<(Bounds<Pixels>, SharedString)>,
    Vec<(Bounds<Pixels>, usize)>,
);

pub struct Layout {
    bounds: Bounds<Pixels>,
    text_x: Pixels,
    gutter: Pixels,
    char_width: Pixels,
    pub line_height: Pixels,
    top: Pixels,
    first: usize,
    hidden: Hidden,
    gap: Option<(usize, usize)>,
    rows: Vec<Row>,
    sticky: Vec<(Row, Pixels)>,
    thumb: Option<(Bounds<Pixels>, f32)>,
    across: Option<(Bounds<Pixels>, f32)>,
    map: Option<Map>,
}

struct Map {
    bounds: Bounds<Pixels>,
    first: f32,
    image: Option<(Range<usize>, std::sync::Arc<gpui::RenderImage>)>,
}

type Drawn = (Rc<Layout>, Hitbox, Option<(AnyElement, Bounds<Pixels>)>);

const MAP_WIDTH: Pixels = px(92.);
const MAP_LINE: f32 = 3.;

impl Layout {
    fn map_width(&self) -> Pixels {
        self.map
            .as_ref()
            .map_or(px(0.), |map| map.bounds.size.width)
    }

    fn on_breaks(&self, position: gpui::Point<Pixels>) -> bool {
        let edge = if self.gutter < px(60.) { 9. } else { 18. };
        position.x < self.bounds.left() + px(edge)
    }

    pub fn visible_lines(&self) -> usize {
        (self.bounds.size.height / self.line_height) as usize
    }

    fn pinned(&self) -> Pixels {
        self.sticky
            .last()
            .map_or(px(0.), |(_, y)| *y + self.line_height)
    }

    fn under(&self, y: Pixels) -> usize {
        let row = ((y - self.top) / self.line_height).floor() + self.first as f32;
        skip(self.gap, &self.hidden, row.max(0.)) as usize
    }

    fn y(&self, line: usize) -> Pixels {
        let pushed = self.gap.filter(|(at, _)| line > *at);
        let row = self.hidden.row(line) + pushed.map_or(0, |(_, rows)| rows);
        self.top + self.line_height * (row as f32 - self.first as f32)
    }

    fn row(&self, line: usize) -> Option<&Row> {
        self.rows
            .binary_search_by_key(&line, |row| row.line)
            .ok()
            .map(|ix| &self.rows[ix])
    }

    pub fn point(&self, buffer: &Buffer, at: usize) -> Option<gpui::Point<Pixels>> {
        let line = buffer.line_of(at);
        let row = self.row(line)?;
        Some(point(self.text_x + row.x(at), self.y(line)))
    }

    pub fn offset(&self, buffer: &Buffer, position: gpui::Point<Pixels>) -> usize {
        let row = self.under(position.y);
        match row.checked_sub(self.first).and_then(|ix| self.rows.get(ix)) {
            Some(row) => buffer.clip(row.offset(position.x - self.text_x)),
            None if row >= buffer.row_count() => buffer.len(),
            None => buffer.line_start(self.hidden.line(row)),
        }
    }
}

fn skip(gap: Option<(usize, usize)>, hidden: &Hidden, row: f32) -> f32 {
    gap.map_or(row, |(line, rows)| {
        row - (row - hidden.row(line) as f32).clamp(0., rows as f32)
    })
}

fn expand(text: &str) -> (String, Option<Vec<usize>>) {
    if !text.contains('\t') {
        return (text.to_string(), None);
    }
    let mut out = String::with_capacity(text.len() + 16);
    let mut map = Vec::with_capacity(text.len() + 1);
    let mut column = 0;
    for c in text.chars() {
        map.extend(std::iter::repeat_n(out.len(), c.len_utf8()));
        let width = if c == '\t' { TAB - column % TAB } else { 1 };
        if c == '\t' {
            out.extend(std::iter::repeat_n(' ', width));
        } else {
            out.push(c);
        }
        column += width;
    }
    map.push(out.len());
    (out, Some(map))
}

const MAP_PIXELS: usize = 84;

fn draw_map(
    syntax: &crate::editor::syntax::Syntax,
    rope: &ropey::Rope,
    lines: &[usize],
    look: theme::SyntaxColors,
) -> std::sync::Arc<gpui::RenderImage> {
    let line_height = MAP_LINE as usize;
    let tall = (lines.len() * line_height).max(1);
    let mut pixels = vec![0u8; MAP_PIXELS * tall * 4];
    let end_of = |line: usize| {
        if line + 1 < rope.len_lines() {
            rope.line_to_byte(line + 1)
        } else {
            rope.len_bytes()
        }
    };
    let whole = lines.first().map_or(0, |line| rope.line_to_byte(*line))
        ..lines.last().map_or(0, |line| end_of(*line));
    if whole.len() < 600_000 {
        let kinds = syntax.highlight(rope, whole.clone());
        for (row, line) in lines.iter().enumerate() {
            let mut at = rope.line_to_byte(*line) - whole.start;
            let mut column = 0;
            for c in rope.line(*line).chars() {
                if column >= MAP_PIXELS {
                    break;
                }
                if !c.is_whitespace() {
                    let color = kinds[at].color(&look).to_rgb();
                    let dot =
                        [color.b, color.g, color.r, 0.6].map(|channel| (channel * 255.) as u8);
                    for y in 0..line_height - 1 {
                        let start = ((row * line_height + y) * MAP_PIXELS + column) * 4;
                        pixels[start..start + 4].copy_from_slice(&dot);
                    }
                }
                column += if c == '\t' { TAB } else { 1 };
                at += c.len_utf8();
            }
        }
    }
    let buffer =
        image::RgbaImage::from_raw(MAP_PIXELS as u32, tall as u32, pixels).unwrap_or_default();
    std::sync::Arc::new(gpui::RenderImage::new(vec![image::Frame::new(buffer)]))
}

fn mask(text: &str) -> Option<(String, Option<Vec<usize>>)> {
    let (key, value) = text.split_once('=')?;
    if key.trim_start().starts_with('#')
        || value.trim().is_empty()
        || !crate::viewer::forms::is_secret(key.trim())
    {
        return None;
    }
    let mut out = text[..=key.len()].to_string();
    let mut map: Vec<usize> = (0..out.len()).collect();
    for c in value.chars() {
        map.extend(std::iter::repeat_n(out.len(), c.len_utf8()));
        out.push('•');
    }
    map.push(out.len());
    Some((out, Some(map)))
}

fn cover(text: &str) -> Option<(String, Option<Vec<usize>>)> {
    static PAIR: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let pair = PAIR.get_or_init(|| {
        regex::Regex::new(r#""((?:[^"\\]|\\.)*)"\s*:\s*"((?:[^"\\]|\\.)+)""#).expect("valid")
    });
    let hidden: Vec<Range<usize>> = pair
        .captures_iter(text)
        .filter(|found| crate::api::is_sensitive(&found[1], &found[2]))
        .filter_map(|found| Some(found.get(2)?.range()))
        .collect();
    if hidden.is_empty() {
        return None;
    }
    let mut out = String::new();
    let mut map = Vec::with_capacity(text.len() + 1);
    let mut dots = 0;
    for (at, c) in text.char_indices() {
        let inside = hidden.iter().any(|range| range.contains(&at));
        dots = if inside { dots + 1 } else { 0 };
        map.extend(std::iter::repeat_n(
            if dots > DOTS {
                out.len() - '•'.len_utf8()
            } else {
                out.len()
            },
            c.len_utf8(),
        ));
        match c {
            _ if inside && dots > DOTS => {}
            _ if inside => out.push('•'),
            '\t' => out.push_str("    "),
            c => out.push(c),
        }
    }
    map.push(out.len());
    Some((out, Some(map)))
}

type Placed<'a> = (usize, &'a Hint);

fn weave(
    mut shown: String,
    map: Option<Vec<usize>>,
    len: usize,
    hints: &[Placed],
) -> (String, Option<Vec<usize>>) {
    if hints.is_empty() {
        return (shown, map);
    }
    let mut map = map.unwrap_or_else(|| (0..=len).collect());
    for (at, hint) in hints.iter().rev() {
        shown.insert_str(map[*at], &hint.text);
        for place in &mut map[*at + hint.after_caret as usize..] {
            *place += hint.text.len();
        }
    }
    (shown, Some(map))
}

fn text_runs(
    kinds: &[Kind],
    map: &Option<Vec<usize>>,
    hints: &[Placed],
    mono: &gpui::Font,
    theme: &theme::Theme,
) -> Vec<TextRun> {
    let plain = |len, color| TextRun {
        len,
        font: mono.clone(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let note = |hint: &Hint| TextRun {
        background_color: (!hint.ghost).then(|| theme.colors.element.opacity(0.7)),
        ..plain(
            hint.text.len(),
            if hint.ghost {
                theme.colors.accent.opacity(0.75)
            } else {
                theme.colors.text_placeholder
            },
        )
    };
    let mut hints = hints.iter().peekable();
    let mut out = Vec::new();
    for (range, kind) in markdown::runs(kinds) {
        let mut at = range.start;
        while at < range.end {
            while let Some((_, hint)) = hints.next_if(|(place, _)| *place <= at) {
                out.push(note(hint));
            }
            let end = hints
                .peek()
                .map_or(range.end, |(place, _)| range.end.min(*place));
            let len = map.as_ref().map_or(end - at, |map| map[end] - map[at]);
            let mut run = plain(len, kind.color(&theme.syntax));
            if matches!(kind, Kind::Tag(_)) {
                run.font.weight = FontWeight::BOLD;
                run.background_color = Some(run.color.opacity(0.2));
            }
            out.push(run);
            at = end;
        }
    }
    out.extend(hints.map(|(_, hint)| note(hint)));
    out.retain(|run| run.len > 0);
    out
}

impl Editor {
    fn scopes(&self, line: usize) -> Vec<Scope> {
        self.buffer.syntax.scopes(&self.buffer.rope, line)
    }

    fn prepare(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Rc<Layout> {
        let theme = cx.theme().clone();
        let mono = font(theme.fonts.mono.clone());
        let font_size = theme.fonts.mono_size;
        let line_height = theme.fonts.mono_line_height();
        let font_id = window.text_system().resolve_font(&mono);
        let char_width = window
            .text_system()
            .em_advance(font_id, font_size)
            .unwrap_or(font_size * 0.6);
        let hidden = self.buffer.hidden.clone();
        let count = self.buffer.row_count();
        let digits = self.most_lines().max(1).ilog10() as f32 + 1.;
        let numbers = settings::text("line_numbers", cx) != "Off";
        let gutter = if numbers {
            (char_width * digits + px(46.)).max(px(64.))
        } else {
            px(36.)
        };
        let pins = if settings::flag("sticky_scroll", cx) {
            settings::get("sticky_lines", cx).as_u64().unwrap_or(5) as usize
        } else {
            0
        };
        let height = bounds.size.height;
        let effects = (
            settings::flag("rainbow_brackets", cx),
            settings::flag("smart_comments", cx),
        );
        if self.effects != effects {
            self.effects = effects;
            self.highlights = None;
            self.map = None;
        }
        let secrets = settings::flag("hide_secrets", cx)
            && self
                .path
                .as_ref()
                .and_then(|path| path.file_name())
                .is_some_and(|name| name.to_string_lossy().starts_with(".env"));
        let map_width = if settings::flag("minimap", cx)
            && self.results.is_none()
            && bounds.size.width > px(520.)
        {
            MAP_WIDTH
        } else {
            px(0.)
        };

        let ghost = self.ghost.as_ref();
        let ghost = ghost.filter(|_| !self.covered && !secrets && self.peek.is_none());
        let more = ghost.map_or(0, |ghost| ghost.lines().count() - 1);
        let ghost = ghost.map(ghost::Ghost::hints).unwrap_or_default();
        let gap = self
            .peek_rows(height / line_height)
            .or_else(|| (more > 0).then(|| (self.buffer.line_of(self.head()), more)));
        let extra = gap.map_or(0, |(_, rows)| rows);
        let row_of = |line: usize| {
            hidden.row(line) + gap.filter(|(at, _)| line > *at).map_or(0, |(_, rows)| rows)
        };

        if let Some((target, last)) = self.glide {
            let left = (-last.elapsed().as_secs_f32() / GLIDE).exp();
            self.scroll = target + (self.scroll - target) * left;
            let done = (self.scroll.y - target.y).abs() < px(0.5)
                && (self.scroll.x - target.x).abs() < px(0.5);
            if done {
                self.scroll = target;
                self.glide = None;
            } else {
                self.glide = Some((target, Instant::now()));
                window.request_animation_frame();
            }
        }
        if let Some(reveal) = self.reveal.take() {
            self.glide = None;
            let head = self.head();
            let line = self.buffer.line_of(head);
            let y = line_height * row_of(line) as f32;
            let below = gap
                .filter(|(at, _)| *at == line)
                .map_or(0, |(_, rows)| rows);
            let margin = (line_height * 2.).min(height / 4.);
            let outside = y < self.scroll.y || y + line_height > self.scroll.y + height;
            if reveal == Reveal::Center && outside {
                self.scroll.y = y - height / 2.;
            } else if y - margin.max(line_height * (self.scopes(line).len().min(pins) + 1) as f32)
                < self.scroll.y
            {
                self.scroll.y =
                    y - margin.max(line_height * (self.scopes(line).len().min(pins) + 1) as f32);
            } else if y + line_height * (below + 1) as f32 + margin > self.scroll.y + height {
                self.scroll.y = y + line_height * (below + 1) as f32 + margin - height;
            }
            let start = self.buffer.line_start(line);
            let x = char_width * self.buffer.slice(start..head).len_chars() as f32;
            let width =
                bounds.size.width - gutter - TEXT_INSET - SCROLLBAR - map_width - char_width * 4.;
            if x < self.scroll.x {
                self.scroll.x = (x - char_width * 4.).max(px(0.));
            } else if x > self.scroll.x + width {
                self.scroll.x = x - width;
            }
        }
        self.scroll.y = self
            .scroll
            .y
            .min(line_height * (count - 1 + extra) as f32)
            .max(px(0.));
        self.scroll.x = self.scroll.x.max(px(0.));

        let first = ((self.scroll.y - TOP_PADDING) / line_height)
            .floor()
            .max(0.);
        let first = skip(gap, &hidden, first) as usize;
        let last = (first + (height / line_height).ceil() as usize + 2).min(count);
        let top = bounds.top() + TOP_PADDING + line_height * first as f32 - self.scroll.y;
        let spans: Vec<Range<usize>> = (first..last)
            .map(|row| {
                let line = hidden.line(row);
                let start = self.buffer.line_start(line);
                let end = self.buffer.line_end(line);
                start..if end - start > MAX_LINE {
                    self.buffer.clip(start + MAX_LINE)
                } else {
                    end
                }
            })
            .collect();
        let whole =
            spans.first().map_or(0, |span| span.start)..spans.last().map_or(0, |span| span.end);
        let shared = (whole.len() < MAX_LINE * 12).then(|| self.highlight(whole.clone()));
        let seen = hidden.line(first)..hidden.line(last.max(1) - 1) + 1;
        self.load_lenses(seen.clone(), cx);
        self.enrich(seen, cx);
        let hinting = settings::flag("inlay_hints", cx) && !secrets;
        let mut rows: Vec<Row> = Vec::with_capacity(spans.len());
        for (ix, span) in spans.into_iter().enumerate() {
            let text = self.buffer.slice(span.clone()).to_string();
            let own;
            let kinds = match &shared {
                Some((start, kinds)) => &kinds[span.start - start..span.end - start],
                None => {
                    own = self.decorate(span.clone());
                    &own[..]
                }
            };
            let (shown, map) = secrets
                .then(|| mask(&text))
                .flatten()
                .or_else(|| self.covered.then(|| cover(&text)).flatten())
                .unwrap_or_else(|| expand(&text));
            let mut hints: Vec<_> = if self.covered || !hinting {
                Vec::new()
            } else {
                let from = self
                    .buffer
                    .hints
                    .partition_point(|hint| hint.at < span.start);
                self.buffer.hints[from..]
                    .iter()
                    .take_while(|hint| hint.at <= span.end)
                    .map(|hint| (hint.at - span.start, hint))
                    .collect()
            };
            for ghost in ghost
                .iter()
                .filter(|ghost| (span.start..=span.end).contains(&ghost.at))
            {
                let place = hints.partition_point(|(_, hint)| hint.at <= ghost.at);
                hints.insert(place, (ghost.at - span.start, ghost));
            }
            let runs = text_runs(kinds, &map, &hints, &mono, &theme);
            let blank = shown.trim_start().is_empty();
            let indent = if blank {
                rows.last().map_or(0, |row: &Row| row.indent)
            } else {
                shown.len() - shown.trim_start().len()
            };
            let (shown, map) = weave(shown, map, text.len(), &hints);
            rows.push(Row {
                ahead: hints
                    .iter()
                    .filter(|(_, hint)| hint.after_caret)
                    .map(|(at, hint)| (*at, hint.text.len()))
                    .collect(),
                line: hidden.line(first + ix),
                start: span.start,
                shaped: window
                    .text_system()
                    .shape_line(shown.into(), font_size, &runs, None),
                map,
                len: text.len(),
                indent,
            });
        }
        let mut sticky: Vec<(Row, Pixels)> = Vec::new();
        for level in 0..pins {
            let row = (self.scroll.y - TOP_PADDING) / line_height + level as f32;
            let row = skip(gap, &hidden, row);
            let scope = [row.ceil(), row.floor()].into_iter().find_map(|row| {
                let scopes = (row >= 1. && (row as usize) < count)
                    .then(|| self.scopes(hidden.line(row as usize)))?;
                scopes
                    .get(level)
                    .copied()
                    .filter(|scope| (hidden.row(scope.header) as f32) < row)
            });
            let Some(scope) = scope else {
                break;
            };
            let end = TOP_PADDING + line_height * row_of(scope.end) as f32 - self.scroll.y;
            let start = self.buffer.line_start(scope.header);
            let span = start
                ..self
                    .buffer
                    .clip(self.buffer.line_end(scope.header).min(start + 1000));
            let (shown, map) = expand(&self.buffer.slice(span.clone()).to_string());
            let kinds = self.decorate(span.clone());
            let runs = text_runs(&kinds, &map, &[], &mono, &theme);
            let shaped = window
                .text_system()
                .shape_line(shown.into(), font_size, &runs, None);
            let row = Row {
                line: scope.header,
                start,
                shaped,
                map,
                len: span.len(),
                indent: 0,
                ahead: Vec::new(),
            };
            sticky.push((row, (line_height * level as f32).min(end)));
        }
        let widest = rows
            .iter()
            .map(|row| row.shaped.width)
            .fold(px(0.), Pixels::max);
        let room = bounds.size.width - gutter - TEXT_INSET - SCROLLBAR - map_width;
        self.scroll.x = self
            .scroll
            .x
            .min((widest + char_width * 8. - room).max(px(0.)));

        let total = line_height * (count - 1 + extra) as f32 + height;
        let thumb = (count > 1 && total > height).then(|| {
            let length = (height * (height / total)).max(px(28.));
            let ratio = (height - length) / (total - height);
            let origin = point(
                bounds.right() - SCROLLBAR,
                bounds.top() + self.scroll.y * ratio,
            );
            (Bounds::new(origin, size(SCROLLBAR, length)), ratio)
        });
        let wide = widest + char_width * 8.;
        let across = (widest > room && room > px(60.)).then(|| {
            let length = (room * (room / wide)).max(px(36.));
            let ratio = (room - length) / (wide - room);
            let origin = point(
                bounds.left() + gutter + self.scroll.x * ratio,
                bounds.bottom() - ACROSS,
            );
            (Bounds::new(origin, size(length, ACROSS)), ratio)
        });
        let map = (map_width > px(0.)).then(|| {
            let fit = f32::from(height) / MAP_LINE;
            let most = (count as f32 - fit).max(0.);
            let progress = self.scroll.y / (line_height * (count.max(2) - 1) as f32);
            let first = (most * progress).clamp(0., most);
            let from = (first as usize) / 128 * 128;
            let to = (from + fit as usize + 260).min(count);
            let look = theme.syntax;
            let stale = self.map.as_ref().is_none_or(|map| {
                map.version != self.highlight_version || map.range != (from..to) || map.look != look
            });
            if stale && self.map_task.is_none() {
                let version = self.highlight_version;
                let (syntax, rope) = (self.buffer.syntax.clone(), self.buffer.rope.clone());
                let lines: Vec<usize> = (from..to).map(|row| hidden.line(row)).collect();
                let work = crate::git::query(cx, move || draw_map(&syntax, &rope, &lines, look));
                let range = from..to;
                self.map_task = Some(cx.spawn(async move |this, cx| {
                    let image = work.await;
                    this.update(cx, |this, cx| {
                        if let Some(old) = this.map.replace(Minimap {
                            version,
                            range,
                            look,
                            image,
                        }) {
                            crate::viewer::figures::discard(old.image, cx);
                        }
                        this.map_task = None;
                        cx.notify();
                    })
                    .ok();
                }));
            }
            let origin = point(bounds.right() - SCROLLBAR - map_width, bounds.top());
            let image = self
                .map
                .as_ref()
                .map(|map| (map.range.clone(), map.image.clone()));
            Map {
                bounds: Bounds::new(origin, size(map_width, height)),
                first,
                image,
            }
        });
        let layout = Rc::new(Layout {
            map,
            bounds,
            text_x: bounds.left() + gutter + TEXT_INSET - self.scroll.x,
            gutter,
            char_width,
            line_height,
            top,
            first,
            hidden,
            gap,
            rows,
            sticky,
            thumb,
            across,
        });
        self.layout = Some(layout.clone());
        layout
    }

    fn paint(&self, layout: &Layout, window: &mut Window, cx: &mut App) -> Spots {
        let theme = cx.theme().clone();
        let colors = theme.colors;
        let bounds = layout.bounds;
        let height = layout.line_height;
        let focused = self.focus.is_focused(window);
        let text_left = bounds.left() + layout.gutter;
        let below = Bounds::from_corners(
            point(bounds.left(), bounds.top() + layout.pinned()),
            bounds.bottom_right(),
        );
        let text_bounds = Bounds::from_corners(
            point(text_left, below.top()),
            bounds.bottom_right()
                - point(
                    layout.map_width()
                        + if layout.map.is_some() {
                            SCROLLBAR
                        } else {
                            px(0.)
                        },
                    px(0.),
                ),
        );
        let visible = layout.rows.first().map_or(0, |row| row.start)
            ..layout.rows.last().map_or(0, |row| row.start + row.len + 1);
        let active: Vec<usize> = self
            .buffer
            .selections
            .iter()
            .map(|selection| self.buffer.line_of(selection.head))
            .collect();
        let carets = self
            .buffer
            .selections
            .iter()
            .all(|selection| selection.is_empty());
        let mut spots = Vec::new();
        let mut blame_hit = None;

        let mono = font(theme.fonts.mono.clone());
        let shape = |text: String, color: Hsla, window: &Window| {
            let run = TextRun {
                len: text.len(),
                font: mono.clone(),
                color,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            window
                .text_system()
                .shape_line(text.into(), theme.fonts.mono_size, &[run], None)
        };
        let band = |range: &Range<usize>, color: Hsla, window: &mut Window| {
            for row in &layout.rows {
                let end = row.start + row.len;
                if range.end < row.start
                    || range.start > end
                    || (range.start == end && range.end == end)
                {
                    continue;
                }
                let from = row.shaped.x_for_index(row.shown(range.start));
                let to = row.x(range.end)
                    + if range.end > end {
                        layout.char_width * 0.6
                    } else {
                        px(0.)
                    };
                if to > from {
                    let origin = point(layout.text_x + from, layout.y(row.line));
                    window.paint_quad(
                        fill(Bounds::new(origin, size(to - from, height)), color)
                            .corner_radii(px(2.)),
                    );
                }
            }
        };

        window.with_content_mask(
            Some(ContentMask {
                bounds: text_bounds,
            }),
            |window| {
                for row in &layout.rows {
                    if self.is_heading(row.line) && row.shaped.width > layout.char_width * 2. {
                        let origin = point(text_left, layout.y(row.line));
                        let area = Bounds::new(origin, size(text_bounds.size.width, height));
                        window.paint_quad(fill(area, colors.element));
                    }
                }
                for hunk in self.hunks.iter().filter(|_| self.readonly) {
                    let (top, end) = (layout.y(hunk.lines.start), layout.y(hunk.lines.end));
                    let area = Bounds::new(
                        point(text_left, top),
                        size(text_bounds.size.width, end - top),
                    );
                    let color = hunk_color(hunk.kind).hsla(cx).opacity(0.13);
                    window.paint_quad(fill(area, color));
                }
                if carets && focused && settings::flag("active_line", cx) {
                    for line in &active {
                        let origin = point(text_left, layout.y(*line));
                        window.paint_quad(fill(
                            Bounds::new(origin, size(text_bounds.size.width, height)),
                            colors.editor_active_line,
                        ));
                    }
                }
                if let Some((line, top)) = self.debug.at {
                    let origin = point(text_left, layout.y(line));
                    let color = if top { colors.warning } else { colors.success };
                    window.paint_quad(fill(
                        Bounds::new(origin, size(text_bounds.size.width, height)),
                        color.opacity(0.16),
                    ));
                }
                for (line, text) in &self.debug.beside {
                    if let Some(row) = layout.row(*line) {
                        let shaped = shape(text.to_string(), colors.warning.opacity(0.75), window);
                        let x = layout.text_x + row.shaped.width + layout.char_width * 4.;
                        let _ = shaped.paint(point(x, layout.y(*line)), height, window, cx);
                    }
                }
                for (line, text) in &self.proof.faults {
                    if let Some(row) = layout.row(*line) {
                        let shaped = shape(text.to_string(), colors.danger.opacity(0.85), window);
                        let x = layout.text_x + row.shaped.width + layout.char_width * 4.;
                        let _ = shaped.paint(point(x, layout.y(*line)), height, window, cx);
                    }
                }
                for conflict in &self.conflicts {
                    let end = conflict.lines.end;
                    let split = end - 1 - conflict.incoming.matches('\n').count();
                    for (lines, color) in [
                        (conflict.lines.start..split, colors.info),
                        (split..end, colors.success),
                    ] {
                        let top = layout.y(lines.start).max(text_bounds.top());
                        let bottom = layout.y(lines.end).min(text_bounds.bottom());
                        if bottom > top {
                            window.paint_quad(fill(
                                Bounds::new(
                                    point(text_left, top),
                                    size(text_bounds.size.width, bottom - top),
                                ),
                                color.opacity(0.1),
                            ));
                        }
                    }
                }
                let unit =
                    layout.char_width * self.buffer.indent.replace('\t', "    ").len() as f32;
                for row in layout
                    .rows
                    .iter()
                    .filter(|_| settings::flag("indent_guides", cx))
                {
                    let steps = row
                        .indent
                        .div_ceil(self.buffer.indent.replace('\t', "    ").len());
                    for step in 0..steps {
                        let origin = point(layout.text_x + unit * step as f32, layout.y(row.line));
                        window.paint_quad(fill(
                            Bounds::new(origin, size(px(1.), height)),
                            colors.border.opacity(0.7),
                        ));
                    }
                }
                for range in self
                    .twins(&layout.rows)
                    .iter()
                    .filter(|_| carets && focused && settings::flag("highlight_word", cx))
                {
                    band(range, colors.text.opacity(0.12), window);
                }
                for matches in self
                    .find
                    .iter()
                    .map(|find| &find.matches)
                    .chain([&self.found])
                {
                    let from = matches.partition_point(|range| range.end < visible.start);
                    for range in matches[from..]
                        .iter()
                        .take_while(|range| range.start < visible.end)
                    {
                        band(range, colors.warning.opacity(0.28), window);
                    }
                }
                for range in self
                    .vim
                    .iter()
                    .filter_map(|vim| vim.flash.as_ref())
                    .flat_map(|(ranges, _)| ranges)
                {
                    band(range, colors.accent.opacity(0.35), window);
                }
                for selection in self
                    .buffer
                    .selections
                    .iter()
                    .filter(|selection| !selection.is_empty())
                {
                    let color = if focused {
                        colors.selection
                    } else {
                        colors.selection.opacity(0.6)
                    };
                    band(&selection.range(), color, window);
                }
                if carets
                    && focused
                    && settings::flag("match_brackets", cx)
                    && let Some((open, close)) = self.buffer.matching_bracket(self.head())
                {
                    for at in [open, close] {
                        band(&(at..at + 1), colors.accent.opacity(0.3), window);
                    }
                }
                for row in &layout.rows {
                    let _ = row.shaped.paint(
                        point(layout.text_x, layout.y(row.line)),
                        height,
                        window,
                        cx,
                    );
                }
                for (range, item) in self
                    .diagnostics
                    .iter()
                    .filter(|(range, _)| range.start < visible.end && range.end >= visible.start)
                {
                    let color = severity_color(item.severity).hsla(cx);
                    for row in &layout.rows {
                        let end = row.start + row.len;
                        if range.start <= end && range.end >= row.start {
                            let from = row.x(range.start);
                            let width = (row.x(range.end) - from).max(layout.char_width);
                            let origin =
                                point(layout.text_x + from, layout.y(row.line) + height - px(4.));
                            window.paint_underline(
                                origin,
                                width,
                                &UnderlineStyle {
                                    thickness: px(1.),
                                    color: Some(color),
                                    wavy: true,
                                },
                            );
                        }
                    }
                }
                if let Some(range) = &self.marked {
                    for row in layout
                        .rows
                        .iter()
                        .filter(|row| row.start <= range.start && range.end <= row.start + row.len)
                    {
                        let origin = point(
                            layout.text_x + row.x(range.start),
                            layout.y(row.line) + height - px(3.),
                        );
                        window.paint_quad(fill(
                            Bounds::new(
                                origin,
                                size(row.x(range.end) - row.x(range.start), px(1.)),
                            ),
                            colors.text,
                        ));
                    }
                }
                let line = self.buffer.line_of(self.head());
                if let Some(ghost) = &self.ghost
                    && let Some(row) = layout.row(line)
                {
                    let y = layout.y(line);
                    for (ix, text) in ghost.lines().enumerate().skip(1) {
                        let origin = point(layout.text_x, y + height * ix as f32);
                        let more = shape(text, colors.accent.opacity(0.75), window);
                        let _ = more.paint(origin, height, window, cx);
                    }
                    let key = shape("Tab".into(), colors.text_muted, window);
                    let origin =
                        point(layout.text_x + row.shaped.width + layout.char_width * 2., y);
                    let chip = Bounds::new(
                        origin - point(px(5.), px(-2.)),
                        size(key.width + px(10.), height - px(4.)),
                    );
                    window.paint_quad(fill(chip, colors.element).corner_radii(px(4.)));
                    let _ = key.paint(origin, height, window, cx);
                }
                let mut beside = px(0.);
                for ix in layout.rows.iter().map(|row| row.line) {
                    let Some(row) = layout.row(ix) else { continue };
                    if self.ghost.is_some() && ix == line
                        || self.debug.beside.iter().any(|(at, _)| *at == ix)
                        || self.proof.faults.iter().any(|(at, _)| *at == ix)
                    {
                        continue;
                    }
                    let gap = layout.char_width * if self.is_folded(ix) { 8. } else { 4. };
                    let mut x = layout.text_x + row.shaped.width + gap;
                    for (at, lens) in self.lenses_at(ix) {
                        let text = shape(lens.title.clone(), colors.text_disabled, window);
                        let origin = point(x, layout.y(ix));
                        let _ = text.paint(origin, height, window, cx);
                        spots.push((Bounds::new(origin, size(text.width, height)), at));
                        x += text.width + layout.char_width * 3.;
                        if ix == line {
                            beside = x - layout.text_x - row.shaped.width - gap;
                        }
                    }
                }
                if carets
                    && focused
                    && let Some(row) = layout.row(line)
                    && self.ghost.is_none()
                    && !self.debug.beside.iter().any(|(at, _)| *at == line)
                    && !self.proof.faults.iter().any(|(at, _)| *at == line)
                    && let Some(blame) = self.blame_at(line, cx)
                {
                    let text = if blame.is_uncommitted() {
                        "You, uncommitted changes".to_string()
                    } else {
                        format!(
                            "{}, {} • {}",
                            blame.author,
                            git::ago(blame.time),
                            blame.summary
                        )
                    };
                    let ghost = shape(text, colors.text_disabled, window);
                    let origin = point(
                        layout.text_x
                            + row.shaped.width
                            + layout.char_width * if self.is_folded(line) { 8. } else { 4. }
                            + beside,
                        layout.y(line),
                    );
                    let _ = ghost.paint(origin, height, window, cx);
                    if !blame.is_uncommitted() {
                        blame_hit = Some((
                            Bounds::new(origin, size(ghost.width, height)),
                            blame.hash.clone(),
                        ));
                    }
                }
                let vim = self
                    .vim
                    .as_ref()
                    .filter(|vim| vim.mode != crate::vim::Mode::Insert && self.vim_line.is_none());
                if let Some(vim) = vim {
                    for at in vim.cursors(&self.buffer) {
                        let Some(origin) = layout.point(&self.buffer, at) else {
                            continue;
                        };
                        let letter = layout
                            .row(self.buffer.line_of(at))
                            .and_then(|row| row.letter(at))
                            .filter(|c| !c.is_whitespace());
                        let width = match (letter, layout.point(&self.buffer, self.buffer.next(at)))
                        {
                            (Some(_), Some(next)) if next.y == origin.y && next.x > origin.x => {
                                next.x - origin.x
                            }
                            _ => layout.char_width,
                        };
                        let area = Bounds::new(origin, size(width, height));
                        if !focused {
                            window.paint_quad(gpui::outline(
                                area,
                                colors.editor_cursor.opacity(0.6),
                                gpui::BorderStyle::Solid,
                            ));
                        } else if vim.is_pending() || vim.mode == crate::vim::Mode::Replace {
                            window.paint_quad(fill(
                                Bounds::new(
                                    origin + point(px(0.), height - px(3.)),
                                    size(width, px(3.)),
                                ),
                                colors.editor_cursor,
                            ));
                        } else {
                            window
                                .paint_quad(fill(area, colors.editor_cursor).corner_radii(px(1.)));
                            if let Some(letter) = letter {
                                let _ = shape(letter.to_string(), colors.editor, window)
                                    .paint(origin, height, window, cx);
                            }
                        }
                    }
                }
                if focused && self.blink_on && vim.is_none() {
                    for selection in &self.buffer.selections {
                        if let Some(origin) = layout.point(&self.buffer, selection.head) {
                            let quad = match settings::text("cursor_style", cx).as_str() {
                                "Block" => fill(
                                    Bounds::new(origin, size(layout.char_width, height)),
                                    colors.editor_cursor.opacity(0.45),
                                ),
                                "Underline" => fill(
                                    Bounds::new(
                                        origin + point(px(0.), height - px(2.)),
                                        size(layout.char_width, px(2.)),
                                    ),
                                    colors.editor_cursor,
                                ),
                                _ => fill(
                                    Bounds::new(origin, size(px(2.), height)),
                                    colors.editor_cursor,
                                ),
                            };
                            window.paint_quad(quad);
                        }
                    }
                }
            },
        );

        let numbers = settings::text("line_numbers", cx);
        window.with_content_mask(Some(ContentMask { bounds: below }), |window| {
            for row in &layout.rows {
                let current = active.contains(&row.line);
                let color = if current {
                    colors.editor_active_line_number
                } else {
                    colors.editor_line_number
                };
                if numbers != "Off"
                    && let Some(own) = self.number_of(row.line)
                {
                    let relative = numbers == "Relative" && self.results.is_none();
                    let shown = if relative && !current {
                        row.line.abs_diff(active[0])
                    } else {
                        own
                    };
                    let number = shape(shown.to_string(), color, window);
                    let x = text_left - px(28.) - number.width;
                    let _ = number.paint(point(x, layout.y(row.line)), height, window, cx);
                }
                let folded = self.is_folded(row.line);
                if folded || (self.over_gutter && folds::foldable(&self.buffer.rope, row.line)) {
                    let icon = if folded {
                        IconName::ChevronRight
                    } else {
                        IconName::ChevronDown
                    };
                    let side = px(12.);
                    let origin = point(
                        text_left - px(24.),
                        layout.y(row.line) + (height - side) / 2.,
                    );
                    let color = if folded {
                        colors.text_accent
                    } else {
                        colors.icon_muted
                    };
                    let _ = window.paint_svg(
                        Bounds::new(origin, size(side, side)),
                        icon.path().into(),
                        gpui::TransformationMatrix::unit(),
                        color,
                        cx,
                    );
                }
                if folded {
                    let chip = Bounds::new(
                        point(
                            layout.text_x + row.shaped.width + layout.char_width,
                            layout.y(row.line) + px(3.),
                        ),
                        size(layout.char_width * 3.5, height - px(6.)),
                    );
                    if chip.left() > text_left {
                        window.paint_quad(
                            fill(chip, colors.accent.opacity(0.18)).corner_radii(px(4.)),
                        );
                        let dots = shape("···".into(), colors.text_accent, window);
                        let _ = dots.paint(
                            point(chip.left() + layout.char_width * 0.25, layout.y(row.line)),
                            height,
                            window,
                            cx,
                        );
                    }
                }
            }
            let dot = |line: usize, color: Hsla, filled: bool, window: &mut Window| {
                let side = px(9.);
                let origin = point(
                    bounds.left() + px(5.),
                    layout.y(line) + (height - side) / 2.,
                );
                window.paint_quad(gpui::quad(
                    Bounds::new(origin, size(side, side)),
                    side / 2.,
                    if filled {
                        color
                    } else {
                        gpui::transparent_black()
                    },
                    px(1.5),
                    color,
                    gpui::BorderStyle::Solid,
                ));
            };
            for (line, state) in &self.proof.tests {
                let taken = self.debug.breaks.iter().any(|one| one.line == *line);
                if layout.row(*line).is_none() || taken {
                    continue;
                }
                let (icon, color) = crate::tests::view::state_icon(*state);
                let side = px(13.);
                let place = point(
                    bounds.left() + px(9.5) - side / 2.,
                    layout.y(*line) + (height - side) / 2.,
                );
                let _ = window.paint_svg(
                    Bounds::new(place, size(side, side)),
                    icon.path().into(),
                    gpui::TransformationMatrix::unit(),
                    if self.over_break == Some(*line) {
                        colors.text
                    } else {
                        color.hsla(cx)
                    },
                    cx,
                );
            }
            for row in &layout.rows {
                if let Some(hit) = self.proof.cover.get(&row.line) {
                    let color = if *hit { colors.success } else { colors.danger };
                    window.paint_quad(fill(
                        Bounds::new(
                            point(bounds.left(), layout.y(row.line)),
                            size(px(3.), height),
                        ),
                        color.opacity(0.7),
                    ));
                }
            }
            let free = |line: &usize| !self.proof.tests.iter().any(|(at, _)| at == line);
            if let Some(line) = self.over_break.filter(free) {
                dot(line, colors.danger.opacity(0.4), true, window);
            }
            for one in &self.debug.breaks {
                let color = crate::debug::view::break_color(one, self.debug.active);
                let filled = color != Color::Placeholder;
                if layout.row(one.line).is_some() {
                    dot(one.line, color.hsla(cx), filled, window);
                }
            }
            if let Some((line, top)) = self.debug.at {
                let marked = self.debug.breaks.iter().any(|one| one.line == line);
                let side = if marked { px(9.) } else { px(13.) };
                let place = point(
                    bounds.left() + px(9.5) - side / 2.,
                    layout.y(line) + (height - side) / 2.,
                );
                let _ = window.paint_svg(
                    Bounds::new(place, size(side, side)),
                    IconName::ArrowRight.path().into(),
                    gpui::TransformationMatrix::unit(),
                    if marked {
                        colors.editor
                    } else if top {
                        colors.warning
                    } else {
                        colors.success
                    },
                    cx,
                );
            }
            for hunk in &self.hunks {
                let color = hunk_color(hunk.kind).hsla(cx);
                let bar = if hunk.kind == HunkKind::Deleted {
                    Bounds::new(
                        point(text_left - px(8.), layout.y(hunk.lines.start) - px(2.)),
                        size(px(6.), px(4.)),
                    )
                } else {
                    Bounds::new(
                        point(text_left - px(8.), layout.y(hunk.lines.start)),
                        size(
                            px(3.),
                            (layout.y(hunk.lines.end) - layout.y(hunk.lines.start)).max(px(3.)),
                        ),
                    )
                };
                window.paint_quad(fill(bar, color).corner_radii(px(1.)));
            }
        });
        let mut edge = bounds.top();
        for (row, y) in &layout.sticky {
            let origin = point(bounds.left(), bounds.top() + *y);
            let strip = Bounds::from_corners(
                point(bounds.left(), edge),
                point(bounds.right() - SCROLLBAR, (origin.y + height).max(edge)),
            );
            edge = strip.bottom();
            window.with_content_mask(Some(ContentMask { bounds: strip }), |window| {
                window.paint_quad(fill(
                    strip,
                    if strip.contains(&window.mouse_position()) {
                        colors.element_hover
                    } else {
                        colors.element.opacity(0.35)
                    },
                ));
                if numbers != "Off" {
                    let number = shape(
                        (row.line + 1).to_string(),
                        colors.editor_line_number,
                        window,
                    );
                    let _ = number.paint(
                        point(text_left - px(28.) - number.width, origin.y),
                        height,
                        window,
                        cx,
                    );
                }
                let text =
                    Bounds::from_corners(point(text_left, strip.top()), strip.bottom_right());
                window.with_content_mask(Some(ContentMask { bounds: text }), |window| {
                    let _ = row
                        .shaped
                        .paint(point(layout.text_x, origin.y), height, window, cx);
                });
            });
        }
        if edge > bounds.top() {
            window.paint_quad(fill(
                Bounds::new(
                    point(bounds.left(), edge),
                    size(bounds.size.width - SCROLLBAR, px(1.)),
                ),
                colors.border,
            ));
        }

        if let Some(map) = &layout.map {
            window.with_content_mask(Some(ContentMask { bounds: map.bounds }), |window| {
                let area = map.bounds;
                window.paint_quad(fill(
                    Bounds::new(area.origin, size(px(1.), area.size.height)),
                    colors.border_variant,
                ));
                let shown = bounds.size.height / height;
                let first = self.scroll.y / height;
                let top = area.top() + px((first - map.first) * MAP_LINE);
                let hovered =
                    area.contains(&window.mouse_position()) || matches!(self.drag, Some(Drag::Map));
                window.paint_quad(fill(
                    Bounds::new(
                        point(area.left(), top),
                        size(area.size.width, px(shown * MAP_LINE)),
                    ),
                    colors.text.opacity(if hovered { 0.1 } else { 0.055 }),
                ));
                if let Some((range, image)) = &map.image {
                    let origin = point(
                        area.left() + px(6.),
                        area.top() + px((range.start as f32 - map.first) * MAP_LINE),
                    );
                    let place = Bounds::new(
                        origin,
                        size(px(MAP_PIXELS as f32), px(range.len() as f32 * MAP_LINE)),
                    );
                    let _ = window.paint_image(place, Default::default(), image.clone(), 0, false);
                }
            });
        }
        if let Some((thumb, _)) = layout.across {
            let dragging = matches!(self.drag, Some(Drag::Across(_)));
            window.paint_quad(
                fill(
                    thumb,
                    colors.text.opacity(if dragging { 0.34 } else { 0.2 }),
                )
                .corner_radii(px(3.)),
            );
        }
        if let Some((thumb, _)) = layout.thumb {
            let total = self.buffer.row_count() as f32 - 1. + bounds.size.height / height;
            let mark =
                |line: usize, length: usize, inset: Pixels, color: Hsla, window: &mut Window| {
                    let y = bounds.top()
                        + bounds.size.height * (layout.hidden.row(line) as f32 / total);
                    let tall = (bounds.size.height * (length as f32 / total)).max(px(2.));
                    window.paint_quad(fill(
                        Bounds::new(
                            point(bounds.right() - SCROLLBAR + inset, y),
                            size(px(3.), tall),
                        ),
                        color,
                    ));
                };
            for hunk in &self.hunks {
                mark(
                    hunk.lines.start,
                    hunk.lines.len(),
                    px(0.),
                    hunk_color(hunk.kind).hsla(cx),
                    window,
                );
            }
            for range in self
                .find
                .iter()
                .flat_map(|find| find.matches.iter().take(500))
                .chain(self.found.iter().take(500))
            {
                mark(
                    self.buffer.line_of(range.start),
                    1,
                    px(4.),
                    colors.warning,
                    window,
                );
            }
            for (range, item) in self
                .diagnostics
                .iter()
                .filter(|(_, item)| item.severity < 3)
            {
                mark(
                    self.buffer.line_of(range.start),
                    1,
                    px(8.),
                    severity_color(item.severity).hsla(cx),
                    window,
                );
            }
            let dragging = matches!(self.drag, Some(Drag::Scrollbar(_)));
            let color = colors.text.opacity(if dragging { 0.28 } else { 0.14 });
            window.paint_quad(fill(thumb, color).corner_radii(px(3.)));
        }
        (blame_hit, spots)
    }

    fn drag_map(&mut self, layout: &Layout, y: Pixels, cx: &mut Context<Self>) {
        let Some(map) = &layout.map else {
            return;
        };
        let rows = self.buffer.row_count() as f32;
        let shown = layout.bounds.size.height / layout.line_height;
        let fit = f32::from(map.bounds.size.height) / MAP_LINE;
        let at = (y - map.bounds.top()) / px(MAP_LINE);
        let row = if rows > fit { at / fit * rows } else { at };
        self.scroll.y = layout.line_height * (row - shown / 2.).clamp(0., (rows - 1.).max(0.));
        self.glide = None;
        cx.notify();
    }

    pub fn jump(&mut self, line_start: usize, cx: &mut Context<Self>) {
        let line = self.buffer.line(self.buffer.line_of(line_start));
        let lead = line.len() - line.trim_start().len();
        self.select(
            vec![Selection::caret(line_start + lead)],
            Reveal::Nearest,
            cx,
        );
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(layout) = self.layout.clone() else {
            return;
        };
        window.focus(&self.focus);
        self.completion = None;
        self.glide = None;
        if let Some((thumb, ratio)) = layout
            .thumb
            .filter(|_| event.position.x >= layout.bounds.right() - SCROLLBAR)
        {
            if !thumb.contains(&event.position) {
                self.scroll.y =
                    (event.position.y - layout.bounds.top() - thumb.size.height / 2.) / ratio;
            }
            self.drag = Some(Drag::Scrollbar(
                f32::from(event.position.y) - f32::from(self.scroll.y) * ratio,
            ));
            cx.notify();
            return;
        }
        if let Some((thumb, ratio)) = layout.across.filter(|_| {
            event.position.y >= layout.bounds.bottom() - ACROSS
                && event.position.x >= layout.bounds.left() + layout.gutter
        }) {
            if !thumb.contains(&event.position) {
                self.scroll.x = (event.position.x
                    - layout.bounds.left()
                    - layout.gutter
                    - thumb.size.width / 2.)
                    .max(px(0.))
                    / ratio;
            }
            self.drag = Some(Drag::Across(
                f32::from(event.position.x) - f32::from(self.scroll.x) * ratio,
            ));
            cx.notify();
            return;
        }
        if layout
            .map
            .as_ref()
            .is_some_and(|map| map.bounds.contains(&event.position))
        {
            self.drag = Some(Drag::Map);
            self.drag_map(&layout, event.position.y, cx);
            return;
        }
        if let Some((row, _)) = layout
            .sticky
            .iter()
            .find(|(_, y)| event.position.y < layout.bounds.top() + *y + layout.line_height)
        {
            self.jump(self.buffer.line_start(row.line), cx);
            return;
        }
        let at = layout.offset(&self.buffer, event.position);
        let modifiers = event.modifiers;
        if modifiers.secondary() {
            self.select(vec![Selection::caret(at)], Reveal::Nearest, cx);
            self.locate(false, at, cx);
            return;
        }
        let line = self.buffer.line_of(at);
        if event.click_count == 2 && self.is_heading(line) {
            return self.locate(false, at, cx);
        }
        if layout.on_breaks(event.position)
            && !self.debug.breaks.iter().any(|one| one.line == line)
            && self.proof.tests.iter().any(|(at, _)| *at == line)
        {
            if let (Some(tests), Some(path)) = (self.tests.clone(), self.path.clone()) {
                if self.buffer.is_dirty() && !self.changed_on_disk() {
                    self.write(cx);
                }
                let text = self.buffer.rope.to_string();
                cx.defer(move |cx| {
                    tests.update(cx, |tests, cx| {
                        if let Some(scope) = tests.nearest(&path, &text, line) {
                            tests.start(scope, false, cx)
                        }
                    })
                });
            }
            return;
        }
        if let (Some(debugger), true) = (&self.debugger, layout.on_breaks(event.position)) {
            if let Some(path) = &self.path {
                debugger.update(cx, |debugger, cx| debugger.toggle_break(path, line, cx));
            }
            return;
        }
        let gutter = event.position.x < layout.bounds.left() + layout.gutter;
        let after = layout.row(line).map_or(px(0.), |row| {
            event.position.x - layout.text_x - row.shaped.width
        });
        let chip =
            self.is_folded(line) && after > layout.char_width && after < layout.char_width * 5.;
        if chip
            || (gutter && event.position.x > layout.bounds.left() + layout.gutter - px(28.))
                && (self.is_folded(line) || folds::foldable(&self.buffer.rope, line))
        {
            self.toggle_fold(line, cx);
            return;
        }
        let unit = match event.click_count {
            _ if gutter => self.buffer.line_start(line)..self.buffer.line_start(line + 1),
            1 => at..at,
            2 => self.buffer.word_at(at),
            _ => self.buffer.line_start(line)..self.buffer.line_start(line + 1),
        };
        let mut selections = self.buffer.selections.clone();
        if modifiers.shift {
            if let Some(last) = selections.last_mut() {
                last.head = at;
            }
        } else {
            if !modifiers.alt {
                selections.clear();
            } else if event.click_count > 1 {
                selections.pop();
            }
            selections.push(Selection {
                anchor: unit.start,
                head: unit.end,
            });
        }
        let level = if gutter { 3 } else { event.click_count };
        self.drag = Some(Drag::Text(
            if modifiers.shift {
                selections[0].anchor..selections[0].anchor
            } else {
                unit
            },
            level,
        ));
        self.select(selections, Reveal::Nearest, cx);
        self.reveal = None;
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, hovered: bool, cx: &mut Context<Self>) {
        let Some(layout) = self.layout.clone() else {
            return;
        };
        if event.pressed_button.is_none() {
            self.drag = None;
        }
        let over_pins = hovered && event.position.y < layout.bounds.top() + layout.pinned();
        if over_pins || self.over_pins {
            self.over_pins = over_pins;
            cx.notify();
        }
        let hovered = hovered && !over_pins;
        let over_break = (hovered && self.debugger.is_some() && layout.on_breaks(event.position))
            .then(|| {
                self.buffer
                    .line_of(layout.offset(&self.buffer, event.position))
            });
        if self.over_break != over_break {
            self.over_break = over_break;
            cx.notify();
        }
        let over_gutter = hovered && event.position.x < layout.bounds.left() + layout.gutter;
        if self.over_gutter != over_gutter {
            self.over_gutter = over_gutter;
            cx.notify();
        }
        match self.drag.clone() {
            Some(Drag::Map) => self.drag_map(&layout, event.position.y, cx),
            Some(Drag::Scrollbar(anchor)) => {
                if let Some((_, ratio)) = layout.thumb {
                    self.scroll.y = px((f32::from(event.position.y) - anchor) / ratio);
                    cx.notify();
                }
            }
            Some(Drag::Across(anchor)) => {
                if let Some((_, ratio)) = layout.across {
                    self.scroll.x = px(((f32::from(event.position.x) - anchor) / ratio).max(0.));
                    cx.notify();
                }
            }
            Some(Drag::Text(origin, level)) => {
                let at = layout.offset(&self.buffer, event.position);
                let unit = match level {
                    1 => at..at,
                    2 => self.buffer.word_at(at),
                    _ => {
                        let line = self.buffer.line_of(at);
                        self.buffer.line_start(line)..self.buffer.line_start(line + 1)
                    }
                };
                let selection = if at < origin.start {
                    Selection {
                        anchor: origin.end,
                        head: unit.start,
                    }
                } else {
                    Selection {
                        anchor: origin.start,
                        head: unit.end.max(origin.end),
                    }
                };
                if self.buffer.selections.last() != Some(&selection) {
                    let mut selections = self.buffer.selections.clone();
                    selections.pop();
                    selections.push(selection);
                    self.select(selections, Reveal::Nearest, cx);
                }
            }
            None if hovered => {
                let row = layout.under(event.position.y).saturating_sub(layout.first);
                let inside = layout.rows.get(row).is_some_and(|row| {
                    let x = event.position.x - layout.text_x;
                    x >= px(0.)
                        && x <= row.shaped.width
                        && event.position.x > layout.bounds.left() + layout.gutter
                });
                let at = layout.offset(&self.buffer, event.position);
                let home = inside
                    && self
                        .popup
                        .as_ref()
                        .is_some_and(|popup| popup.at == self.buffer.word_at(at).start);
                if home {
                    self.leaving = None;
                } else if self.popup.as_ref().is_some_and(|popup| !popup.signature) {
                    self.leave_hover(event.position, cx);
                } else if !inside {
                    self.hide_hover(cx);
                } else if self.hovering != Some(at)
                    && self.popup.is_none()
                    && self.ghost.is_none()
                    && settings::flag("hover_info", cx)
                {
                    self.hover(at, HOVER_DELAY, cx);
                }
                self.hovering = inside.then_some(at);
            }
            None => {
                if self
                    .popup
                    .as_ref()
                    .is_some_and(|popup| popup.bounds.get().contains(&event.position))
                {
                    self.leaving = None;
                    self.hovering = None;
                } else if self.popup.is_some() {
                    self.hovering = None;
                    self.leave_hover(event.position, cx);
                }
            }
        }
    }

    fn render_code(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let editor = cx.entity();
        let painted = editor.clone();
        let focus = self.focus.clone();
        let _ = window;
        canvas(
            move |bounds, window, cx| {
                let layout = editor.update(cx, |this, cx| this.prepare(bounds, window, cx));
                let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
                let peek = layout.gap.and_then(|(line, rows)| {
                    let origin = point(bounds.left(), layout.y(line) + layout.line_height);
                    let size = size(
                        bounds.size.width - SCROLLBAR - layout.map_width(),
                        layout.line_height * rows as f32,
                    );
                    let area = Bounds::new(origin, size).intersect(&bounds);
                    let mut peek = editor
                        .update(cx, |this, cx| this.render_peek(size.width, size.height, cx))?;
                    let top = bounds.top() + layout.pinned();
                    let mask = Bounds::from_corners(
                        point(area.left(), area.top().max(top)),
                        area.bottom_right(),
                    );
                    window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
                        peek.prepaint_as_root(origin, size.into(), window, cx)
                    });
                    Some((peek, mask))
                });
                (layout, hitbox, peek)
            },
            move |bounds, (layout, hitbox, peek): Drawn, window, cx| {
                let (blame, spots) = window
                    .with_content_mask(Some(ContentMask { bounds }), |window| {
                        painted.update(cx, |this, cx| this.paint(&layout, window, cx))
                    });
                window.handle_input(
                    &focus,
                    ElementInputHandler::new(bounds, painted.clone()),
                    cx,
                );
                painted.update(cx, |this, cx| {
                    if this.blamed != blame {
                        this.blamed = blame;
                        cx.notify();
                    }
                    if this.lens_spots != spots {
                        this.lens_spots = spots;
                        cx.notify();
                    }
                });
                if let Some((mut peek, bounds)) = peek {
                    window.with_content_mask(Some(ContentMask { bounds }), |window| {
                        peek.paint(window, cx)
                    });
                }
                let position = window.mouse_position();
                let text = position.x > bounds.left() + layout.gutter
                    && position.x < bounds.right() - SCROLLBAR - layout.map_width()
                    && (layout.across.is_none() || position.y < bounds.bottom() - ACROSS);
                let pinned = position.y < bounds.top() + layout.pinned()
                    && position.x < bounds.right() - SCROLLBAR;
                window.set_cursor_style(
                    if pinned {
                        CursorStyle::PointingHand
                    } else if text {
                        CursorStyle::IBeam
                    } else {
                        CursorStyle::Arrow
                    },
                    &hitbox,
                );
                let editor = painted.clone();
                let area = hitbox.clone();
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble || !area.is_hovered(window) {
                        return;
                    }
                    editor.update(cx, |this, cx| {
                        if event.button == MouseButton::Left {
                            this.mouse_down(event, window, cx);
                        } else if event.button == MouseButton::Right {
                            window.focus(&this.focus);
                            let at = layout.offset(&this.buffer, event.position);
                            if let (Some(debugger), Some(path), true) = (
                                this.debugger.clone(),
                                this.path.clone(),
                                layout.on_breaks(event.position),
                            ) {
                                let line = this.buffer.line_of(at);
                                let test = this
                                    .proof
                                    .tests
                                    .iter()
                                    .any(|(at, _)| *at == line)
                                    .then(|| this.tests.clone())
                                    .flatten()
                                    .zip(Some(this.buffer.rope.to_string()));
                                cx.stop_propagation();
                                window.defer(cx, {
                                    let position = event.position;
                                    move |window, cx| {
                                        ui::deploy_context_menu(
                                            position,
                                            window,
                                            cx,
                                            |menu, _, cx| {
                                                let scope =
                                                    test.as_ref().and_then(|(tests, text)| {
                                                        Some((
                                                            tests,
                                                            tests
                                                                .read(cx)
                                                                .nearest(&path, text, line)?,
                                                        ))
                                                    });
                                                let menu = match scope {
                                                    Some((
                                                        tests,
                                                        crate::tests::Scope::Test(
                                                            path,
                                                            group,
                                                            name,
                                                        ),
                                                    )) => crate::tests::view::test_menu(
                                                        menu, tests, &path, group, name,
                                                    )
                                                    .separator(),
                                                    _ => menu,
                                                };
                                                crate::debug::view::break_menu(
                                                    menu, &debugger, &path, line, cx,
                                                )
                                            },
                                        )
                                    }
                                });
                                return;
                            }
                            let inside = |selection: &Selection| selection.range().contains(&at);
                            if !this.buffer.selections.iter().any(inside) {
                                this.select(vec![Selection::caret(at)], Reveal::Nearest, cx);
                            }
                        }
                    });
                });
                let editor = painted.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble {
                        let hovered = hitbox.is_hovered(window);
                        editor.update(cx, |this, cx| this.mouse_move(event, hovered, cx));
                    }
                });
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        painted.update(cx, |this, cx| {
                            if this.drag.take().is_some() {
                                cx.notify();
                            }
                        });
                    }
                });
            },
        )
        .size_full()
    }

    fn render_blame(&self) -> Option<AnyElement> {
        let (area, hash) = self.blamed.as_ref()?;
        let origin = area.origin - self.layout.as_ref()?.bounds.origin;
        let card = CommitCard::build(self.git.downgrade(), hash.clone(), self.path.clone());
        Some(
            div()
                .id("inline-blame")
                .absolute()
                .left(origin.x)
                .top(origin.y)
                .w(area.size.width)
                .h(area.size.height)
                .hoverable_tooltip(card)
                .into_any_element(),
        )
    }

    fn render_lenses(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(layout) = &self.layout else {
            return Vec::new();
        };
        let top = layout.bounds.top() + layout.pinned();
        let spots = self.lens_spots.iter().filter(|(area, _)| area.top() >= top);
        spots
            .map(|(area, ix)| {
                let (origin, ix) = (area.origin - layout.bounds.origin, *ix);
                div()
                    .id(("lens", ix))
                    .absolute()
                    .left(origin.x)
                    .top(origin.y)
                    .w(area.size.width)
                    .h(area.size.height)
                    .cursor_pointer()
                    .border_b_1()
                    .border_color(gpui::transparent_black())
                    .hover(|style| style.border_color(cx.theme().colors.text_muted))
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| this.run_lens(ix, window, cx)))
                    .into_any_element()
            })
            .collect()
    }

    fn twins(&self, rows: &[Row]) -> Vec<Range<usize>> {
        let [one] = self.buffer.selections.as_slice() else {
            return Vec::new();
        };
        let word = one.is_empty();
        let range = if word {
            self.buffer.word_at(one.head)
        } else {
            one.range()
        };
        if self.find.is_some() || range.is_empty() || range.len() > 200 {
            return Vec::new();
        }
        let text = self.buffer.slice(range).to_string();
        if text.trim().is_empty() || text.contains('\n') {
            return Vec::new();
        }
        let joined = |c: Option<char>| word && c.is_some_and(super::buffer::is_word);
        let mut found = Vec::new();
        for row in rows {
            let line = self
                .buffer
                .slice(row.start..row.start + row.len)
                .to_string();
            found.extend(
                line.match_indices(&text)
                    .map(|(at, _)| at..at + text.len())
                    .filter(|at| {
                        !joined(line[..at.start].chars().next_back())
                            && !joined(line[at.end..].chars().next())
                    })
                    .map(|at| row.start + at.start..row.start + at.end),
            );
        }
        found.truncate(if found.len() > 1 { usize::MAX } else { 0 });
        found
    }

    fn render_find(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let find = self.find.as_ref()?;
        let current = self
            .buffer
            .selections
            .last()
            .map(|selection| selection.range());
        let (position, count) = match self.preview() {
            Some(view) => view.read(cx).found(),
            None => (
                find.matches
                    .iter()
                    .position(|range| Some(range) == current.as_ref()),
                find.matches.len(),
            ),
        };
        let status = match (find.invalid, position, count) {
            (true, ..) => "Invalid regex".to_string(),
            (_, _, 0) => "No results".into(),
            (_, Some(ix), count) => format!("{} of {count}", ix + 1),
            (_, None, count) => format!("{count} results"),
        };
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
                    if let Some(find) = &mut this.find {
                        match id {
                            "find-case" => find.case = !find.case,
                            "find-word" => find.word = !find.word,
                            _ => find.regex = !find.regex,
                        }
                    }
                    this.search(cx);
                }))
        };
        Some(
            v_flex()
                .absolute()
                .top_0()
                .right(px(20.))
                .w(rems_from_px(460.))
                .p_1p5()
                .gap_1()
                .elevation_1(cx)
                .rounded_t_none()
                .occlude()
                .child(
                    h_flex()
                        .gap_0p5()
                        .child(div().flex_1().min_w_0().child(find.query.clone()))
                        .child(toggle("find-case", "Aa", "Match case", find.case, cx))
                        .child(toggle("find-word", "W", "Whole word", find.word, cx))
                        .child(toggle(
                            "find-regex",
                            ".*",
                            "Regular expression",
                            find.regex,
                            cx,
                        ))
                        .child(
                            div().w(rems_from_px(76.)).px_1().child(
                                Label::new(status)
                                    .size(LabelSize::XSmall)
                                    .color(if count == 0 {
                                        Color::Danger
                                    } else {
                                        Color::Muted
                                    })
                                    .truncate(),
                            ),
                        )
                        .child(
                            IconButton::new("find-previous", IconName::ArrowUp)
                                .size(ButtonSize::Compact)
                                .tooltip_with_action("Previous match", &FindPrevious, cx)
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.step_match(Some(false), cx)),
                                ),
                        )
                        .child(
                            IconButton::new("find-next", IconName::ArrowDown)
                                .size(ButtonSize::Compact)
                                .tooltip_with_action("Next match", &FindNext, cx)
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.step_match(Some(true), cx)),
                                ),
                        )
                        .child(
                            IconButton::new("find-close", IconName::Close)
                                .size(ButtonSize::Compact)
                                .tooltip_with_key("Close", "Esc")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.close_find(window, cx);
                                })),
                        ),
                )
                .when(find.replacing, |this| {
                    this.child(
                        h_flex()
                            .gap_1()
                            .child(div().flex_1().min_w_0().child(find.replacement.clone()))
                            .child(
                                Button::new("replace-one", "Replace")
                                    .size(ButtonSize::Compact)
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.replace_match(false, cx)),
                                    ),
                            )
                            .child(
                                Button::new("replace-all", "Replace all")
                                    .size(ButtonSize::Compact)
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.replace_match(true, cx)),
                                    ),
                            ),
                    )
                })
                .into_any_element(),
        )
    }

    fn render_completion(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let completion = self
            .completion
            .as_ref()
            .filter(|completion| !completion.items.is_empty())?;
        let layout = self.layout.as_ref()?;
        let origin = layout.point(&self.buffer, completion.start)?;
        let count = completion.items.len();
        let below = origin.y + layout.line_height * self.ghost_rows() as f32;
        let height = rems_from_px(24. * count.min(10) as f32 + 40.).to_pixels(window.rem_size());
        let (corner, place) = if self.ghost.is_some()
            && below + height > window.viewport_size().height
            && origin.y > height
        {
            (Corner::BottomLeft, origin - point(px(8.), px(2.)))
        } else {
            (Corner::TopLeft, point(origin.x - px(8.), below + px(2.)))
        };
        let detail = completion
            .items
            .get(completion.selected)
            .and_then(|(ix, _)| {
                let item = &completion.all[*ix].0;
                item["detail"]
                    .as_str()
                    .map(|text| SharedString::from(text.to_string()))
            });
        Some(
            deferred(
                anchored()
                    .position(place)
                    .anchor(corner)
                    .snap_to_window_with_margin(px(8.))
                    .child(
                        v_flex()
                            .w(rems_from_px(400.))
                            .p_1()
                            .font_ui(cx)
                            .elevation_1(cx)
                            .occlude()
                            .child(
                                div()
                                    .relative()
                                    .w_full()
                                    .child(
                                        uniform_list(
                                            "completion",
                                            count,
                                            cx.processor(|this, range: Range<usize>, _, cx| {
                                                this.render_completion_rows(range, cx)
                                            }),
                                        )
                                        .track_scroll(completion.scroll.clone())
                                        .h(rems_from_px(24. * count.min(10) as f32)),
                                    )
                                    .child(ui::EdgeFade::new(
                                        &completion.scroll.0.borrow().base_handle,
                                    )),
                            )
                            .children(detail.map(|detail| {
                                div().px_2().pt_1().child(
                                    Label::new(detail)
                                        .size(LabelSize::XSmall)
                                        .color(Color::Muted)
                                        .mono()
                                        .truncate(),
                                )
                            })),
                    ),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }

    fn render_completion_rows(
        &self,
        range: Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(completion) = &self.completion else {
            return Vec::new();
        };
        let colors = cx.theme().colors;
        range
            .filter_map(|ix| {
                let (source, hits) = completion.items.get(ix)?;
                let item = &completion.all[*source].0;
                let label = item["label"].as_str()?.to_string();
                let hint = item["labelDetails"]["description"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                let (icon, color) = completion_icon(item["kind"].as_u64().unwrap_or(1));
                Some(
                    h_flex()
                        .id(("completion", ix))
                        .w_full()
                        .h(ui::fit(24., 21.))
                        .px_2()
                        .gap_2()
                        .rounded_sm()
                        .cursor_pointer()
                        .when(ix == completion.selected, |this| {
                            this.bg(colors.element_selected)
                        })
                        .hover(|style| style.bg(colors.element_hover))
                        .child(Icon::new(icon).size(IconSize::XSmall).color(color))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_mono(cx)
                                .text_size(LabelSize::Small.px())
                                .overflow_hidden()
                                .child(crate::palette::hits(&label, hits, colors.text_accent)),
                        )
                        .child(
                            Label::new(hint)
                                .size(LabelSize::XSmall)
                                .color(Color::Placeholder),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if let Some(completion) = &mut this.completion {
                                    completion.selected = ix;
                                }
                                this.accept_completion(cx);
                            }),
                        )
                        .into_any_element(),
                )
            })
            .collect()
    }

    fn render_popup(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let popup = self.popup.as_ref()?;
        let layout = self.layout.as_ref()?;
        let origin = layout.point(&self.buffer, popup.at)?;
        let bounds = popup.bounds.clone();
        let ai = settings::flag("ai", cx);
        let buttons = popup
            .problem
            .clone()
            .filter(|_| ai || !popup.fixes.is_empty())
            .map(|(text, line)| {
                let name = self
                    .path
                    .as_ref()
                    .and_then(|path| path.file_name())
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let ask = |id: &'static str,
                           label: &'static str,
                           icon: IconName,
                           send: bool,
                           cx: &mut Context<Self>| {
                    let text = if send {
                        format!("Fix this problem in {name}, line {line}:\n{text}")
                    } else {
                        format!("In {name}, line {line}:\n{text}\n\n")
                    };
                    Button::new(id, label)
                        .icon(icon)
                        .size(ButtonSize::Compact)
                        .style(ButtonStyle::Ghost)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.popup = None;
                            cx.emit(EditorEvent::AskAgent(text.clone(), send));
                            cx.notify();
                        }))
                };
                let fixes = popup
                    .fixes
                    .iter()
                    .enumerate()
                    .map(|(ix, (title, action, rpc))| {
                        let (action, rpc) = (action.clone(), rpc.clone());
                        Button::new(("popup-fix", ix), title.clone())
                            .icon(IconName::Lightbulb)
                            .size(ButtonSize::Compact)
                            .style(ButtonStyle::Ghost)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.popup = None;
                                cx.emit(EditorEvent::Fix(action.clone(), rpc.clone()));
                                cx.notify();
                            }))
                    });
                let fixes: Vec<_> = fixes.collect();
                v_flex()
                    .w_full()
                    .items_start()
                    .px_1p5()
                    .py_1()
                    .gap_0p5()
                    .border_t_1()
                    .border_color(cx.theme().colors.border_variant)
                    .children(fixes)
                    .when(ai, |this| {
                        this.child(
                            h_flex()
                                .gap_0p5()
                                .child(ask(
                                    "popup-agent",
                                    "Fix with agent",
                                    IconName::Sparkles,
                                    true,
                                    cx,
                                ))
                                .child(ask(
                                    "popup-chat",
                                    "Add to chat",
                                    IconName::MessageSquare,
                                    false,
                                    cx,
                                )),
                        )
                    })
            });
        let height = rems_from_px(280.).to_pixels(window.rem_size());
        let above = origin.y > height || origin.y > window.viewport_size().height - origin.y;
        let (corner, place) = if above {
            (Corner::BottomLeft, origin - point(px(8.), px(2.)))
        } else {
            (
                Corner::TopLeft,
                origin
                    + point(
                        px(-8.),
                        layout.line_height * self.ghost_rows() as f32 + px(2.),
                    ),
            )
        };
        Some(
            deferred(
                anchored()
                    .position(place)
                    .anchor(corner)
                    .snap_to_window_with_margin(px(8.))
                    .child(
                        v_flex()
                            .relative()
                            .max_w(rems_from_px(560.))
                            .font_ui(cx)
                            .elevation_1(cx)
                            .occlude()
                            .child(
                                canvas(move |own, _, _| bounds.set(own), |_, _, _, _| {})
                                    .absolute()
                                    .size_full(),
                            )
                            .child(ui::Faded::new(
                                "editor-popup",
                                div()
                                    .w_full()
                                    .max_h(rems_from_px(280.))
                                    .px_3()
                                    .py_2()
                                    .text_size(LabelSize::Small.px())
                                    .child(markdown::render(
                                        "popup".into(),
                                        &popup.segments,
                                        &mut crate::agent::prose::Weave::loose(window),
                                        cx,
                                    )),
                            ))
                            .children(buttons),
                    ),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }
}

fn completion_icon(kind: u64) -> (IconName, Color) {
    match kind {
        2..=4 => (IconName::Function, Color::Info),
        5 | 6 | 10 => (IconName::Braces, Color::Muted),
        7 | 8 | 13 | 22 | 25 => (IconName::Type, Color::Warning),
        9 | 17 | 19 => (IconName::Folder, Color::Muted),
        12 | 16 | 20 | 21 => (IconName::Hash, Color::Success),
        14 => (IconName::Key, Color::Accent),
        15 => (IconName::Code, Color::Accent),
        _ => (IconName::FileText, Color::Muted),
    }
}

pub fn severity_color(severity: u64) -> Color {
    match severity {
        1 => Color::Danger,
        2 => Color::Warning,
        3 => Color::Info,
        _ => Color::Muted,
    }
}

pub fn hunk_color(kind: HunkKind) -> Color {
    match kind {
        HunkKind::Added => Color::Success,
        HunkKind::Modified => Color::Info,
        HunkKind::Deleted => Color::Danger,
    }
}

macro_rules! handle {
    ($root:expr, $cx:expr, $($action:ident => |$this:ident, $window:ident, $inner:ident| $body:expr),* $(,)?) => {
        $root$(.on_action($cx.listener(|$this, _: &$action, $window, $inner| { let _ = &$window; $body; })))*
    };
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use Motion::*;
        self.vim_sync(cx);
        if let Some(form) = self
            .form
            .as_ref()
            .filter(|_| self.show_form)
            .map(|form| form.view.clone())
        {
            return div()
                .relative()
                .size_full()
                .key_context("EditorPane")
                .on_action(
                    cx.listener(|this, _: &Find, window, cx| this.open_find(false, window, cx)),
                )
                .on_action(
                    cx.listener(|this, _: &Replace, window, cx| this.open_find(true, window, cx)),
                )
                .on_action(cx.listener(|this, _: &FindNext, _, cx| this.step_match(Some(true), cx)))
                .on_action(
                    cx.listener(|this, _: &FindPrevious, _, cx| this.step_match(Some(false), cx)),
                )
                .on_action(cx.listener(|this, _: &Escape, window, cx| {
                    if !this.close_find(window, cx) {
                        cx.propagate()
                    }
                }))
                .child(form)
                .children(self.preview().and(self.render_find(cx)));
        }
        let colors = cx.theme().colors;
        let code = div()
            .id("editor-code")
            .key_context("Editor")
            .track_focus(&self.focus)
            .size_full()
            .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, window, cx| {
                let line = this
                    .layout
                    .as_ref()
                    .map_or(window.line_height(), |layout| layout.line_height);
                let delta = event.delta.pixel_delta(line * 3.);
                let delta = if event.modifiers.shift && delta.x == px(0.) {
                    point(delta.y, px(0.))
                } else {
                    delta
                };
                if event.delta.precise() || !settings::flag("smooth_scroll", cx) {
                    this.glide = None;
                    this.scroll -= delta;
                } else {
                    let (from, time) = this.glide.unwrap_or((this.scroll, Instant::now()));
                    let bottom = line * (this.buffer.row_count() - 1) as f32;
                    let target = point(
                        (from.x - delta.x).max(px(0.)),
                        (from.y - delta.y).clamp(px(0.), bottom),
                    );
                    this.glide = Some((target, time));
                }
                this.popup = None;
                cx.notify();
            }))
            .child(self.render_code(window, cx))
            .context_menu({
                let weak = cx.entity().downgrade();
                move |menu, window, cx| {
                    let mouse = window.mouse_position();
                    let Some(editor) = weak.upgrade() else {
                        return menu;
                    };
                    editor.update(cx, |this, cx| {
                        let at = this
                            .layout
                            .as_ref()
                            .map(|layout| layout.offset(&this.buffer, mouse));
                        if let Some(at) = at.filter(|at| {
                            !this
                                .buffer
                                .selections
                                .iter()
                                .any(|one| !one.range().is_empty() && one.range().contains(at))
                        }) {
                            this.select(vec![Selection::caret(at)], Reveal::Nearest, cx);
                        }
                        this.popup = None;
                    });
                    let editor = editor.read(cx);
                    let selected = editor.selected_text().is_some();
                    let word = selected || !editor.buffer.word_at(editor.head()).is_empty();
                    let can = |capability: &str| word && editor.offers(capability, cx);
                    let (definition, references, rename, fixes) = (
                        can("definitionProvider"),
                        can("referencesProvider"),
                        can("renameProvider"),
                        editor.offers("codeActionProvider", cx),
                    );
                    let conflicted = at_caret(&editor.buffer, &editor.conflicts).is_some();
                    let (writable, changed, formatters) = (
                        !editor.readonly,
                        editor.on_change(),
                        editor.formatters(cx).len(),
                    );
                    let line = editor.buffer.line_of(editor.head());
                    let folds = (0..editor.buffer.line_count().min(5000))
                        .any(|line| folds::foldable(&editor.buffer.rope, line));
                    let foldable =
                        folds::foldable(&editor.buffer.rope, line) || editor.is_folded(line);
                    let found = window
                        .root::<crate::workspace::Workspace>()
                        .flatten()
                        .and_then(|workspace| workspace.read(cx).active_actions(cx))
                        .filter(|found| !found.is_empty());
                    let mut menu = menu;
                    if definition {
                        menu = menu.action(
                            "Go to definition",
                            Some(IconName::ArrowUpRight),
                            Box::new(GoToDefinition),
                        );
                        menu = menu.action(
                            "Peek definition",
                            Some(IconName::Eye),
                            Box::new(PeekDefinition),
                        );
                    }
                    if references {
                        menu = menu.action(
                            "Find references",
                            Some(IconName::ListTree),
                            Box::new(FindReferences),
                        );
                    }
                    if rename && writable {
                        menu =
                            menu.action("Rename symbol", Some(IconName::Pencil), Box::new(Rename));
                    }
                    if fixes && writable {
                        menu = menu.action(
                            "Code actions",
                            Some(IconName::Lightbulb),
                            Box::new(CodeActions),
                        );
                    }
                    if definition || references || rename || fixes {
                        menu = menu.separator();
                    }
                    if writable && selected {
                        menu = menu.action("Cut", None, Box::new(Cut));
                    }
                    menu = menu.action(
                        if selected { "Copy" } else { "Copy line" },
                        Some(IconName::Copy),
                        Box::new(Copy),
                    );
                    if writable {
                        menu = menu.action("Paste", None, Box::new(Paste));
                    }
                    menu = menu.separator();
                    if settings::flag("ai", cx) {
                        menu = menu.action(
                            "Ask agent",
                            Some(IconName::Sparkles),
                            Box::new(crate::workspace::AskAgent),
                        );
                    }
                    if writable && formatters > 0 {
                        menu = menu.action("Format", Some(IconName::Wand), Box::new(Format));
                    }
                    if writable && formatters > 1 {
                        menu =
                            menu.action("Format with…", Some(IconName::Wand), Box::new(FormatWith));
                    }
                    if writable && conflicted {
                        menu = menu
                            .action("Keep current", None, Box::new(KeepCurrent))
                            .action("Keep incoming", None, Box::new(KeepIncoming))
                            .action("Keep both", None, Box::new(KeepBoth))
                            .separator();
                    }
                    if writable && changed {
                        menu = menu.action(
                            "Stage this change",
                            Some(IconName::Plus),
                            Box::new(StageChange),
                        );
                        menu = menu.action(
                            "Revert change",
                            Some(IconName::RotateCcw),
                            Box::new(RevertChange),
                        );
                    }
                    if folds {
                        menu = menu.submenu("Fold", Some(IconName::ListTree), move |menu, _, _| {
                            let menu = if foldable {
                                menu.action("Fold here", None, Box::new(Fold))
                                    .action("Unfold here", None, Box::new(Unfold))
                                    .separator()
                            } else {
                                menu
                            };
                            menu.action("Fold all", None, Box::new(FoldAll))
                                .action("Unfold all", None, Box::new(UnfoldAll))
                                .separator()
                                .action("Fold level 1", None, Box::new(FoldLevel1))
                                .action("Fold level 2", None, Box::new(FoldLevel2))
                                .action("Fold level 3", None, Box::new(FoldLevel3))
                        });
                    }
                    match found {
                        Some(found) => menu.submenu(
                            "This file",
                            Some(IconName::FileCode),
                            move |menu, _, _| crate::actions::add_to_menu(menu, &found),
                        ),
                        None => menu,
                    }
                }
            });
        let root = div()
            .key_context("EditorPane")
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(colors.editor);
        handle!(root, cx,
            MoveLeft => |this, _w, cx| this.motion(Left, false, cx),
            MoveRight => |this, _w, cx| this.motion(Right, false, cx),
            MoveUp => |this, _w, cx| this.motion(Up(1), false, cx),
            MoveDown => |this, _w, cx| this.motion(Down(1), false, cx),
            MoveWordLeft => |this, _w, cx| this.motion(WordLeft, false, cx),
            MoveWordRight => |this, _w, cx| if !this.accept_ghost(true, cx) { this.motion(WordRight, false, cx) },
            MoveHome => |this, _w, cx| this.motion(Home, false, cx),
            MoveEnd => |this, _w, cx| this.motion(End, false, cx),
            MoveStart => |this, _w, cx| this.motion(Start, false, cx),
            MoveFinish => |this, _w, cx| this.motion(Finish, false, cx),
            PageUp => |this, _w, cx| this.motion(Up(this.page()), false, cx),
            PageDown => |this, _w, cx| this.motion(Down(this.page()), false, cx),
            SelectLeft => |this, _w, cx| this.motion(Left, true, cx),
            SelectRight => |this, _w, cx| this.motion(Right, true, cx),
            SelectUp => |this, _w, cx| this.motion(Up(1), true, cx),
            SelectDown => |this, _w, cx| this.motion(Down(1), true, cx),
            SelectWordLeft => |this, _w, cx| this.motion(WordLeft, true, cx),
            SelectWordRight => |this, _w, cx| this.motion(WordRight, true, cx),
            SelectHome => |this, _w, cx| this.motion(Home, true, cx),
            SelectEnd => |this, _w, cx| this.motion(End, true, cx),
            SelectStart => |this, _w, cx| this.motion(Start, true, cx),
            SelectFinish => |this, _w, cx| this.motion(Finish, true, cx),
            SelectPageUp => |this, _w, cx| this.motion(Up(this.page()), true, cx),
            SelectPageDown => |this, _w, cx| this.motion(Down(this.page()), true, cx),
            SelectAll => |this, _w, cx| {
                this.buffer.selections = vec![Selection { anchor: 0, head: this.buffer.len() }];
                cx.notify()
            },
            SelectLine => |this, _w, cx| this.select_line(cx),
            SelectNext => |this, _w, cx| this.select_next(false, cx),
            SelectAllMatches => |this, _w, cx| this.select_next(true, cx),
            CursorAbove => |this, _w, cx| this.add_cursor(false, cx),
            CursorBelow => |this, _w, cx| this.add_cursor(true, cx),
            Backspace => |this, _w, cx| this.delete(Left, cx),
            Delete => |this, _w, cx| this.delete(Right, cx),
            DeleteWordLeft => |this, _w, cx| this.delete(WordLeft, cx),
            DeleteWordRight => |this, _w, cx| this.delete(WordRight, cx),
            DeleteLine => |this, _w, cx| this.delete_lines(cx),
            DeleteToLineEnd => |this, _w, cx| this.delete(End, cx),
            ExpandSelection => |this, _w, cx| this.grow(cx),
            ShrinkSelection => |this, _w, cx| this.shrink(cx),
            JoinLines => |this, _w, cx| this.join_lines(cx),
            ToggleCase => |this, _w, cx| this.recase(None, cx),
            UpperCase => |this, _w, cx| this.recase(Some(true), cx),
            LowerCase => |this, _w, cx| this.recase(Some(false), cx),
            CursorsAtLineEnds => |this, _w, cx| this.cursors_at_line_ends(cx),
            ScrollLineUp => |this, _w, cx| this.scroll_lines(-1., cx),
            ScrollLineDown => |this, _w, cx| this.scroll_lines(1., cx),
            ShowCallers => |this, _w, cx| this.show_calls(true, cx),
            ShowCalls => |this, _w, cx| this.show_calls(false, cx),
            GoToImplementation => |this, _w, cx| this.locate_kind("implementation", this.head(), false, cx),
            GoToTypeDefinition => |this, _w, cx| this.locate_kind("type definition", this.head(), false, cx),
            Newline => |this, _w, cx| this.newline(cx),
            NewlineBelow => |this, _w, cx| this.newline_beside(false, cx),
            NewlineAbove => |this, _w, cx| this.newline_beside(true, cx),
            Indent => |this, _w, cx| if this.readonly { cx.propagate() } else { this.indent(cx) },
            SuggestCode => |this, _w, cx| this.ask_ghost(true, cx),
            Outdent => |this, _w, cx| if this.readonly { cx.propagate() } else { this.outdent(cx) },
            MoveLineUp => |this, _w, cx| this.move_lines(false, cx),
            MoveLineDown => |this, _w, cx| this.move_lines(true, cx),
            DuplicateUp => |this, _w, cx| this.duplicate(false, cx),
            DuplicateDown => |this, _w, cx| this.duplicate(true, cx),
            ToggleComment => |this, _w, cx| this.toggle_comment(cx),
            Undo => |this, _w, cx| this.step_history(false, cx),
            Redo => |this, _w, cx| this.step_history(true, cx),
            Cut => |this, _w, cx| this.copy(true, cx),
            Copy => |this, _w, cx| this.copy(false, cx),
            Paste => |this, _w, cx| this.paste(cx),
            Escape => |this, window, cx| this.escape(window, cx),
            Find => |this, window, cx| this.open_find(false, window, cx),
            Replace => |this, window, cx| this.open_find(true, window, cx),
            FindNext => |this, _w, cx| this.step_match(Some(true), cx),
            FindPrevious => |this, _w, cx| this.step_match(Some(false), cx),
            Complete => |this, _w, cx| this.complete(None, cx),
            Hover => |this, _w, cx| this.hover(this.head(), Default::default(), cx),
            SignatureHelp => |this, _w, cx| this.signature(cx),
            GoToDefinition => |this, _w, cx| this.locate(false, this.head(), cx),
            PeekDefinition => |this, window, cx| this.peek("definition", window, cx),
            PeekReferences => |this, window, cx| this.peek("references", window, cx),
            FindReferences => |this, _w, cx| this.locate(true, this.head(), cx),
            Rename => |this, _w, cx| this.start_rename(cx),
            CodeActions => |this, _w, cx| this.code_actions(cx),
            Format => |this, _w, cx| this.format(false, cx),
            FormatWith => |_this, _w, cx| cx.emit(crate::editor::EditorEvent::Formatters),
            FormatSelection => |this, _w, cx| this.format_selection(cx),
            GoToBracket => |this, _w, cx| this.go_to_bracket(cx),
            NextChange => |this, _w, cx| this.step_change(true, cx),
            PreviousChange => |this, _w, cx| this.step_change(false, cx),
            RevertChange => |this, _w, cx| this.revert_change(cx),
            StageChange => |this, _w, cx| this.stage_change(cx),
            KeepCurrent => |this, _w, cx| this.keep(Keep::Current, cx),
            KeepIncoming => |this, _w, cx| this.keep(Keep::Incoming, cx),
            KeepBoth => |this, _w, cx| this.keep(Keep::Both, cx),
            NextConflict => |this, _w, cx| this.step_conflict(false, cx),
            PreviousConflict => |this, _w, cx| this.step_conflict(true, cx),
            NextProblem => |this, _w, cx| this.step_problem(true, cx),
            PreviousProblem => |this, _w, cx| this.step_problem(false, cx),
            Fold => |this, _w, cx| this.fold_here(false, cx),
            Unfold => |this, _w, cx| this.unfold_here(false, cx),
            ToggleFold => |this, _w, cx| {
                let line = this.buffer.line_of(this.head());
                if this.is_folded(line) { this.unfold_here(false, cx) } else { this.fold_here(false, cx) }
            },
            FoldRecursively => |this, _w, cx| this.fold_here(true, cx),
            UnfoldRecursively => |this, _w, cx| this.unfold_here(true, cx),
            FoldAll => |this, _w, cx| this.fold_all(cx),
            UnfoldAll => |this, _w, cx| this.unfold_all(cx),
            FoldLevel1 => |this, _w, cx| this.fold_level(1, cx),
            FoldLevel2 => |this, _w, cx| this.fold_level(2, cx),
            FoldLevel3 => |this, _w, cx| this.fold_level(3, cx),
            FoldLevel4 => |this, _w, cx| this.fold_level(4, cx),
            FoldLevel5 => |this, _w, cx| this.fold_level(5, cx),
            FoldLevel6 => |this, _w, cx| this.fold_level(6, cx),
            FoldLevel7 => |this, _w, cx| this.fold_level(7, cx),
        )
        .child(code)
        .children(self.render_blame())
        .children(self.render_lenses(cx))
        .children(self.render_popup(window, cx))
        .children(self.render_completion(window, cx))
        .children(self.render_find(cx))
        .children(self.render_vim(self.focus.is_focused(window), cx))
    }
}

pub fn caret_point(editor: &Entity<Editor>, cx: &App) -> gpui::Point<Pixels> {
    let editor = editor.read(cx);
    editor
        .layout
        .as_ref()
        .and_then(|layout| {
            Some(layout.point(&editor.buffer, editor.head())? + point(px(0.), layout.line_height))
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{Hint, weave};
    use super::{cover, expand};

    #[test]
    fn hints_move_the_text() {
        let hint = |text: &str, after_caret| Hint {
            at: 0,
            text: text.into(),
            after_caret,
            ghost: false,
        };
        let (kind, name) = (hint(": u8", true), hint("a: ", false));
        let hints = [(1, &kind), (3, &name)];
        let (shown, map) = weave("x (1)".into(), None, 5, &hints);
        assert_eq!(shown, "x: u8 (a: 1)");
        assert_eq!(map.unwrap(), [0, 1, 6, 10, 11, 12]);
    }

    #[test]
    fn covers_json() {
        let text = "  \"email\": \"a@b.c\", \"password\": \"añ1\", \"token\": \"abcdefghijklmnop\"";
        let (shown, map) = cover(text).unwrap();
        assert_eq!(
            shown,
            "  \"email\": \"a@b.c\", \"password\": \"•••\", \"token\": \"••••••••••••\""
        );
        let map = map.unwrap();
        assert_eq!((map.len(), map[text.len()]), (text.len() + 1, shown.len()));
        assert!(map.is_sorted() && map.iter().all(|at| shown.is_char_boundary(*at)));
        assert!(cover("\"token_type\": \"bearer\"").is_none());
    }

    #[test]
    fn tabs_expand_to_stops() {
        let (text, map) = expand("\ta\tñb");
        assert_eq!(text, "    a   ñb");
        assert_eq!(map.unwrap(), [0, 4, 5, 8, 8, 10, 11]);
        assert!(expand("plain").1.is_none());
    }
}
