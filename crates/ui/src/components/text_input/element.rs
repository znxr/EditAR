use std::ops::Range;

use gpui::{
    App, AvailableSpace, Bounds, ContentMask, DispatchPhase, Element, ElementId,
    ElementInputHandler, Entity, Font, GlobalElementId, Hsla, InspectorElementId, IntoElement,
    LayoutId, MouseButton, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point, Rems,
    ShapedLine, SharedString, Style, TextRun, UnderlineStyle, Window, fill, point, px, size,
};
use theme::ActiveTheme;

use super::{TextInput, editing};
use crate::rems_from_px;

pub(super) const LINE_HEIGHT: Rems = rems_from_px(20.);
const CARET_WIDTH: Pixels = px(1.5);
const CARET_HEIGHT: Rems = rems_from_px(15.);
const NEWLINE_WIDTH: Pixels = px(5.);

#[derive(Clone)]
pub(super) struct Row {
    range: Range<usize>,
    line_end: bool,
    line: ShapedLine,
}

pub(super) struct TextLayout {
    pub text: SharedString,
    pub rows: Vec<Row>,
    bounds: Bounds<Pixels>,
    scroll_x: Pixels,
    scroll_row: usize,
    line_height: Pixels,
}

impl TextLayout {
    pub fn row_for(&self, offset: usize) -> usize {
        self.rows
            .iter()
            .position(|row| {
                offset >= row.range.start
                    && (offset < row.range.end || (offset == row.range.end && row.line_end))
            })
            .unwrap_or(self.rows.len().saturating_sub(1))
    }

    pub fn x_for(&self, offset: usize) -> Pixels {
        let row = &self.rows[self.row_for(offset)];
        row.line.x_for_index(offset.saturating_sub(row.range.start))
    }

    pub fn offset_in_row(&self, row: usize, x: Pixels) -> usize {
        let row = &self.rows[row];
        let offset = (row.range.start + row.line.closest_index_for_x(x)).min(row.range.end);
        if !row.line_end && offset == row.range.end && offset > row.range.start {
            editing::prev_boundary(&self.text, offset)
        } else {
            offset
        }
    }

    pub fn offset_for_position(&self, position: Point<Pixels>) -> usize {
        let local = position - self.bounds.origin;
        let row = (local.y / self.line_height).floor() as isize + self.scroll_row as isize;
        let row = row.clamp(0, self.rows.len() as isize - 1) as usize;
        self.offset_in_row(row, local.x + self.scroll_x)
    }

    pub fn bounds_for_range(&self, range: Range<usize>) -> Bounds<Pixels> {
        let row_ix = self.row_for(range.start);
        let row = &self.rows[row_ix];
        let end = range.end.min(row.range.end).max(range.start);
        let left = self.bounds.left() - self.scroll_x;
        let top = self.bounds.top() + self.line_height * (row_ix as f32 - self.scroll_row as f32);
        Bounds::from_corners(
            point(
                left + row.line.x_for_index(range.start - row.range.start),
                top,
            ),
            point(
                left + row.line.x_for_index(end - row.range.start),
                top + self.line_height,
            ),
        )
    }
}

fn text_key(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

fn wrap_ranges(
    text: &str,
    font: &Font,
    font_size: Pixels,
    wrap_width: Option<Pixels>,
    window: &Window,
) -> Vec<(Range<usize>, bool)> {
    let mut rows = Vec::new();
    let mut start = 0;
    for line in text.split('\n') {
        let end = start + line.len();
        match wrap_width {
            Some(width) if !line.is_empty() => {
                let run = plain_run(line.len(), font);
                let layout = window
                    .text_system()
                    .layout_line(line, font_size, &[run], None);
                let wrapped = editing::wrap_line(line, f32::from(width), |ix| {
                    f32::from(layout.x_for_index(ix))
                });
                let last = wrapped.len() - 1;
                rows.extend(
                    wrapped
                        .into_iter()
                        .enumerate()
                        .map(|(ix, range)| (start + range.start..start + range.end, ix == last)),
                );
            }
            _ => rows.push((start..end, true)),
        }
        start = end + 1;
    }
    rows
}

fn plain_run(len: usize, font: &Font) -> TextRun {
    TextRun {
        len,
        font: font.clone(),
        color: Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    }
}

fn row_runs(
    range: &Range<usize>,
    marked: Option<&Range<usize>>,
    font: &Font,
    color: Hsla,
) -> Vec<TextRun> {
    let run = |len: usize, underline: bool| TextRun {
        len,
        font: font.clone(),
        color,
        background_color: None,
        underline: underline.then_some(UnderlineStyle {
            color: Some(color),
            thickness: px(1.),
            wavy: false,
        }),
        strikethrough: None,
    };
    let Some(marked) = marked else {
        return vec![run(range.len(), false)];
    };
    let start = marked.start.clamp(range.start, range.end);
    let end = marked.end.clamp(start, range.end);
    [
        run(start - range.start, false),
        run(end - start, true),
        run(range.end - end, false),
    ]
    .into_iter()
    .filter(|run| run.len > 0)
    .collect()
}

pub(super) struct TextElement {
    input: Entity<TextInput>,
}

impl TextElement {
    pub fn new(input: Entity<TextInput>) -> Self {
        Self { input }
    }
}

pub(super) struct Prepaint {
    rows: Vec<Row>,
    selections: Vec<PaintQuad>,
    caret: Option<PaintQuad>,
    scroll_x: Pixels,
    scroll_row: usize,
    visible_rows: usize,
    line_height: Pixels,
}

impl IntoElement for TextElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let input = self.input.read(cx);
        let text = input.display_text();
        let placeholder = input.placeholder.clone();
        let multiline = input.multiline;
        let max_lines = if multiline { input.max_lines } else { 1 };
        let text_style = window.text_style();
        let font = text_style.font();
        let font_size = text_style.font_size.to_pixels(window.rem_size());
        let line_height = LINE_HEIGHT.to_pixels(window.rem_size());
        let painted = input.painted_rows.clone();
        let text_key = text_key(&text);
        let layout_id =
            window.request_measured_layout(Style::default(), move |known, available, window, _| {
                let measure = |line: &str| {
                    if line.is_empty() {
                        return px(0.);
                    }
                    let run = plain_run(line.len(), &font);
                    window
                        .text_system()
                        .layout_line(line, font_size, &[run], None)
                        .width
                };
                let intrinsic = text
                    .split('\n')
                    .chain([placeholder.as_ref()])
                    .map(measure)
                    .fold(px(0.), Pixels::max)
                    + CARET_WIDTH;
                let width = known.width.unwrap_or(match available.width {
                    AvailableSpace::Definite(width) => intrinsic.min(width),
                    _ => intrinsic,
                });
                let rows = if multiline {
                    match painted.get() {
                        Some((_, key, rows)) if key == text_key => rows,
                        known => {
                            let wrap =
                                known.map_or((width - CARET_WIDTH).max(px(1.)), |(wrap, ..)| wrap);
                            wrap_ranges(&text, &font, font_size, Some(wrap), window).len()
                        }
                    }
                } else {
                    1
                };
                size(width, line_height * rows.clamp(1, max_lines) as f32)
            });
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let colors = cx.theme().colors;
        let input = self.input.read(cx);
        let text = input.display_text();
        let selection = input.display_range(&input.selection.range);
        let cursor = input.offset_to_display(input.cursor());
        let marked = input
            .marked
            .as_ref()
            .map(|range| input.display_range(range));
        let focused = input.focus_handle.is_focused(window);
        let show_caret = focused && input.caret_visible && selection.is_empty();
        let multiline = input.multiline;
        let max_lines = input.max_lines;
        let (mut scroll_x, mut scroll_row) = (input.scroll_x, input.scroll_row);

        let text_style = window.text_style();
        let font = text_style.font();
        let font_size = text_style.font_size.to_pixels(window.rem_size());
        let line_height = LINE_HEIGHT.to_pixels(window.rem_size());
        let caret_height = CARET_HEIGHT.to_pixels(window.rem_size());
        let wrap = multiline.then(|| (bounds.size.width - CARET_WIDTH).max(px(1.)));
        let ranges = wrap_ranges(&text, &font, font_size, wrap, window);
        if let Some(wrap) = wrap {
            let (key, rows) = (text_key(&text), ranges.len());
            let previous = input.painted_rows.replace(Some((wrap, key, rows)));
            if previous.is_none_or(|(before, known, count)| {
                (before - wrap).abs() > px(0.5) || known == key && count != rows
            }) {
                window.request_animation_frame();
            }
        }
        let rows: Vec<Row> = ranges
            .into_iter()
            .map(|(range, line_end)| {
                let line = if range.is_empty() {
                    ShapedLine::default()
                } else {
                    let runs = row_runs(&range, marked.as_ref(), &font, colors.text);
                    window.text_system().shape_line(
                        text[range.clone()].to_string().into(),
                        font_size,
                        &runs,
                        None,
                    )
                };
                Row {
                    range,
                    line_end,
                    line,
                }
            })
            .collect();

        let mut layout = TextLayout {
            text,
            rows,
            bounds,
            scroll_x,
            scroll_row,
            line_height,
        };
        let cursor_row = layout.row_for(cursor);
        let caret_x = layout.x_for(cursor);
        let visible_rows = if multiline {
            max_lines.min(layout.rows.len()).max(1)
        } else {
            1
        };

        if multiline {
            scroll_x = px(0.);
            if cursor_row < scroll_row {
                scroll_row = cursor_row;
            }
            if cursor_row >= scroll_row + visible_rows {
                scroll_row = cursor_row + 1 - visible_rows;
            }
            scroll_row = scroll_row.min(layout.rows.len() - visible_rows);
        } else {
            let width = bounds.size.width;
            if caret_x - scroll_x > width - CARET_WIDTH {
                scroll_x = caret_x - width + CARET_WIDTH;
            }
            if caret_x < scroll_x {
                scroll_x = caret_x;
            }
            let max_scroll = (layout.rows[0].line.width + CARET_WIDTH - width).max(px(0.));
            scroll_x = scroll_x.clamp(px(0.), max_scroll);
            scroll_row = 0;
        }
        layout.scroll_x = scroll_x;
        layout.scroll_row = scroll_row;

        let origin_x = bounds.left() - scroll_x;
        let row_top = |ix: usize| bounds.top() + line_height * (ix - scroll_row) as f32;
        let last_row = layout.rows.len() - 1;
        let selections = if selection.is_empty() {
            Vec::new()
        } else {
            layout
                .rows
                .iter()
                .enumerate()
                .skip(scroll_row)
                .take(visible_rows)
                .filter_map(|(ix, row)| {
                    let start = selection.start.max(row.range.start);
                    let end = selection.end.min(row.range.end);
                    let through_newline =
                        row.line_end && ix < last_row && selection.end > row.range.end;
                    if start > end || (start == end && !through_newline) {
                        return None;
                    }
                    let x0 = row.line.x_for_index(start - row.range.start);
                    let mut x1 = row.line.x_for_index(end - row.range.start);
                    if through_newline {
                        x1 += NEWLINE_WIDTH;
                    }
                    let top = row_top(ix);
                    Some(fill(
                        Bounds::from_corners(
                            point(origin_x + x0, top),
                            point(origin_x + x1, top + line_height),
                        ),
                        colors.selection,
                    ))
                })
                .collect()
        };

        let caret_row_visible = cursor_row >= scroll_row && cursor_row < scroll_row + visible_rows;
        let caret = (show_caret && caret_row_visible).then(|| {
            fill(
                Bounds::new(
                    point(
                        origin_x + caret_x,
                        row_top(cursor_row) + (line_height - caret_height) / 2.,
                    ),
                    size(CARET_WIDTH, caret_height),
                ),
                colors.editor_cursor,
            )
        });

        let rows = layout.rows.clone();
        self.input.update(cx, |input, _| {
            input.scroll_x = scroll_x;
            input.scroll_row = scroll_row;
            input.layout = Some(layout);
        });

        Prepaint {
            rows,
            selections,
            caret,
            scroll_x,
            scroll_row,
            visible_rows,
            line_height,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let input = self.input.read(cx);
        let focus_handle = input.focus_handle.clone();
        let dragging = input.drag.is_some();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );

        if dragging {
            let entity = self.input.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble && event.pressed_button == Some(MouseButton::Left)
                {
                    entity.update(cx, |input, cx| input.drag_to(event.position, cx));
                }
            });
            let entity = self.input.clone();
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                    entity.update(cx, |input, _| input.end_drag());
                }
            });
        }

        let scroll_x = prepaint.scroll_x;
        let scroll_row = prepaint.scroll_row;
        let visible_rows = prepaint.visible_rows;
        let line_height = prepaint.line_height;
        let selections = std::mem::take(&mut prepaint.selections);
        let caret = prepaint.caret.take();
        let rows = std::mem::take(&mut prepaint.rows);
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for quad in selections {
                window.paint_quad(quad);
            }
            for (ix, row) in rows.iter().enumerate().skip(scroll_row).take(visible_rows) {
                let origin = point(
                    bounds.left() - scroll_x,
                    bounds.top() + line_height * (ix - scroll_row) as f32,
                );
                row.line.paint(origin, line_height, window, cx).ok();
            }
            if let Some(caret) = caret {
                window.paint_quad(caret);
            }
        });
    }
}
