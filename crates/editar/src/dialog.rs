use gpui::{EventEmitter, FocusHandle, Focusable, PromptButton, PromptLevel, PromptResponse};
use ui::{
    menu::{Cancel, Confirm},
    prelude::*,
};

struct Dialog {
    level: PromptLevel,
    message: SharedString,
    detail: Option<SharedString>,
    answers: Vec<PromptButton>,
    focus: FocusHandle,
}

impl EventEmitter<PromptResponse> for Dialog {}

impl Focusable for Dialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

pub fn init(cx: &mut App) {
    cx.set_prompt_builder(|level, message, detail, answers, handle, window, cx| {
        let view = cx.new(|cx| Dialog {
            level,
            message: message.to_string().into(),
            detail: detail.map(|detail| detail.to_string().into()),
            answers: answers.to_vec(),
            focus: cx.focus_handle(),
        });
        handle.with_view(view, window, cx)
    });
}

impl Render for Dialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let critical = self.level == PromptLevel::Critical;
        let last = self.answers.len().saturating_sub(1);
        ui::focus_scope(div(), &self.focus)
            .key_context("Dialog")
            .track_focus(&self.focus)
            .on_action(cx.listener(move |_, _: &Confirm, _, cx| {
                if !critical {
                    cx.emit(PromptResponse(0));
                }
            }))
            .on_action(cx.listener(move |_, _: &Cancel, _, cx| cx.emit(PromptResponse(last))))
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(colors.overlay)
            .occlude()
            .font_ui(cx)
            .text_color(colors.text)
            .child(
                v_flex()
                    .w(rems_from_px(420.))
                    .p_4()
                    .gap_4()
                    .elevation_3(cx)
                    .child(
                        h_flex()
                            .items_start()
                            .gap_3()
                            .child(
                                div().pt_0p5().child(
                                    Icon::new(IconName::AlertTriangle)
                                        .size(IconSize::Medium)
                                        .color(if critical {
                                            Color::Danger
                                        } else {
                                            Color::Warning
                                        }),
                                ),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_1()
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(self.message.clone()),
                                    )
                                    .children(self.detail.clone().map(|detail| {
                                        div()
                                            .text_size(LabelSize::Small.px())
                                            .text_color(colors.text_muted)
                                            .child(detail)
                                    })),
                            ),
                    )
                    .child(h_flex().justify_end().gap_2().children(
                        self.answers.iter().enumerate().rev().map(|(ix, answer)| {
                            Button::new(("answer", ix), answer.label().clone())
                                .style(if ix == 0 {
                                    ButtonStyle::Filled
                                } else {
                                    ButtonStyle::Subtle
                                })
                                .on_click(
                                    cx.listener(move |_, _, _, cx| cx.emit(PromptResponse(ix))),
                                )
                        }),
                    )),
            )
    }
}
