mod editing;
mod element;

use std::ops::Range;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, BoxShadow, ClipboardItem, Context, EntityInputHandler, EventEmitter, FocusHandle,
    Focusable, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    ParentElement, Pixels, Point, Render, SharedString, Styled, UTF16Selection, Window, div, point,
    prelude::FluentBuilder, px,
};
use theme::ActiveTheme;

use crate::{Color, Icon, IconName, IconSize, StyledExt, h_flex, rems_from_px};

use editing::Selection;
use element::{LINE_HEIGHT, TextElement, TextLayout};

const BLINK_INTERVAL: Duration = Duration::from_millis(530);

pub mod input_actions {
    gpui::actions!(
        text_input,
        [
            MoveLeft,
            MoveRight,
            MoveUp,
            MoveDown,
            MoveWordLeft,
            MoveWordRight,
            MoveToLineStart,
            MoveToLineEnd,
            MoveToStart,
            MoveToEnd,
            SelectLeft,
            SelectRight,
            SelectUp,
            SelectDown,
            SelectWordLeft,
            SelectWordRight,
            SelectToLineStart,
            SelectToLineEnd,
            SelectToStart,
            SelectToEnd,
            SelectAll,
            Backspace,
            Delete,
            DeleteWordLeft,
            DeleteWordRight,
            DeleteToLineStart,
            Copy,
            Cut,
            Paste,
        ]
    );
}

use input_actions::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TextInputEvent {
    Changed,
    Submitted,
}

#[derive(Clone, Debug)]
enum Drag {
    Char,
    Word(Range<usize>),
    Line(Range<usize>),
}

pub struct TextInput {
    pub(crate) painted_rows: std::rc::Rc<std::cell::Cell<Option<(Pixels, u64, usize)>>>,
    focus_handle: FocusHandle,
    text: String,
    placeholder: SharedString,
    icon: Option<IconName>,
    multiline: bool,
    max_lines: usize,
    masked: bool,
    mono: bool,
    compact: bool,
    borderless: bool,
    selection: Selection,
    marked: Option<Range<usize>>,
    layout: Option<TextLayout>,
    scroll_x: Pixels,
    scroll_row: usize,
    goal_x: Option<Pixels>,
    drag: Option<Drag>,
    caret_visible: bool,
    blinking: bool,
    last_activity: Instant,
}

impl EventEmitter<TextInputEvent> for TextInput {}

impl Focusable for TextInput {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl TextInput {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle().tab_stop(true),
            text: String::new(),
            placeholder: SharedString::default(),
            icon: None,
            multiline: false,
            max_lines: 8,
            masked: false,
            mono: false,
            compact: false,
            borderless: false,
            selection: Selection::default(),
            marked: None,
            layout: None,
            scroll_x: px(0.),
            scroll_row: 0,
            goal_x: None,
            drag: None,
            caret_visible: true,
            blinking: false,
            last_activity: Instant::now(),
            painted_rows: std::rc::Rc::new(std::cell::Cell::new(None)),
        }
    }

    pub fn placeholder(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn multiline(mut self, max_lines: usize) -> Self {
        self.multiline = true;
        self.max_lines = max_lines.max(1);
        self
    }

    pub fn masked(mut self) -> Self {
        self.masked = true;
        self
    }

    pub fn set_masked(&mut self, masked: bool, cx: &mut Context<Self>) {
        if self.masked != masked {
            self.masked = masked;
            cx.notify();
        }
    }

    pub fn mono(mut self) -> Self {
        self.mono = true;
        self
    }

    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    pub fn borderless(mut self) -> Self {
        self.borderless = true;
        self
    }

    pub fn with_text(mut self, text: impl Into<String>) -> Self {
        self.text = editing::normalize(&text.into(), true);
        self.selection.collapse(self.text.len());
        self
    }

    pub fn with_text_selected(mut self, text: impl Into<String>) -> Self {
        self.text = editing::normalize(&text.into(), true);
        self.selection.set(0, self.text.len());
        self
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty()
    }

    pub fn replace_range(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
        self.replace(range, text, cx);
    }

    pub fn set_text(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.text = editing::normalize(&text.into(), true);
        self.selection.collapse(self.text.len());
        self.marked = None;
        self.goal_x = None;
        cx.notify();
    }

    pub fn mark_all(&mut self, cx: &mut Context<Self>) {
        self.selection.set(0, self.text.len());
        cx.notify();
    }

    pub fn set_placeholder(
        &mut self,
        placeholder: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.placeholder = placeholder.into();
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        if !self.text.is_empty() {
            self.text.clear();
            self.selection.collapse(0);
            self.marked = None;
            self.goal_x = None;
            cx.emit(TextInputEvent::Changed);
            cx.notify();
        }
    }

    pub fn focus(&self, window: &mut Window) {
        window.focus(&self.focus_handle);
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus_handle.is_focused(window)
    }

    fn display_text(&self) -> SharedString {
        if self.masked {
            editing::mask(&self.text).into()
        } else if self.multiline {
            self.text.clone().into()
        } else {
            self.text.replace('\n', " ").into()
        }
    }

    fn offset_to_display(&self, offset: usize) -> usize {
        if self.masked {
            editing::to_masked(&self.text, offset)
        } else {
            offset
        }
    }

    fn display_to_offset(&self, offset: usize) -> usize {
        if self.masked {
            editing::from_masked(&self.text, offset)
        } else {
            offset.min(self.text.len())
        }
    }

    fn display_range(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_display(range.start)..self.offset_to_display(range.end)
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        editing::to_utf16(&self.text, range.start)..editing::to_utf16(&self.text, range.end)
    }

    fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        let start = editing::from_utf16(&self.text, range.start);
        let end = editing::from_utf16(&self.text, range.end);
        start.min(end)..end.max(start)
    }

    fn touch(&mut self) {
        self.caret_visible = true;
        self.last_activity = Instant::now();
    }

    pub fn cursor(&self) -> usize {
        self.selection.cursor()
    }

    fn line_start(&self, offset: usize) -> usize {
        if self.multiline {
            editing::line_start(&self.text, offset)
        } else {
            0
        }
    }

    fn line_end(&self, offset: usize) -> usize {
        if self.multiline {
            editing::line_end(&self.text, offset)
        } else {
            self.text.len()
        }
    }

    fn word_left(&self, offset: usize) -> usize {
        if self.masked {
            self.line_start(offset)
        } else {
            editing::prev_word_start(&self.text, offset)
        }
    }

    fn word_right(&self, offset: usize) -> usize {
        if self.masked {
            self.line_end(offset)
        } else {
            editing::next_word_end(&self.text, offset)
        }
    }

    fn motion(&mut self, target: usize, select: bool, cx: &mut Context<Self>) {
        let mut next = self.selection.clone();
        if select {
            next.select_to(target);
        } else {
            next.collapse(target);
        }
        self.goal_x = None;
        if next == self.selection {
            cx.propagate();
            return;
        }
        self.selection = next;
        self.touch();
        cx.notify();
    }

    fn collapse_or(&mut self, start: bool, target: usize, cx: &mut Context<Self>) {
        if self.selection.is_empty() {
            self.motion(target, false, cx);
        } else {
            let edge = if start {
                self.selection.range.start
            } else {
                self.selection.range.end
            };
            self.motion(edge, false, cx);
        }
    }

    fn move_left(&mut self, _: &MoveLeft, _: &mut Window, cx: &mut Context<Self>) {
        let target = editing::prev_boundary(&self.text, self.cursor());
        self.collapse_or(true, target, cx);
    }

    fn move_right(&mut self, _: &MoveRight, _: &mut Window, cx: &mut Context<Self>) {
        let target = editing::next_boundary(&self.text, self.cursor());
        self.collapse_or(false, target, cx);
    }

    fn move_word_left(&mut self, _: &MoveWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.motion(self.word_left(self.cursor()), false, cx);
    }

    fn move_word_right(&mut self, _: &MoveWordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.motion(self.word_right(self.cursor()), false, cx);
    }

    fn move_to_line_start(&mut self, _: &MoveToLineStart, _: &mut Window, cx: &mut Context<Self>) {
        self.motion(self.line_start(self.cursor()), false, cx);
    }

    fn move_to_line_end(&mut self, _: &MoveToLineEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.motion(self.line_end(self.cursor()), false, cx);
    }

    fn move_to_start(&mut self, _: &MoveToStart, _: &mut Window, cx: &mut Context<Self>) {
        self.motion(0, false, cx);
    }

    fn move_to_end(&mut self, _: &MoveToEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.motion(self.text.len(), false, cx);
    }

    fn move_up(&mut self, _: &MoveUp, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(false, false, cx);
    }

    fn move_down(&mut self, _: &MoveDown, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(true, false, cx);
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.motion(editing::prev_boundary(&self.text, self.cursor()), true, cx);
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.motion(editing::next_boundary(&self.text, self.cursor()), true, cx);
    }

    fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(false, true, cx);
    }

    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        self.vertical(true, true, cx);
    }

    fn select_word_left(&mut self, _: &SelectWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.motion(self.word_left(self.cursor()), true, cx);
    }

    fn select_word_right(&mut self, _: &SelectWordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.motion(self.word_right(self.cursor()), true, cx);
    }

    fn select_to_line_start(
        &mut self,
        _: &SelectToLineStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.motion(self.line_start(self.cursor()), true, cx);
    }

    fn select_to_line_end(&mut self, _: &SelectToLineEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.motion(self.line_end(self.cursor()), true, cx);
    }

    fn select_to_start(&mut self, _: &SelectToStart, _: &mut Window, cx: &mut Context<Self>) {
        self.motion(0, true, cx);
    }

    fn select_to_end(&mut self, _: &SelectToEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.motion(self.text.len(), true, cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.selection.set(0, self.text.len());
        self.goal_x = None;
        self.touch();
        cx.notify();
    }

    fn vertical(&mut self, down: bool, select: bool, cx: &mut Context<Self>) {
        if !self.multiline {
            cx.propagate();
            return;
        }
        let Some(layout) = self.layout.as_ref() else {
            cx.propagate();
            return;
        };
        let cursor = self.offset_to_display(self.cursor());
        let row = layout.row_for(cursor);
        let x = self.goal_x.unwrap_or_else(|| layout.x_for(cursor));
        let target = match (down, row) {
            (true, row) if row + 1 < layout.rows.len() => layout.offset_in_row(row + 1, x),
            (true, _) => layout.text.len(),
            (false, 0) => 0,
            (false, row) => layout.offset_in_row(row - 1, x),
        };
        let target = self.display_to_offset(target);
        self.motion(target, select, cx);
        self.goal_x = Some(x);
    }

    fn delete_range(&mut self, target: usize, cx: &mut Context<Self>) {
        let range = if self.selection.is_empty() {
            let cursor = self.cursor();
            cursor.min(target)..cursor.max(target)
        } else {
            self.selection.range.clone()
        };
        if !range.is_empty() {
            self.replace(range, "", cx);
        }
    }

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        self.delete_range(editing::prev_boundary(&self.text, self.cursor()), cx);
    }

    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        self.delete_range(editing::next_boundary(&self.text, self.cursor()), cx);
    }

    fn delete_word_left(&mut self, _: &DeleteWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.delete_range(self.word_left(self.cursor()), cx);
    }

    fn delete_word_right(&mut self, _: &DeleteWordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.delete_range(self.word_right(self.cursor()), cx);
    }

    fn delete_to_line_start(
        &mut self,
        _: &DeleteToLineStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.delete_range(self.line_start(self.cursor()), cx);
    }

    fn selected_text(&self) -> Option<String> {
        (!self.masked && !self.selection.is_empty())
            .then(|| self.text[self.selection.range.clone()].to_string())
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.replace(self.selection.range.clone(), "", cx);
        }
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let range = self.marked.take().unwrap_or(self.selection.range.clone());
            self.replace(range, &text, cx);
        }
    }

    fn replace(&mut self, range: Range<usize>, new_text: &str, cx: &mut Context<Self>) {
        let new_text = editing::normalize(new_text, self.multiline);
        let end = range.end.min(self.text.len());
        let start = range.start.min(end);
        self.text.replace_range(start..end, &new_text);
        self.selection.collapse(start + new_text.len());
        self.marked = None;
        self.goal_x = None;
        self.touch();
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key != "enter" {
            return;
        }
        if self.multiline && event.keystroke.modifiers.shift {
            let range = self.marked.take().unwrap_or(self.selection.range.clone());
            self.replace(range, "\n", cx);
        } else {
            cx.emit(TextInputEvent::Submitted);
        }
        cx.stop_propagation();
    }

    fn offset_for_position(&self, position: Point<Pixels>) -> Option<usize> {
        let layout = self.layout.as_ref()?;
        Some(self.display_to_offset(layout.offset_for_position(position)))
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle);
        let Some(offset) = self.offset_for_position(event.position) else {
            return;
        };
        self.goal_x = None;
        self.marked = None;
        self.touch();
        match event.click_count {
            0 | 1 => {
                if event.modifiers.shift {
                    self.selection.select_to(offset);
                } else {
                    self.selection.collapse(offset);
                }
                self.drag = Some(Drag::Char);
            }
            2 if !self.masked => {
                let range = editing::word_range(&self.text, offset);
                self.selection.set(range.start, range.end);
                self.drag = Some(Drag::Word(range));
            }
            _ => {
                let range = if self.multiline && !self.masked {
                    editing::line_range(&self.text, offset)
                } else {
                    0..self.text.len()
                };
                self.selection.set(range.start, range.end);
                self.drag = Some(Drag::Line(range));
            }
        }
        cx.notify();
    }

    fn drag_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.clone() else {
            return;
        };
        let Some(offset) = self.offset_for_position(position) else {
            return;
        };
        let expand = |anchor: Range<usize>, target: Range<usize>| {
            if target.start < anchor.start {
                (anchor.end, target.start)
            } else {
                (anchor.start, target.end.max(anchor.end))
            }
        };
        let previous = self.selection.clone();
        match drag {
            Drag::Char => self.selection.select_to(offset),
            Drag::Word(anchor) => {
                let (anchor, cursor) = expand(anchor, editing::word_range(&self.text, offset));
                self.selection.set(anchor, cursor);
            }
            Drag::Line(anchor) => {
                let target = if self.multiline && !self.masked {
                    editing::line_range(&self.text, offset)
                } else {
                    0..self.text.len()
                };
                let (anchor, cursor) = expand(anchor, target);
                self.selection.set(anchor, cursor);
            }
        }
        if self.selection != previous {
            self.touch();
            cx.notify();
        }
    }

    fn end_drag(&mut self) {
        self.drag = None;
    }

    fn start_blinking(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.blinking = true;
        self.touch();
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(BLINK_INTERVAL).await;
                let blinking = this.update_in(cx, |this, window, cx| {
                    if !this.focus_handle.is_focused(window) {
                        this.blinking = false;
                        this.caret_visible = true;
                        return false;
                    }
                    let visible =
                        this.last_activity.elapsed() < BLINK_INTERVAL || !this.caret_visible;
                    if visible != this.caret_visible {
                        this.caret_visible = visible;
                        cx.notify();
                    }
                    true
                });
                if !matches!(blinking, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        if self.masked {
            return None;
        }
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.text[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selection.range),
            reversed: self.selection.reversed,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.marked.take().is_some() {
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range| self.range_from_utf16(range))
            .or(self.marked.clone())
            .unwrap_or(self.selection.range.clone());
        self.replace(range, new_text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range| self.range_from_utf16(range))
            .or(self.marked.clone())
            .unwrap_or(self.selection.range.clone());
        let new_text = editing::normalize(new_text, self.multiline);
        let end = range.end.min(self.text.len());
        let start = range.start.min(end);
        self.text.replace_range(start..end, &new_text);
        self.marked = (!new_text.is_empty()).then(|| start..start + new_text.len());
        let selected = new_selected_range_utf16
            .as_ref()
            .map(|selected| {
                let from = |offset: usize| start + editing::from_utf16(&new_text, offset);
                from(selected.start)..from(selected.end)
            })
            .unwrap_or_else(|| start + new_text.len()..start + new_text.len());
        self.selection.set(selected.start, selected.end);
        self.goal_x = None;
        self.touch();
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = self.layout.as_ref()?;
        let range = self.range_from_utf16(&range_utf16);
        Some(layout.bounds_for_range(self.display_range(&range)))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let offset = self.offset_for_position(point)?;
        Some(editing::to_utf16(&self.text, offset))
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let focused = self.focus_handle.is_focused(window);
        if focused && !self.blinking {
            self.start_blinking(window, cx);
        }
        let placeholder = (self.text.is_empty() && self.marked.is_none()).then(|| {
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(LINE_HEIGHT)
                .flex()
                .items_center()
                .child(
                    div()
                        .min_w_0()
                        .text_color(colors.text_placeholder)
                        .ellipsis(self.placeholder.clone()),
                )
        });

        h_flex()
            .id(("text-input", cx.entity_id()))
            .key_context("TextInput")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_action(cx.listener(Self::move_left))
            .on_action(cx.listener(Self::move_right))
            .on_action(cx.listener(Self::move_up))
            .on_action(cx.listener(Self::move_down))
            .on_action(cx.listener(Self::move_word_left))
            .on_action(cx.listener(Self::move_word_right))
            .on_action(cx.listener(Self::move_to_line_start))
            .on_action(cx.listener(Self::move_to_line_end))
            .on_action(cx.listener(Self::move_to_start))
            .on_action(cx.listener(Self::move_to_end))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::select_to_line_start))
            .on_action(cx.listener(Self::select_to_line_end))
            .on_action(cx.listener(Self::select_to_start))
            .on_action(cx.listener(Self::select_to_end))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::delete_word_left))
            .on_action(cx.listener(Self::delete_word_right))
            .on_action(cx.listener(Self::delete_to_line_start))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .w_full()
            .min_w_0()
            .when(self.multiline, |this| {
                this.items_start().py(crate::fit(6., 4.))
            })
            .when(!self.multiline, |this| {
                this.h(if self.compact {
                    crate::fit(28., 23.)
                } else {
                    crate::fit(32., 26.)
                })
            })
            .gap_2()
            .cursor_text()
            .text_size(rems_from_px(13.))
            .when(self.mono, |this| this.font_mono(cx))
            .when(!self.borderless, |this| {
                this.px_2p5()
                    .rounded_md()
                    .bg(colors.input)
                    .border_1()
                    .map(|this| {
                        if focused {
                            this.border_color(colors.border_focused)
                                .shadow(vec![BoxShadow {
                                    color: colors.accent.opacity(0.18),
                                    offset: point(px(0.), px(0.)),
                                    blur_radius: px(0.),
                                    spread_radius: px(3.),
                                }])
                        } else {
                            this.border_color(colors.border)
                                .hover(|style| style.border_color(colors.text_disabled))
                        }
                    })
            })
            .when_some(self.icon, |this, icon| {
                this.child(Icon::new(icon).size(IconSize::Small).color(if focused {
                    Color::Accent
                } else {
                    Color::Placeholder
                }))
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .children(placeholder)
                    .child(TextElement::new(cx.entity())),
            )
    }
}
