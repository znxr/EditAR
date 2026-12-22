use gpui::{
    AnyElement, App, FontWeight, IntoElement, ParentElement, RenderOnce, SharedString, Styled,
    Window, div,
};
use smallvec::SmallVec;
use theme::ActiveTheme;

use crate::{StyledExt, h_flex, rems_from_px};

#[derive(IntoElement)]
pub struct SectionHeader {
    title: SharedString,
    actions: SmallVec<[AnyElement; 3]>,
}

impl SectionHeader {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            actions: SmallVec::new(),
        }
    }

    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }
}

impl RenderOnce for SectionHeader {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = &cx.theme().colors;
        h_flex()
            .flex_none()
            .w_full()
            .h(crate::toolbar_height(cx))
            .pl_3()
            .pr_1p5()
            .gap_3()
            .justify_between()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .ellipsis()
                    .text_size(rems_from_px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(colors.text_muted)
                    .child(self.title),
            )
            .child(h_flex().flex_none().gap_0p5().children(self.actions))
    }
}
