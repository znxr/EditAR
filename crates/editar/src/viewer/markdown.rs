use std::{
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use gpui::{ClipboardItem, HighlightStyle, StyledText};
use ui::{Sideways, prelude::*};

use crate::{
    agent::prose::Weave,
    editor::syntax::{Kind, Lang, Syntax},
    viewer::{
        image_view::THUMB_HEIGHT,
        pictures::{self, Picture},
    },
};

const CHUNK: usize = 8;
const DEEPEST: usize = 12;
const NESTED: usize = 2000;
pub const BREAK: &str = "\u{2028}";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SpanKind {
    Bold,
    Italic,
    Code,
    Link,
    Strike,
}

pub struct Inline {
    pub text: SharedString,
    links: Vec<(Range<usize>, String)>,
    pub spans: Vec<(Range<usize>, SpanKind)>,
}

pub enum Block {
    Heading(usize, Inline),
    Paragraph(Inline),
    Item(usize, Mark, Inline),
    Table {
        header: Vec<Inline>,
        right: Vec<bool>,
        rows: Vec<Vec<Inline>>,
    },
    Image(SharedString, SharedString, Option<(f32, f32)>),
    Rule,
}

pub enum Mark {
    Dot,
    Number(SharedString),
    Task(bool),
    Blank,
}

fn cells(line: &str) -> Vec<String> {
    let line = &line.trim().replace(BREAK, "\n");
    let line = line.strip_prefix('|').unwrap_or(line);
    let line = line.strip_suffix('|').unwrap_or(line);
    let mut out = Vec::new();
    let mut current = String::new();
    let mut code = false;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' if chars.peek() == Some(&'|') => {
                current.push('|');
                chars.next();
            }
            '`' => {
                code = !code;
                current.push(ch);
            }
            '|' if !code => out.push(std::mem::take(&mut current).trim().to_string()),
            _ => current.push(ch),
        }
    }
    out.push(current.trim().to_string());
    out
}

fn separator(line: &str) -> Option<Vec<bool>> {
    let parts = cells(line);
    parts
        .iter()
        .all(|cell| {
            let cell = cell.trim();
            !cell.is_empty()
                && cell.contains('-')
                && cell.chars().all(|ch| matches!(ch, '-' | ':' | ' '))
        })
        .then(|| {
            parts
                .iter()
                .map(|cell| cell.trim().ends_with(':'))
                .collect()
        })
}

fn split_images(line: &str) -> (String, Vec<Block>) {
    let (mut text, mut found, mut rest) = (String::new(), Vec::new(), line);
    while let Some(start) = rest.find("![") {
        let inside = &rest[start + 2..];
        let picture = inside.split_once("](").and_then(|(label, after)| {
            let (place, after) = match after.strip_prefix('<') {
                Some(after) => after.split_once(">)")?,
                None => after.split_once(')')?,
            };
            let (place, title) = place.split_once(" \"").unwrap_or((place, ""));
            let size = title.trim_end_matches('"').split_once('x');
            let size = size.and_then(|(width, height)| {
                let size = (width.parse().ok()?, height.parse().ok()?);
                (size.0 > 0. && size.1 > 0.).then_some(size)
            });
            (!label.contains(['[', ']', '`'])).then_some((label, (place.trim(), size), after))
        });
        let Some((label, (place, size), after)) = picture.filter(|_| {
            (text.matches('`').count() + rest[..start].matches('`').count()).is_multiple_of(2)
        }) else {
            text.push_str(&rest[..start + 2]);
            rest = inside;
            continue;
        };
        text.push_str(&rest[..start]);
        found.push(Block::Image(
            place.to_string().into(),
            label.to_string().into(),
            size,
        ));
        rest = after;
    }
    text.push_str(rest);
    (text, found)
}

fn parse(source: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut indents: Vec<usize> = Vec::new();
    for chunk in source.split("\n\n") {
        let mut paragraph = (None, String::new());
        let split: Vec<_> = chunk.lines().map(split_images).collect();
        let lines: Vec<&str> = split.iter().map(|(text, _)| text.as_str()).collect();
        let mut ix = 0;
        while ix < lines.len() {
            let trimmed = lines[ix].trim();
            let indent = lines[ix].len() - lines[ix].trim_start().len();
            if trimmed.starts_with('|')
                && let Some(right) = lines.get(ix + 1).and_then(|next| separator(next))
            {
                flush(&mut paragraph, &mut blocks);
                let header: Vec<Inline> = cells(trimmed).iter().map(|cell| inline(cell)).collect();
                let width = header.len();
                let mut rows = Vec::new();
                ix += 2;
                while ix < lines.len() && lines[ix].trim().starts_with('|') {
                    let mut row: Vec<Inline> =
                        cells(lines[ix]).iter().map(|cell| inline(cell)).collect();
                    row.resize_with(width, || inline(""));
                    rows.push(row);
                    ix += 1;
                }
                let mut right = right;
                right.resize(width, false);
                blocks.push(Block::Table {
                    header,
                    right,
                    rows,
                });
                continue;
            }
            if rule(trimmed) {
                flush(&mut paragraph, &mut blocks);
                blocks.push(Block::Rule);
            } else if let Some((level, rest)) = heading(trimmed) {
                flush(&mut paragraph, &mut blocks);
                blocks.push(Block::Heading(level, inline(rest)));
            } else if let Some((mark, rest)) = item(trimmed) {
                flush(&mut paragraph, &mut blocks);
                while indents.last().is_some_and(|last| *last > indent) {
                    indents.pop();
                }
                if indents.last().is_none_or(|last| indent >= last + 2) {
                    indents.push(indent);
                }
                let text = joined(rest, &split, &mut ix);
                blocks.push(Block::Item(indents.len() - 1, mark, inline(&text)));
            } else if !trimmed.is_empty() {
                if paragraph.1.is_empty() {
                    if indent < 2 {
                        indents.clear();
                    }
                    paragraph.0 = indents.len().checked_sub(1);
                }
                paragraph.1.push_str(trimmed);
                paragraph.1.push(gap(lines[ix]));
            }
            if !split[ix].1.is_empty() {
                flush(&mut paragraph, &mut blocks);
                blocks.extend(split[ix].1.iter().map(|block| match block {
                    Block::Image(place, label, size) => {
                        Block::Image(place.clone(), label.clone(), *size)
                    }
                    _ => unreachable!(),
                }));
            }
            ix += 1;
        }
        flush(&mut paragraph, &mut blocks);
    }
    blocks
}

fn joined(first: &str, split: &[(String, Vec<Block>)], ix: &mut usize) -> String {
    let mut text = first.to_string();
    while split[*ix].1.is_empty()
        && let Some((next, images)) = split.get(*ix + 1)
    {
        let next = next.trim();

        if next.is_empty()
            || !images.is_empty()
            || next.starts_with('|')
            || rule(next)
            || heading(next).is_some()
            || item(next).is_some()
        {
            break;
        }
        text.push(gap(&split[*ix].0));
        text.push_str(next);
        *ix += 1;
    }
    text
}

fn gap(line: &str) -> char {
    if line.ends_with("  ") { '\n' } else { ' ' }
}

fn rule(line: &str) -> bool {
    line.len() >= 3
        && ["-", "*", "_"].iter().any(|mark| {
            line.replace([' ', '\t'], "").len() >= 3
                && line.split(mark).all(|rest| rest.trim().is_empty())
        })
}

fn item(line: &str) -> Option<(Mark, &str)> {
    let marks = ["- ", "* ", "+ "];
    let Some(rest) = marks.iter().find_map(|mark| line.strip_prefix(mark)) else {
        return numbered(line).map(|(number, rest)| (Mark::Number(number.into()), rest));
    };
    let rest = rest.trim_start();
    let task = |mark: &str| rest.strip_prefix(mark);
    Some(match (task("[ ] "), task("[x] ").or(task("[X] "))) {
        (Some(rest), _) => (Mark::Task(false), rest),
        (_, Some(rest)) => (Mark::Task(true), rest),
        _ => (Mark::Dot, rest),
    })
}

fn heading(line: &str) -> Option<(usize, &str)> {
    let hashes = line.chars().take_while(|ch| *ch == '#').count();
    (1..=6)
        .contains(&hashes)
        .then(|| line[hashes..].strip_prefix(' '))
        .flatten()
        .map(|rest| (hashes, rest.trim()))
        .filter(|(_, rest)| !rest.is_empty())
}

fn numbered(line: &str) -> Option<(String, &str)> {
    let (head, rest) = line.split_once(". ")?;
    (!head.is_empty() && head.len() <= 2 && head.chars().all(|ch| ch.is_ascii_digit()))
        .then(|| (format!("{head}."), rest))
}

fn flush((hanging, text): &mut (Option<usize>, String), blocks: &mut Vec<Block>) {
    let found = inline(text.trim_end());
    if !text.is_empty() {
        blocks.push(match hanging.take() {
            Some(depth) => Block::Item(depth, Mark::Blank, found),
            None => Block::Paragraph(found),
        });
    }
    text.clear();
}

fn link(rest: &str) -> Option<(&str, &str, usize)> {
    if rest.starts_with("https://") || rest.starts_with("http://") {
        let end = rest.find(|ch: char| ch.is_whitespace() || "<>\"`|".contains(ch));
        let mut url = &rest[..end.unwrap_or(rest.len())];
        while let Some(last) = url.chars().last().filter(|last| {
            ".,:;!?'*_]".contains(*last)
                || *last == ')' && url.matches(')').count() > url.matches('(').count()
        }) {
            url = &url[..url.len() - last.len_utf8()];
        }
        return (url.len() > "https://".len()).then_some((url, url, url.len()));
    }
    let (label, after) = rest.strip_prefix('[')?.split_once("](")?;
    let (url, _) = after.split_once(')')?;
    let size = label.len() + url.len() + 4;
    let plain = !label.is_empty() && !label.contains(['[', ']']);
    let web = url.starts_with("https://") || url.starts_with("http://");
    (plain && web && !url.contains(char::is_whitespace)).then_some((label, url, size))
}

fn absorb(text: &mut String, spans: &mut Vec<(Range<usize>, SpanKind)>, inner: &Inline) {
    let at = text.len();
    let moved = inner.spans.iter();
    spans.extend(moved.map(|(range, kind)| (range.start + at..range.end + at, *kind)));
    text.push_str(&inner.text);
}

fn inline(source: &str) -> Inline {
    let mut links = Vec::new();
    let mut text = String::with_capacity(source.len());
    let mut spans = Vec::new();
    let mut bold: Option<usize> = None;
    let mut code: Option<usize> = None;
    let mut strike: Option<usize> = None;
    let mut rest = source;
    while let Some(ch) = rest.chars().next() {
        if code.is_none()
            && ch == '\\'
            && rest[1..].starts_with(|next: char| next.is_ascii_punctuation())
        {
            text.push_str(&rest[1..2]);
            rest = &rest[2..];
            continue;
        }
        if code.is_none()
            && let Some((label, url, size)) = link(rest)
        {
            let start = text.len();
            if label == url {
                text.push_str(label);
            } else {
                absorb(&mut text, &mut spans, &inline(label));
            }
            let kind = match label.starts_with('@') {
                true => SpanKind::Bold,
                false => SpanKind::Link,
            };
            spans.push((start..text.len(), kind));
            links.push((start..text.len(), url.to_string()));
            rest = &rest[size..];
            continue;
        }
        if code.is_none()
            && ch == '<'
            && link(&rest[1..]).is_some_and(|(.., size)| rest[1 + size..].starts_with('>'))
        {
            let end = rest.find('>').unwrap_or_default();
            rest = &rest[1..];
            let url = rest[..end - 1].to_string();
            links.push((text.len()..text.len() + url.len(), url.clone()));
            spans.push((text.len()..text.len() + url.len(), SpanKind::Link));
            text.push_str(&url);
            rest = &rest[end..];
            continue;
        }
        if code.is_none()
            && rest.starts_with("~~")
            && (strike.is_some() || rest[2..].contains("~~"))
        {
            match strike.take() {
                Some(start) => spans.push((start..text.len(), SpanKind::Strike)),
                None => strike = Some(text.len()),
            }
            rest = &rest[2..];
            continue;
        }
        let under = rest.starts_with("__")
            && if bold.is_some() {
                !rest[2..].starts_with(char::is_alphanumeric)
            } else {
                !text.ends_with(char::is_alphanumeric) && rest[2..].contains("__")
            };
        if code.is_none() && (rest.starts_with("**") || under) {
            match bold.take() {
                Some(start) => spans.push((start..text.len(), SpanKind::Bold)),
                None => bold = Some(text.len()),
            }
            rest = &rest[2..];
            continue;
        }
        let around =
            |mark: char| text.ends_with(|last: char| last.is_alphanumeric() || last == mark);
        if code.is_none()
            && (ch == '_' || ch == '*')
            && !around(ch)
            && rest[1..].starts_with(|next: char| !next.is_whitespace() && next != ch)
        {
            let inside = &rest[1..];
            let end = inside.match_indices(ch).map(|(at, _)| at).find(|at| {
                !inside[..*at].ends_with(|last: char| last.is_whitespace() || last == ch)
                    && !inside[at + 1..]
                        .starts_with(|next: char| next.is_alphanumeric() || next == ch)
            });
            if let Some(end) = end.filter(|end| {
                *end < NESTED && inside[..*end].matches('`').count().is_multiple_of(2)
            }) {
                let (start, inner) = (text.len(), inline(&inside[..end]));
                absorb(&mut text, &mut spans, &inner);
                spans.push((start..text.len(), SpanKind::Italic));
                let moved = inner.links.into_iter();
                links.extend(
                    moved.map(|(range, url)| (range.start + start..range.end + start, url)),
                );
                rest = &inside[end + 1..];
                continue;
            }
        }
        if ch == '`' {
            match code.take() {
                Some(start) => spans.push((start..text.len(), SpanKind::Code)),
                None => code = Some(text.len()),
            }
            rest = &rest[1..];
            continue;
        }
        text.push(ch);
        rest = &rest[ch.len_utf8()..];
    }
    spans.retain(|(range, _)| !range.is_empty());
    spans.sort_by_key(|(range, _)| range.start);
    Inline {
        links,
        text: text.into(),
        spans,
    }
}

fn styled(inline: &Inline, line: f32, weave: &mut Weave, cx: &App) -> Div {
    let colors = cx.theme().colors;
    let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    let mut cursor = 0;
    for (range, kind) in &inline.spans {
        let style = match kind {
            SpanKind::Bold => HighlightStyle {
                font_weight: Some(FontWeight::SEMIBOLD),
                color: Some(colors.text),
                ..Default::default()
            },
            SpanKind::Italic => HighlightStyle {
                font_style: Some(gpui::FontStyle::Italic),
                ..Default::default()
            },
            SpanKind::Link => HighlightStyle {
                color: Some(colors.text_accent),
                underline: Some(gpui::UnderlineStyle {
                    thickness: px(1.),
                    ..Default::default()
                }),
                ..Default::default()
            },
            SpanKind::Code => HighlightStyle {
                background_color: Some(colors.code_block),
                color: Some(colors.text_accent),
                ..Default::default()
            },
            SpanKind::Strike => HighlightStyle {
                color: Some(colors.text_muted),
                strikethrough: Some(gpui::StrikethroughStyle {
                    thickness: px(1.),
                    ..Default::default()
                }),
                ..Default::default()
            },
        };
        if range.start < cursor {
            highlights = gpui::combine_highlights(highlights, [(range.clone(), style)]).collect();
        } else {
            highlights.push((range.clone(), style));
        }
        cursor = cursor.max(range.end);
    }
    let (page, key) = (weave.page.clone(), (weave.entry, weave.next));
    let links = inline.links.clone();
    let text = weave.text(inline.text.as_ref(), highlights, line, false, cx);
    if links.is_empty() {
        return text;
    }
    text.child(
        div()
            .id(("links", (key.0 << 20) + key.1))
            .absolute()
            .size_full()
            .on_click(move |event, _, cx| {
                let at = event.position();
                let still = !matches!(event, gpui::ClickEvent::Mouse(click) if {
                    let from = click.down.position;
                    f32::from((from.x - at.x).abs() + (from.y - at.y).abs()) > 4.
                });
                let Some(((_, ix), true)) = page.spot(at).filter(|_| still) else {
                    return;
                };
                if let Some((_, url)) = links.iter().find(|(range, _)| range.contains(&ix)) {
                    crate::os::browse(url, cx);
                }
            }),
    )
}

fn render_blocks(id: &str, blocks: &[Block], quiet: bool, weave: &mut Weave, cx: &App) -> Div {
    let colors = cx.theme().colors;
    v_flex()
        .w_full()
        .gap_2()
        .text_color(if quiet {
            colors.text_muted
        } else {
            colors.text
        })
        .children(blocks.iter().enumerate().map(|(ix, block)| {
            match block {
                Block::Heading(level, inline) => {
                    let (size, line) = [(18., 26.), (16., 24.), (14.5, 22.)]
                        .get(level - 1)
                        .copied()
                        .unwrap_or((13.5, 20.));
                    div()
                        .w_full()
                        .pt_1()
                        .text_size(rems_from_px(size))
                        .line_height(rems_from_px(line))
                        .font_weight(FontWeight::SEMIBOLD)
                        .when(*level < 3, |this| {
                            this.pb_1().border_b_1().border_color(colors.border_variant)
                        })
                        .child(styled(inline, line, weave, cx))
                        .into_any_element()
                }
                Block::Paragraph(inline) => div()
                    .w_full()
                    .line_height(rems_from_px(20.))
                    .child(styled(inline, 20., weave, cx))
                    .into_any_element(),
                Block::Rule => div()
                    .w_full()
                    .h(px(1.))
                    .my_1()
                    .bg(colors.border)
                    .into_any_element(),
                Block::Item(depth, mark, inline) => {
                    let sign = match mark {
                        Mark::Dot if depth % 2 == 1 => div()
                            .mt(px(8.))
                            .size(rems_from_px(5.))
                            .rounded_full()
                            .border_1()
                            .border_color(colors.text_muted),
                        Mark::Dot => div()
                            .mt(px(8.))
                            .size(rems_from_px(4.))
                            .rounded_full()
                            .bg(colors.text_muted),
                        Mark::Number(number) => div()
                            .min_w(px(16.))
                            .line_height(rems_from_px(20.))
                            .text_color(colors.text_muted)
                            .child(number.clone()),
                        Mark::Task(done) => div()
                            .mt(px(3.))
                            .size(rems_from_px(14.))
                            .rounded_sm()
                            .border_1()
                            .border_color(if *done { colors.accent } else { colors.border })
                            .when(*done, |this| {
                                this.bg(colors.accent).child(
                                    Icon::new(IconName::Check)
                                        .size(IconSize::XSmall)
                                        .color(Color::OnAccent),
                                )
                            }),
                        Mark::Blank => div().w(rems_from_px(4.)),
                    };
                    h_flex()
                        .w_full()
                        .items_start()
                        .gap_2()
                        .pl(rems_from_px(4. + 18. * (*depth).min(8) as f32))
                        .child(sign.flex_none())
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .line_height(rems_from_px(20.))
                                .child(styled(inline, 20., weave, cx)),
                        )
                        .into_any_element()
                }
                Block::Table {
                    header,
                    right,
                    rows,
                } => render_table(format!("{id}-table-{ix}"), header, right, rows, weave, cx),
                Block::Image(place, label, size) => {
                    let id = format!("{id}-image-{ix}").into();
                    render_image(id, place, label, *size, weave, cx)
                }
            }
        }))
}

fn render_image(
    id: SharedString,
    place: &SharedString,
    label: &SharedString,
    size: Option<(f32, f32)>,
    weave: &Weave,
    cx: &App,
) -> AnyElement {
    if !place.contains("://") || place.starts_with("file://") {
        let path = if place.starts_with("file://") {
            crate::language::lsp::from_uri(place)
        } else {
            None
        };
        let path = path.unwrap_or_else(|| weave.root.join(place.replace("%20", " ")));
        if path.is_file() {
            return crate::viewer::image_view::thumbnail(id, path, cx);
        }
    }
    let url = place.clone();
    let web = url.starts_with("https://");
    let picture = if web {
        pictures::find(&url, pictures::trusted(&url), cx)
    } else {
        Picture::Missing
    };
    if let Picture::Ready(path) = picture {
        return div()
            .w_full()
            .when_some(size, |this, (width, _)| this.max_w(px(width + 2.)))
            .child(crate::viewer::image_view::thumbnail(id, path, cx))
            .into_any_element();
    }
    let text = match picture {
        Picture::Loading => "Loading the image…".into(),
        Picture::Unasked => {
            let host = url.split('/').nth(2).unwrap_or_default();
            format!("Show the image from {host}").into()
        }
        _ if label.is_empty() => place.clone(),
        _ => label.clone(),
    };
    let asked = matches!(picture, Picture::Unasked);
    let tall = size.filter(|_| matches!(picture, Picture::Loading));
    h_flex()
        .id(id)
        .w_full()
        .gap_1p5()
        .px_2()
        .h(rems_from_px(26.))
        .when_some(tall, |this, (width, height)| {
            this.max_w(px(width + 2.)).h(px(height.min(THUMB_HEIGHT)))
        })
        .rounded_md()
        .bg(cx.theme().colors.element)
        .child(
            Icon::new(IconName::Eye)
                .size(IconSize::Small)
                .color(Color::Muted),
        )
        .child(
            div().flex_1().min_w_0().child(
                Label::new(text)
                    .size(LabelSize::Small)
                    .color(Color::Muted)
                    .truncate(),
            ),
        )
        .when(url.starts_with("http"), |this| {
            this.cursor_pointer().on_click(move |_, _, cx| {
                if asked {
                    pictures::find(&url, true, cx);
                    cx.refresh_windows();
                } else {
                    crate::os::browse(&url, cx)
                }
            })
        })
        .into_any_element()
}

fn render_table(
    id: String,
    header: &[Inline],
    right: &[bool],
    rows: &[Vec<Inline>],
    weave: &mut Weave,
    cx: &App,
) -> AnyElement {
    let colors = cx.theme().colors;
    let widths: Vec<f32> = (0..header.len())
        .map(|column| {
            let longest = std::iter::once(&header[column])
                .chain(rows.iter().filter_map(|row| row.get(column)))
                .flat_map(|cell| cell.text.lines().map(|line| line.chars().count()))
                .max()
                .unwrap_or(0);
            (longest as f32 * 7.6 + 32.).clamp(56., 360.)
        })
        .collect();
    let mut cell = |inline: &Inline, column: usize, head: bool| {
        div()
            .flex_none()
            .w(px(widths[column]))
            .px_2()
            .py_1()
            .overflow_hidden()
            .when(right.get(column).copied().unwrap_or(false), |this| {
                this.flex().justify_end()
            })
            .when(head, |this| {
                this.font_weight(FontWeight::SEMIBOLD)
                    .text_color(colors.text_muted)
            })
            .when(column > 0, |this| {
                this.border_l_1().border_color(colors.border_variant)
            })
            .child(styled(inline, 19., weave, cx))
    };
    let table = v_flex()
        .w(px(widths.iter().sum::<f32>() + 2.))
        .overflow_hidden()
        .rounded_md()
        .border_1()
        .border_color(colors.border_variant)
        .text_size(rems_from_px(12.5))
        .child(
            h_flex()
                .bg(colors.element)
                .border_b_1()
                .border_color(colors.border_variant)
                .children(
                    header
                        .iter()
                        .enumerate()
                        .map(|(ix, inline)| cell(inline, ix, true))
                        .collect::<Vec<_>>(),
                ),
        )
        .children(
            rows.iter()
                .enumerate()
                .map(|(row_ix, row)| {
                    h_flex()
                        .when(row_ix % 2 == 1, |this| {
                            this.bg(colors.element.opacity(0.35))
                        })
                        .when(row_ix + 1 < rows.len(), |this| {
                            this.border_b_1()
                                .border_color(colors.border_variant.opacity(0.6))
                        })
                        .children(
                            row.iter()
                                .enumerate()
                                .map(|(ix, inline)| cell(inline, ix, false))
                                .collect::<Vec<_>>(),
                        )
                })
                .collect::<Vec<_>>(),
        );
    Sideways::new(id, table).into_any_element()
}

#[derive(Clone)]
enum Wrap {
    Quote(Option<Color>),
    Fold(Arc<AtomicBool>),
}

pub struct Segment {
    wraps: Vec<Wrap>,
    gap: Option<usize>,
    body: Body,
}

enum Body {
    Text(Vec<Block>),
    Code(SharedString, Vec<(Range<usize>, Kind)>),
    Note(IconName, &'static str, Color),
    Fold(SharedString, Arc<AtomicBool>),
}

impl Segment {
    fn hidden(&self) -> bool {
        self.wraps
            .iter()
            .any(|wrap| matches!(wrap, Wrap::Fold(open) if !open.load(Ordering::Relaxed)))
    }
}

fn alert(line: &str) -> Option<(IconName, &'static str, Color)> {
    Some(match line.trim().to_ascii_uppercase().as_str() {
        "[!NOTE]" => (IconName::Info, "Note", Color::Info),
        "[!TIP]" => (IconName::Lightbulb, "Tip", Color::Success),
        "[!IMPORTANT]" => (IconName::MessageSquare, "Important", Color::Accent),
        "[!WARNING]" => (IconName::AlertTriangle, "Warning", Color::Warning),
        "[!CAUTION]" => (IconName::AlertCircle, "Caution", Color::Danger),
        _ => return None,
    })
}

fn quoted(line: &str) -> Option<&str> {
    let rest = line.trim_start().strip_prefix('>')?;
    Some(rest.strip_prefix(' ').unwrap_or(rest))
}

pub fn fence(line: &str) -> Option<usize> {
    let line = line.trim_start();
    let marks = line.len() - line.trim_start_matches('`').len();
    (marks >= 3 && !line[marks..].contains('`')).then_some(marks)
}

pub fn closes(line: &str, marks: usize) -> bool {
    fence(line).is_some_and(|found| found >= marks) && line.trim().trim_matches('`').is_empty()
}

#[derive(Default)]
struct Reader {
    out: Vec<Segment>,
    wraps: Vec<Wrap>,
    kept: usize,
}

impl Reader {
    fn push(&mut self, body: Body) {
        let gap = (!self.out.is_empty()).then_some(self.kept);
        self.kept = self.wraps.len();
        self.out.push(Segment {
            wraps: self.wraps.clone(),
            gap,
            body,
        });
    }

    fn flush(&mut self, text: &mut String) {
        if !text.trim().is_empty() {
            self.push(Body::Text(parse(text)));
        }
        text.clear();
    }

    fn leave(&mut self, to: usize) {
        self.wraps.truncate(to);
        self.kept = self.kept.min(to);
    }

    fn close(&mut self, base: usize, fold: bool) {
        let mut inside = self.wraps[base..].iter();
        if let Some(at) = inside.rposition(|wrap| matches!(wrap, Wrap::Fold(_)) == fold) {
            self.leave(base + at);
        }
    }

    fn read(&mut self, source: &str) {
        let base = self.wraps.len();
        let mut text = String::new();
        let mut lines = source.lines().peekable();
        while let Some(line) = lines.next() {
            let trimmed = line.trim_start();
            let tag = trimmed.trim_end().to_ascii_lowercase();
            let room = self.wraps.len() < DEEPEST;
            if let Some(marks) = fence(trimmed) {
                self.flush(&mut text);
                let indent = line.len() - trimmed.len();
                let code: Vec<_> = lines
                    .by_ref()
                    .take_while(|line| !closes(line, marks))
                    .map(|line| {
                        let blank = line.len() - line.trim_start().len();
                        &line[blank.min(indent)..]
                    })
                    .collect();
                let info = &trimmed[marks..];
                if info.starts_with("suggestion") {
                    self.push(Body::Note(
                        IconName::Pencil,
                        "Suggested change",
                        Color::Success,
                    ));
                }
                let (code, runs) = colored(&code.join("\n"), info);
                self.push(Body::Code(code, runs));
            } else if let Some(first) = quoted(line).filter(|_| room) {
                self.flush(&mut text);
                let mut inside = vec![first];
                while let Some(next) = lines.peek() {
                    let last = inside.last().copied().unwrap_or_default();
                    let lazy = !last.trim().is_empty()
                        && !next.trim().is_empty()
                        && !next.trim_start().starts_with(['<', '|', '#', '`'])
                        && item(next.trim_start()).is_none()
                        && inside.iter().all(|line| fence(line).is_none());
                    let Some(next) = quoted(next).or(lazy.then_some(*next)) else {
                        break;
                    };
                    inside.push(next);
                    lines.next();
                }
                let note = alert(first);
                self.wraps.push(Wrap::Quote(note.map(|(.., color)| color)));
                if let Some((icon, title, color)) = note {
                    self.push(Body::Note(icon, title, color));
                }
                self.read(&inside[note.is_some() as usize..].join("\n"));
                self.close(base, false);
            } else if room && (tag == "<details>" || tag.starts_with("<details ")) {
                self.flush(&mut text);
                while lines.next_if(|line| line.trim().is_empty()).is_some() {}
                let mut title = String::new();
                while let Some(line) = lines
                    .next_if(|line| !title.is_empty() || line.trim_start().starts_with("<summary"))
                {
                    title.push_str(line.trim());
                    title.push(' ');
                    if line.contains("</summary>") {
                        break;
                    }
                }
                let title = title.replace("</summary>", "");
                let title = title.split_once('>').map_or("Details", |(_, title)| title);
                let open = Arc::new(AtomicBool::new(tag.contains(" open")));
                self.push(Body::Fold(inline(title.trim()).text, open.clone()));
                self.wraps.push(Wrap::Fold(open));
            } else if room && tag == "<blockquote>" {
                self.flush(&mut text);
                self.wraps.push(Wrap::Quote(None));
            } else if tag == "</details>" || tag == "</blockquote>" {
                self.flush(&mut text);
                self.close(base, tag == "</details>");
            } else {
                text.push_str(line);
                text.push('\n');
            }
        }
        self.flush(&mut text);
        self.leave(base);
    }
}

pub fn segments(source: &str) -> Vec<Segment> {
    let mut reader = Reader::default();
    reader.read(source);
    reader.out
}

pub fn chunked(segments: Vec<Segment>) -> Vec<Segment> {
    let mut out = Vec::new();
    for mut segment in segments {
        let Body::Text(blocks) = segment.body else {
            out.push(segment);
            continue;
        };
        let mut blocks = blocks.into_iter().peekable();
        while blocks.peek().is_some() {
            out.push(Segment {
                wraps: segment.wraps.clone(),
                gap: segment.gap.replace(segment.wraps.len()),
                body: Body::Text(blocks.by_ref().take(CHUNK).collect()),
            });
        }
    }
    out
}

pub fn code_segment(code: &str, info: &str) -> Segment {
    let (text, runs) = colored(code, info);
    Segment {
        wraps: Vec::new(),
        gap: Some(0),
        body: Body::Code(text, runs),
    }
}

pub fn colored(code: &str, info: &str) -> (SharedString, Vec<(Range<usize>, Kind)>) {
    let info = info
        .split([' ', ':', ','])
        .next()
        .unwrap_or_default()
        .to_lowercase();
    let lang = Lang::all()
        .find(|lang| lang.id == info)
        .unwrap_or_else(|| Lang::for_path(format!("a.{info}").as_ref()));
    let wrapped = lang.id == "php" && !code.contains("<?");
    let prefix = if wrapped { "<?php " } else { "" };
    let rope = ropey::Rope::from_str(&format!("{prefix}{code}"));
    let kinds = Syntax::parse(&rope, lang, None).highlight(&rope, prefix.len()..rope.len_bytes());
    (code.to_string().into(), runs(&kinds))
}

pub fn runs(kinds: &[Kind]) -> Vec<(Range<usize>, Kind)> {
    let mut at = 0;
    kinds
        .chunk_by(|a, b| a == b)
        .map(|chunk| {
            at += chunk.len();
            (at - chunk.len()..at, chunk[0])
        })
        .collect()
}

pub fn highlighted(text: SharedString, runs: &[(u32, Kind)], cx: &App) -> StyledText {
    let syntax = cx.theme().syntax;
    let mut from = 0;
    StyledText::new(text).with_highlights(runs.iter().map(|(end, kind)| {
        let start = std::mem::replace(&mut from, *end as usize);
        (start..from, kind.color(&syntax).into())
    }))
}

pub fn pieces(segments: &[Segment]) -> Vec<(SharedString, &'static str)> {
    let mut out: Vec<(SharedString, &'static str)> = Vec::new();
    let mut item = false;
    for segment in segments {
        let Body::Text(blocks) = &segment.body else {
            if let Body::Code(code, _) = &segment.body {
                out.push((code.clone(), "\n\n"));
            }
            continue;
        };
        for block in blocks {
            let listed = matches!(block, Block::Item(..));
            let gap = if listed && item { "\n" } else { "\n\n" };
            item = listed;
            match block {
                Block::Heading(_, text) | Block::Paragraph(text) | Block::Item(.., text) => {
                    out.push((text.text.clone(), gap))
                }
                Block::Table { header, rows, .. } => {
                    for (line, row) in std::iter::once(header).chain(rows).enumerate() {
                        out.extend(row.iter().enumerate().map(|(column, cell)| {
                            (
                                cell.text.clone(),
                                if column > 0 {
                                    "\t"
                                } else if line > 0 {
                                    "\n"
                                } else {
                                    gap
                                },
                            )
                        }));
                    }
                }
                Block::Image(..) | Block::Rule => {}
            }
        }
    }
    out
}

pub fn render(id: SharedString, segments: &[Segment], weave: &mut Weave, cx: &App) -> Div {
    let colors = cx.theme().colors;
    let shown = segments.iter().enumerate().filter_map(|(ix, segment)| {
        if segment.hidden() {
            weave.next += pieces(std::slice::from_ref(segment)).len();
            return None;
        }
        let quiet = segment
            .wraps
            .iter()
            .any(|wrap| matches!(wrap, Wrap::Quote(None)));
        let body = match &segment.body {
            Body::Text(blocks) => {
                render_blocks(&format!("{id}-{ix}"), blocks, quiet, weave, cx).into_any_element()
            }
            Body::Code(code, runs) => {
                let syntax = cx.theme().syntax;
                let marks = runs
                    .iter()
                    .map(|(range, kind)| (range.clone(), kind.color(&syntax).into()))
                    .collect();
                code_box(
                    format!("{id}-code-{ix}").into(),
                    code.to_string(),
                    weave.text(code.as_ref(), marks, 18., true, cx),
                    cx,
                )
            }
            Body::Note(icon, title, color) => h_flex()
                .gap_1p5()
                .child(Icon::new(*icon).size(IconSize::Small).color(*color))
                .child(
                    Label::new(*title)
                        .size(LabelSize::Small)
                        .color(*color)
                        .semibold(),
                )
                .into_any_element(),
            Body::Fold(title, open) => {
                let flag = open.clone();
                let icon = match open.load(Ordering::Relaxed) {
                    true => IconName::ChevronDown,
                    false => IconName::ChevronRight,
                };
                h_flex()
                    .id(SharedString::from(format!("{id}-fold-{ix}")))
                    .w_full()
                    .gap_1()
                    .py(px(2.))
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|style| style.bg(colors.element_hover))
                    .child(Icon::new(icon).size(IconSize::Small).color(Color::Muted))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Label::new(title.clone()).semibold().truncate()),
                    )
                    .on_click(move |_, window, _| {
                        flag.fetch_xor(true, Ordering::Relaxed);
                        window.refresh()
                    })
                    .into_any_element()
            }
        };
        let gap = |this: Div, depth| this.when(segment.gap == Some(depth), |this| this.pt_2());
        let around = |body: AnyElement| div().w_full().min_w_0().child(body);
        let mut body = around(body);
        for (depth, wrap) in segment.wraps.iter().enumerate().rev() {
            let inside = gap(body, depth + 1);
            let inside = match wrap {
                Wrap::Quote(color) => inside
                    .pl_3()
                    .border_l_2()
                    .border_color(color.map_or(colors.border, |color| color.hsla(cx))),
                Wrap::Fold(_) => inside.pl_4(),
            };
            body = around(inside.into_any_element());
        }
        Some(gap(body, 0))
    });
    let shown: Vec<_> = shown.collect();
    v_flex().w_full().min_w_0().children(shown)
}

pub fn code_box(
    group: SharedString,
    copied: String,
    body: impl IntoElement,
    cx: &App,
) -> AnyElement {
    let colors = cx.theme().colors;
    div()
        .relative()
        .group(group.clone())
        .w_full()
        .rounded_md()
        .border_1()
        .border_color(colors.border_variant)
        .bg(colors.code_block)
        .child(
            div()
                .w_full()
                .px_3()
                .py_2()
                .font_mono(cx)
                .text_size(rems_from_px(12.))
                .line_height(rems_from_px(18.))
                .whitespace_nowrap()
                .child(Sideways::new(group.clone(), body)),
        )
        .child(
            div()
                .absolute()
                .top_1()
                .right_1()
                .invisible()
                .group_hover(group, |style| style.visible())
                .child(
                    IconButton::new("copy-code", IconName::Copy)
                        .size(ButtonSize::Compact)
                        .style(ButtonStyle::Subtle)
                        .tooltip("Copy")
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))
                        }),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_items_go_on_in_the_next_line() {
        let blocks = parse("- one\n  two\n- three\n1. four\nfive\n\nsix");
        let texts: Vec<_> = blocks
            .iter()
            .map(|block| match block {
                Block::Item(.., inline) | Block::Paragraph(inline) => inline.text.to_string(),
                _ => String::new(),
            })
            .collect();
        assert_eq!(texts, ["one two", "three", "four five", "six"]);
    }

    #[test]
    fn longer_fences_hold_shorter_ones() {
        let found = segments("````md\n```rust\nx\n```\n````\nend");
        assert!(
            matches!(&found[0].body, Body::Code(code, _) if code.as_ref() == "```rust\nx\n```")
        );
        assert_eq!(found.len(), 2);
    }

    #[test]
    fn long_texts_are_drawn_in_parts() {
        let parts = chunked(segments(&"- a\n".repeat(CHUNK * 2 + 1)));
        let sizes: Vec<_> = parts
            .iter()
            .map(|part| match &part.body {
                Body::Text(blocks) => blocks.len(),
                _ => 0,
            })
            .collect();
        assert_eq!(sizes, [CHUNK, CHUNK, 1]);
    }

    #[test]
    fn quotes_and_folds_wrap_what_they_hold() {
        let source = "> [!NOTE]\n> hi\n>> deep\n\n<details>\n<summary>**More**</summary>\n\ntext\n\n> in\n\n</details>\nend";
        let found = segments(source);
        let shape: Vec<_> = found
            .iter()
            .map(|one| (one.wraps.len(), one.gap, one.hidden()))
            .collect();
        assert_eq!(
            shape,
            [
                (1, None, false),
                (1, Some(1), false),
                (2, Some(1), false),
                (0, Some(0), false),
                (1, Some(0), true),
                (2, Some(1), true),
                (0, Some(0), false),
            ]
        );
        let Body::Fold(title, open) = &found[3].body else {
            panic!("expected a fold")
        };
        open.store(true, Ordering::Relaxed);
        assert!(title == "More" && !found[4].hidden());
        assert!(segments(&"> ".repeat(5000)).len() < 3);
        segments(&format!("{}x{}", "_ (_".repeat(3000), "_)".repeat(3000)));
    }

    #[test]
    fn lists_nest_and_hold_tasks() {
        let blocks = parse("- a\n  - [x] b\n\n  more\n- [ ] c\n\n***\ntop  \nnext\nlast");
        let shape: Vec<_> = blocks
            .iter()
            .map(|block| match block {
                Block::Item(depth, mark, text) => {
                    let mark = match mark {
                        Mark::Task(done) => format!("{done}"),
                        Mark::Blank => "blank".into(),
                        _ => "dot".into(),
                    };
                    format!("{depth} {mark} {}", text.text)
                }
                Block::Paragraph(text) => text.text.to_string(),
                Block::Rule => "rule".into(),
                _ => String::new(),
            })
            .collect();
        assert_eq!(
            shape,
            [
                "0 dot a",
                "1 true b",
                "1 blank more",
                "0 false c",
                "rule",
                "top\nnext last"
            ]
        );
    }

    #[test]
    fn styles_nest() {
        let found = inline("~~old~~ _a **b** `c_d`_ [@ana](https://a.b) <https://c.d>");
        assert_eq!(found.text, "old a b c_d @ana https://c.d");
        let kinds: Vec<_> = found
            .spans
            .iter()
            .map(|(range, kind)| (&found.text[range.clone()], *kind))
            .collect();
        assert!(kinds.contains(&("old", SpanKind::Strike)));
        assert!(kinds.contains(&("a b c_d", SpanKind::Italic)));
        assert!(kinds.contains(&("b", SpanKind::Bold)));
        assert!(kinds.contains(&("@ana", SpanKind::Bold)));
        assert_eq!(found.links.len(), 2);
    }

    #[test]
    fn finds_links() {
        let found =
            inline("See **a** [the rules](https://a.b/c), `https://no` or (https://d.e/f_(g)).");
        assert_eq!(
            found.text,
            "See a the rules, https://no or (https://d.e/f_(g))."
        );
        let urls: Vec<_> = found
            .links
            .iter()
            .map(|(range, url)| (&found.text[range.clone()], url.as_str()))
            .collect();
        assert_eq!(
            urls,
            [
                ("the rules", "https://a.b/c"),
                ("https://d.e/f_(g)", "https://d.e/f_(g)")
            ]
        );
        assert!(inline("[x](file:///etc) a[0](b)").links.is_empty());
    }

    #[test]
    fn copies_what_is_shown() {
        let parts = segments(
            "Hi **you**\n\n- one\n- two\n\n| a | b |\n|---|--:|\n| `1` | 2 |\n\n```\nlet x;\n```",
        );
        let text: String = pieces(&parts)
            .into_iter()
            .map(|(text, gap)| format!("{gap}{text}"))
            .collect();
        assert_eq!(text, "\n\nHi you\n\none\ntwo\n\na\tb\n1\t2\n\nlet x;");
    }

    #[test]
    fn images_get_their_own_block() {
        let (text, found) = split_images("See ![a shot](/tmp/a b.png) and `![x](y)`");
        assert_eq!(text, "See  and `![x](y)`");
        assert!(
            matches!(&found[..], [Block::Image(place, label, None)] if place == "/tmp/a b.png" && label == "a shot")
        );
        let parts = segments("Look:\n![](one.png)\nDone ![](<two (1).png>)");
        assert!(
            matches!(&parts[0].body, Body::Text(blocks) if blocks.len() == 4 && matches!(&blocks[3], Block::Image(place, ..) if place == "two (1).png"))
        );
    }

    #[test]
    fn fences_become_code() {
        let parts =
            segments("Hi **you**\n```php\n$a = 'x';\n```\n- one\n| a | b |\n|---|--:|\n| 1 | 2 |");
        assert_eq!(parts.len(), 3);
        let Body::Code(code, runs) = &parts[1].body else {
            panic!("expected code")
        };
        assert_eq!(code.as_ref(), "$a = 'x';");
        assert!(runs.iter().any(|(_, kind)| *kind == Kind::String));
        assert!(matches!(&parts[2].body, Body::Text(blocks) if blocks.len() == 2));
    }
}
