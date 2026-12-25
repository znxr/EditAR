use gpui::{
    AnyElement, Context, Entity, Focusable, InteractiveElement, IntoElement, ParentElement, Pixels,
    SharedString, Styled, Subscription, Window, div, px,
};
use ui::{ButtonSize, IconButton, IconName, h_flex};

use theme::ActiveTheme;

use super::{Editor, EditorEvent, buffer::Selection, excerpts::Page};
use crate::git::Git;

const ROWS: f32 = 18.;

pub struct Peek {
    title: SharedString,
    pub view: Entity<Editor>,
    _events: Subscription,
}

impl Editor {
    pub fn peek_rows(&self, room: f32) -> Option<(usize, usize)> {
        self.peek.as_ref()?;
        let line = self.buffer.line_of(self.buffer.nail);
        Some((line, (room * 0.6).clamp(4., ROWS) as usize))
    }

    pub fn for_peek(page: Page, git: Entity<Git>, cx: &mut Context<Self>) -> Self {
        let first = page.found.first().map_or(0, |one| one.range().start);
        let mut this = Self::for_results("Peek".into(), page, git, cx);
        this.buffer.selections = vec![Selection::caret(first)];
        let line = this.buffer.line_of(first).saturating_sub(3);
        this.scroll.y = cx.theme().fonts.mono_line_height() * line as f32;
        this
    }

    pub fn show_peek(
        &mut self,
        (title, at): (SharedString, usize),
        view: Entity<Editor>,
        events: Subscription,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.leave_peek(false, window, cx);
        self.buffer.nail = at.min(self.buffer.len());
        self.reveal = Some(super::Reveal::Nearest);
        window.focus(&view.focus_handle(cx));
        self.peek = Some(Peek {
            title,
            view,
            _events: events,
        });
        cx.notify();
    }

    pub fn leave_peek(&mut self, keep: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(peek) = self.peek.take() else {
            return false;
        };
        window.focus(&self.focus);
        if keep || peek.view.read(cx).buffer.is_dirty() {
            let title = peek.title.clone();
            peek.view.update(cx, |view, _| view.title = title);
            cx.emit(EditorEvent::Unpeeked(peek.view));
        }
        cx.notify();
        true
    }

    pub fn render_peek(
        &self,
        width: Pixels,
        height: Pixels,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let peek = self.peek.as_ref()?;
        let theme = cx.theme().clone();
        let colors = theme.colors;
        let bar = h_flex()
            .flex_none()
            .h(px(28.))
            .px_3()
            .gap_2()
            .bg(colors.element)
            .text_size(theme.fonts.ui_size)
            .text_color(colors.text)
            .child(div().flex_1().truncate().child(peek.title.clone()))
            .child(
                IconButton::new("peek-keep", IconName::ArrowUpRight)
                    .size(ButtonSize::Compact)
                    .tooltip("Open in a tab")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.leave_peek(true, window, cx);
                    })),
            )
            .child(
                IconButton::new("peek-close", IconName::Close)
                    .size(ButtonSize::Compact)
                    .tooltip_with_key("Close", "Esc")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.leave_peek(false, window, cx);
                    })),
            );
        let peek = div()
            .id("peek")
            .occlude()
            .flex()
            .flex_col()
            .w(width)
            .h(height)
            .border_y_1()
            .border_color(colors.border_focused)
            .bg(colors.editor)
            .child(bar)
            .child(div().flex_1().min_h_0().child(peek.view.clone()));
        Some(peek.into_any_element())
    }
}
