use std::ops::Range;

use gpui::{EventEmitter, FocusHandle, Focusable, Subscription};
use ui::{
    menu::{Cancel, Confirm, SelectNext, SelectPrevious},
    prelude::*,
};

use super::Person;

pub enum ComposerEvent {
    Changed,
    Wanted,
    Send,
}

pub struct Composer {
    pub input: Entity<TextInput>,
    pub asked: bool,
    pub people: Option<Result<Vec<Person>, SharedString>>,
    popup: Option<(Range<usize>, Vec<Person>, usize)>,
    _subscription: Subscription,
}

impl EventEmitter<ComposerEvent> for Composer {}

impl Focusable for Composer {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

impl Composer {
    pub fn new(hint: &'static str, lines: usize, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new(cx).placeholder(hint).multiline(lines));
        Self {
            _subscription: cx.subscribe(&input, |this, input, event, cx| match event {
                TextInputEvent::Changed => this.look(cx),
                TextInputEvent::Submitted => {
                    let at = input.read(cx).cursor();
                    input.update(cx, |input, cx| input.replace_range(at..at, "\n", cx));
                }
            }),
            input,
            asked: false,
            people: None,
            popup: None,
        }
    }

    pub fn text(&self, cx: &App) -> String {
        let text = self.input.read(cx).text().trim().to_string();
        match &self.people {
            Some(Ok(people)) => super::mentioned(&text, people),
            _ => text,
        }
    }

    pub fn meet(&mut self, people: Result<Vec<Person>, SharedString>, cx: &mut Context<Self>) {
        self.people = Some(people);
        self.look(cx);
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        cx.emit(ComposerEvent::Changed);
        cx.notify();
        self.popup = None;
        let input = self.input.read(cx);
        let before = &input.text()[..input.cursor()];
        let Some(at) = before.rfind('@') else {
            return;
        };
        let (start, query) = (&before[..at], before[at + 1..].to_lowercase());
        let alone = start
            .chars()
            .next_back()
            .is_none_or(|one| !one.is_alphanumeric());
        if !alone || query.contains('\n') || query.len() > 40 {
            return;
        }
        let range = at..before.len();
        let Some(people) = &self.people else {
            if !std::mem::replace(&mut self.asked, true) {
                cx.emit(ComposerEvent::Wanted);
            }
            return;
        };
        let found = people.iter().flatten().filter(|one| {
            let name = one.name.to_lowercase();
            name.starts_with(&query) || name.contains(&format!(" {query}"))
        });
        let found: Vec<_> = found.take(7).cloned().collect();
        if !found.is_empty() {
            self.popup = Some((range, found, 0));
        }
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        if let Some((_, all, at)) = &mut self.popup {
            *at = (*at as isize + by).rem_euclid(all.len() as isize) as usize;
            cx.notify();
        }
    }

    fn take(&mut self, cx: &mut Context<Self>) {
        match self.popup.take() {
            Some((range, all, at)) => {
                let text = format!("@{} ", all[at].name);
                self.input
                    .update(cx, |input, cx| input.replace_range(range, &text, cx));
            }
            None => cx.emit(ComposerEvent::Send),
        }
        cx.notify();
    }
}

impl Render for Composer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let issue = match &self.people {
            Some(Err(error)) => Some(format!("People could not be loaded: {error}")),
            _ => None,
        };
        let context = if self.popup.is_some() {
            "MentionChoices"
        } else {
            "TicketText"
        };
        v_flex()
            .w_full()
            .gap_1()
            .key_context(context)
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &Confirm, _, cx| this.take(cx)))
            .on_action(cx.listener(|this, _: &Cancel, _, cx| {
                this.popup = None;
                cx.notify();
            }))
            .child(self.input.clone())
            .children(self.popup.as_ref().map(|(_, all, at)| {
                v_flex()
                    .max_w(rems_from_px(360.))
                    .p_1()
                    .elevation_1(cx)
                    .children(all.iter().enumerate().map(|(ix, one)| {
                        h_flex()
                            .id(("mention", ix))
                            .w_full()
                            .h(ui::menu_row_height(cx))
                            .px_2()
                            .gap_2()
                            .rounded_md()
                            .cursor_pointer()
                            .when(ix == *at, |this| this.bg(colors.element_selected))
                            .hover(|style| style.bg(colors.element_hover))
                            .child(Icon::new(IconName::User).size(IconSize::Small))
                            .child(
                                Label::new(one.name.clone())
                                    .size(LabelSize::Small)
                                    .truncate(),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some((_, _, at)) = &mut this.popup {
                                    *at = ix;
                                }
                                this.take(cx);
                            }))
                    }))
            }))
            .children(issue.map(|issue| {
                Label::new(issue)
                    .size(LabelSize::XSmall)
                    .color(Color::Danger)
            }))
    }
}
