use std::ops::Range;

use gpui::{ClipboardItem, HighlightStyle, StyledText};
use ui::{Sideways, prelude::*};

use crate::{
    agent::prose::Weave,
    editor::syntax::{Kind, Lang, Syntax},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SpanKind {
    Bold,
    Italic,
    Code,
    Link,
}

pub struct Inline {
    pub text: SharedString,
    links: Vec<(Range<usize>, String)>,
    pub spans: Vec<(Range<usize>, SpanKind)>,
}

pub enum Block {
    Heading(Inline),
    Paragraph(Inline),
    Bullet(Inline),
    Numbered(SharedString, Inline),
    Table {
        header: Vec<Inline>,
        right: Vec<bool>,
        rows: Vec<Vec<Inline>>,
    },
    Image(SharedString, SharedString),
}

fn cells(line: &str) -> Vec<String> {
    let line = line.trim();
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
            (!label.contains(['[', ']', '`'])).then_some((
                label,
                place.split(" \"").next().unwrap_or_default().trim(),
                after,
            ))
        });
        let Some((label, place, after)) = picture.filter(|_| {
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
        ));
        rest = after;
    }
    text.push_str(rest);
    (text, found)
}

fn parse(source: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    for chunk in source.split("\n\n") {
        let mut paragraph: Vec<&str> = Vec::new();
        let split: Vec<_> = chunk.lines().map(split_images).collect();
        let lines: Vec<&str> = split.iter().map(|(text, _)| text.as_str()).collect();
        let mut ix = 0;
        while ix < lines.len() {
            let trimmed = lines[ix].trim();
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
            if trimmed.len() >= 3 && trimmed.chars().all(|ch| ch == '-') {
                flush(&mut paragraph, &mut blocks);
            } else if let Some(rest) = heading(trimmed) {
                flush(&mut paragraph, &mut blocks);
                blocks.push(Block::Heading(inline(rest)));
            } else if let Some(rest) = trimmed.strip_prefix("> ").filter(|_| paragraph.is_empty()) {
                paragraph.push(rest);
            } else if let Some(rest) = trimmed
                .strip_prefix("- ")
                .or_else(|| trimmed.strip_prefix("* "))
            {
                flush(&mut paragraph, &mut blocks);
                blocks.push(Block::Bullet(inline(&joined(rest, &split, &mut ix))));
            } else if let Some((number, rest)) = numbered(trimmed) {
                flush(&mut paragraph, &mut blocks);
                let text = joined(rest, &split, &mut ix);
                blocks.push(Block::Numbered(number.into(), inline(&text)));
            } else if !trimmed.is_empty() {
                paragraph.push(trimmed);
            }
            if !split[ix].1.is_empty() {
                flush(&mut paragraph, &mut blocks);
                blocks.extend(split[ix].1.iter().map(|block| match block {
                    Block::Image(place, label) => Block::Image(place.clone(), label.clone()),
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
        let starts = ["- ", "* ", "> ", "|", "---"];
        if next.is_empty()
            || !images.is_empty()
            || starts.iter().any(|start| next.starts_with(start))
            || heading(next).is_some()
            || numbered(next).is_some()
        {
            break;
        }
        text.push(' ');
        text.push_str(next);
        *ix += 1;
    }
    text
}

fn heading(line: &str) -> Option<&str> {
    let hashes = line.chars().take_while(|ch| *ch == '#').count();
    (1..=6)
        .contains(&hashes)
        .then(|| line[hashes..].strip_prefix(' '))
        .flatten()
        .map(str::trim)
        .filter(|rest| !rest.is_empty())
}

fn numbered(line: &str) -> Option<(String, &str)> {
    let (head, rest) = line.split_once(". ")?;
    (!head.is_empty() && head.len() <= 2 && head.chars().all(|ch| ch.is_ascii_digit()))
        .then(|| (format!("{head}."), rest))
}

fn flush(paragraph: &mut Vec<&str>, blocks: &mut Vec<Block>) {
    if paragraph.is_empty() {
        return;
    }
    blocks.push(Block::Paragraph(inline(&paragraph.join(" "))));
    paragraph.clear();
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
    let plain = !label.is_empty() && !label.contains(['[', ']', '`']);
    let web = url.starts_with("https://") || url.starts_with("http://");
    let size = label.len() + url.len() + 4;
    (plain && web && !url.contains(char::is_whitespace)).then_some((label, url, size))
}

fn inline(source: &str) -> Inline {
    let mut links = Vec::new();
    let mut text = String::with_capacity(source.len());
    let mut spans = Vec::new();
    let mut bold: Option<usize> = None;
    let mut code: Option<usize> = None;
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
            let range = text.len()..text.len() + label.len();
            text.push_str(label);
            spans.push((range.clone(), SpanKind::Link));
            links.push((range, url.to_string()));
            rest = &rest[size..];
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
                !inside[..*at].ends_with(char::is_whitespace)
                    && !inside[at + 1..]
                        .starts_with(|next: char| next.is_alphanumeric() || next == ch)
            });
            if let Some(end) = end.filter(|end| !inside[..*end].contains(['`', '\\', '*', '_'])) {
                spans.push((text.len()..text.len() + end, SpanKind::Italic));
                text.push_str(&inside[..end]);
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
        if range.start < cursor {
            continue;
        }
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
        };
        highlights.push((range.clone(), style));
        cursor = range.end;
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

fn render_blocks(id: &str, blocks: &[Block], weave: &mut Weave, cx: &App) -> Div {
    let colors = cx.theme().colors;
    v_flex()
        .w_full()
        .gap_2()
        .text_color(colors.text)
        .children(blocks.iter().enumerate().map(|(ix, block)| {
            match block {
                Block::Heading(inline) => div()
                    .w_full()
                    .pt_1()
                    .line_height(rems_from_px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(styled(inline, 20., weave, cx))
                    .into_any_element(),
                Block::Paragraph(inline) => div()
                    .w_full()
                    .line_height(rems_from_px(20.))
                    .child(styled(inline, 20., weave, cx))
                    .into_any_element(),
                Block::Bullet(inline) => h_flex()
                    .w_full()
                    .items_start()
                    .gap_2()
                    .pl_1()
                    .child(
                        div()
                            .mt(px(8.))
                            .size(rems_from_px(4.))
                            .flex_none()
                            .rounded_full()
                            .bg(colors.text_muted),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .line_height(rems_from_px(20.))
                            .child(styled(inline, 20., weave, cx)),
                    )
                    .into_any_element(),
                Block::Numbered(number, inline) => h_flex()
                    .w_full()
                    .items_start()
                    .gap_2()
                    .child(
                        div()
                            .flex_none()
                            .min_w(px(16.))
                            .line_height(rems_from_px(20.))
                            .text_color(colors.text_muted)
                            .child(number.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .line_height(rems_from_px(20.))
                            .child(styled(inline, 20., weave, cx)),
                    )
                    .into_any_element(),
                Block::Table {
                    header,
                    right,
                    rows,
                } => render_table(format!("{id}-table-{ix}"), header, right, rows, weave, cx),
                Block::Image(place, label) => {
                    render_image(format!("{id}-image-{ix}").into(), place, label, weave, cx)
                }
            }
        }))
}

fn render_image(
    id: SharedString,
    place: &SharedString,
    label: &SharedString,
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
    let text = if label.is_empty() {
        place.clone()
    } else {
        label.clone()
    };
    h_flex()
        .id(id)
        .w_full()
        .gap_1p5()
        .px_2()
        .h(rems_from_px(26.))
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
            this.cursor_pointer()
                .on_click(move |_, _, cx| crate::os::browse(&url, cx))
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
                .map(|cell| cell.text.chars().count())
                .max()
                .unwrap_or(0);
            (longest as f32 * 7.6 + 24.).clamp(56., 360.)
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

pub enum Segment {
    Text(Vec<Block>),
    Code(
        SharedString,
        Vec<(Range<usize>, crate::editor::syntax::Kind)>,
    ),
}

pub fn segments(source: &str) -> Vec<Segment> {
    let mut out = Vec::new();
    let mut text = String::new();
    let mut lines = source.lines();
    while let Some(line) = lines.next() {
        let trimmed = line.trim_start();
        let Some(info) = trimmed.strip_prefix("```") else {
            text.push_str(line);
            text.push('\n');
            continue;
        };
        if !text.trim().is_empty() {
            out.push(Segment::Text(parse(&std::mem::take(&mut text))));
        }
        let code: Vec<_> = lines
            .by_ref()
            .take_while(|line| !line.trim_start().starts_with("```"))
            .collect();
        out.push(code_segment(&code.join("\n"), info));
    }
    if !text.trim().is_empty() {
        out.push(Segment::Text(parse(&text)));
    }
    out
}

pub fn code_segment(code: &str, info: &str) -> Segment {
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
    Segment::Code(code.to_string().into(), runs(&kinds))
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

pub fn highlighted(text: SharedString, runs: &[(Range<usize>, Kind)], cx: &App) -> StyledText {
    let syntax = cx.theme().syntax;
    StyledText::new(text).with_highlights(
        runs.iter()
            .map(|(range, kind)| (range.clone(), kind.color(&syntax).into())),
    )
}

pub fn pieces(segments: &[Segment]) -> Vec<(SharedString, &'static str)> {
    let mut out: Vec<(SharedString, &'static str)> = Vec::new();
    let mut item = false;
    for segment in segments {
        let Segment::Text(blocks) = segment else {
            if let Segment::Code(code, _) = segment {
                out.push((code.clone(), "\n\n"));
            }
            continue;
        };
        for block in blocks {
            let listed = matches!(block, Block::Bullet(_) | Block::Numbered(..));
            let gap = if listed && item { "\n" } else { "\n\n" };
            item = listed;
            match block {
                Block::Heading(text)
                | Block::Paragraph(text)
                | Block::Bullet(text)
                | Block::Numbered(_, text) => out.push((text.text.clone(), gap)),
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
                Block::Image(..) => {}
            }
        }
    }
    out
}

pub fn render(id: SharedString, segments: &[Segment], weave: &mut Weave, cx: &App) -> Div {
    v_flex()
        .w_full()
        .min_w_0()
        .gap_2()
        .children(
            segments
                .iter()
                .enumerate()
                .map(|(ix, segment)| match segment {
                    Segment::Text(blocks) => {
                        render_blocks(&format!("{id}-{ix}"), blocks, weave, cx).into_any_element()
                    }
                    Segment::Code(code, runs) => {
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
                }),
        )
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
                Block::Bullet(inline) | Block::Numbered(_, inline) | Block::Paragraph(inline) => {
                    inline.text.to_string()
                }
                _ => String::new(),
            })
            .collect();
        assert_eq!(texts, ["one two", "three", "four five", "six"]);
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
            matches!(&found[..], [Block::Image(place, label)] if place == "/tmp/a b.png" && label == "a shot")
        );
        let parts = segments("Look:\n![](one.png)\nDone ![](<two (1).png>)");
        assert!(
            matches!(&parts[..], [Segment::Text(blocks)] if blocks.len() == 4 && matches!(&blocks[3], Block::Image(place, _) if place == "two (1).png"))
        );
    }

    #[test]
    fn fences_become_code() {
        let parts =
            segments("Hi **you**\n```php\n$a = 'x';\n```\n- one\n| a | b |\n|---|--:|\n| 1 | 2 |");
        assert_eq!(parts.len(), 3);
        let Segment::Code(code, runs) = &parts[1] else {
            panic!("expected code")
        };
        assert_eq!(code.as_ref(), "$a = 'x';");
        assert!(runs.iter().any(|(_, kind)| *kind == Kind::String));
        assert!(matches!(&parts[2], Segment::Text(blocks) if blocks.len() == 2));
    }
}
