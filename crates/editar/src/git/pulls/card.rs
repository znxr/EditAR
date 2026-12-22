use gpui::{DismissEvent, EventEmitter, FocusHandle, Focusable, ScrollHandle, Subscription};
use ui::{menu::Cancel, prelude::*};

use super::view::{Draft, PullView, render_talk};
use crate::agent::prose::Weave;

pub struct ThreadCard {
    pull: Entity<PullView>,
    path: String,
    left: bool,
    line: usize,
    input: Entity<TextInput>,
    scroll: ScrollHandle,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<DismissEvent> for ThreadCard {}

impl Focusable for ThreadCard {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

impl ThreadCard {
    pub fn new(
        pull: Entity<PullView>,
        path: String,
        left: bool,
        line: usize,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("Write a comment…")
                .multiline(8)
        });
        let subscriptions = [
            cx.observe(&pull, |_, _, cx| cx.notify()),
            cx.subscribe(&input, |this, _, event, cx| match event {
                TextInputEvent::Submitted => this.send(cx),
                _ => cx.notify(),
            }),
        ];
        Self {
            pull,
            path,
            left,
            line,
            input,
            scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        let body = self.input.read(cx).text().trim().to_string();
        if body.is_empty() || self.pull.read(cx).busy {
            return;
        }
        let id = self
            .pull
            .read(cx)
            .threads_at(&self.path, self.left, self.line)
            .find(|thread| thread.can_reply)
            .map(|thread| thread.id.clone());
        if let Some(id) = id {
            let input = self.input.clone();
            self.pull.update(cx, |pull, cx| {
                pull.reply(id, body, cx, move |cx| {
                    input.update(cx, |input, cx| input.clear(cx))
                })
            });
            return;
        }
        let draft = Draft {
            path: self.path.clone(),
            left: self.left,
            line: self.line,
            body,
        };
        self.pull.update(cx, |pull, cx| pull.add_draft(draft, cx));
        cx.emit(DismissEvent);
    }
}

impl Render for ThreadCard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let pull = self.pull.clone();
        let mut weave = Weave::loose(window);
        let mut parts = Vec::new();
        let mut replying = false;
        let ready = !self.input.read(cx).text().trim().is_empty() && !pull.read(cx).busy;
        pull.update(cx, |pull, cx| {
            for thread in pull.threads_at(&self.path, self.left, self.line) {
                replying |= thread.can_reply;
                for (ix, talk) in thread.talk.iter().enumerate() {
                    let id = format!("card-{}-{ix}", thread.id);
                    parts.push(render_talk(id, talk, &mut weave, cx));
                }
                if thread.can_resolve {
                    let (id, resolved) = (thread.id.clone(), thread.resolved);
                    parts.push(
                        h_flex()
                            .child(
                                Button::new(
                                    SharedString::from(format!("resolve-{id}")),
                                    if resolved { "Reopen" } else { "Resolve" },
                                )
                                .icon(if resolved {
                                    IconName::Undo
                                } else {
                                    IconName::Check
                                })
                                .size(ButtonSize::Compact)
                                .disabled(pull.busy)
                                .on_click(cx.listener(
                                    move |pull, _, _, cx| pull.resolve(id.clone(), !resolved, cx),
                                )),
                            )
                            .into_any_element(),
                    );
                }
            }
            for (ix, draft) in pull.drafts.iter().enumerate() {
                if draft.path == self.path && draft.left == self.left && draft.line == self.line {
                    parts.push(pull.render_draft(ix, draft, false, cx));
                }
            }
        });
        v_flex()
            .key_context("Dialog")
            .w(rems_from_px(520.))
            .font_ui(cx)
            .text_color(colors.text)
            .elevation_1(cx)
            .rounded_lg()
            .occlude()
            .on_action(cx.listener(|_, _: &Cancel, _, cx| cx.emit(DismissEvent)))
            .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(DismissEvent)))
            .when(!parts.is_empty(), |this| {
                this.child(
                    div()
                        .relative()
                        .child(
                            v_flex()
                                .id("card-talk")
                                .p_3()
                                .gap_3()
                                .max_h(rems_from_px(360.))
                                .overflow_y_scroll()
                                .track_scroll(&self.scroll)
                                .children(parts),
                        )
                        .child(Scrollbar::new("card-scroll", self.scroll.clone())),
                )
            })
            .child(
                v_flex()
                    .p_2()
                    .gap_2()
                    .border_t_1()
                    .border_color(colors.border_variant)
                    .child(self.input.clone())
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                div().flex_1().min_w_0().child(
                                    Label::new(if replying {
                                        "Replies are published right away."
                                    } else {
                                        "Only you see it until you send the review."
                                    })
                                    .size(LabelSize::XSmall)
                                    .color(Color::Placeholder)
                                    .truncate(),
                                ),
                            )
                            .child(
                                Button::new(
                                    "card-send",
                                    if replying { "Reply" } else { "Add to review" },
                                )
                                .style(ButtonStyle::Filled)
                                .size(ButtonSize::Compact)
                                .disabled(!ready)
                                .on_click(cx.listener(|this, _, _, cx| this.send(cx))),
                            ),
                    ),
            )
    }
}
