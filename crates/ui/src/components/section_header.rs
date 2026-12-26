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
    lead: Option<AnyElement>,
    actions: SmallVec<[AnyElement; 3]>,
}

impl SectionHeader {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            lead: None,
            actions: SmallVec::new(),
        }
    }

    pub fn lead(mut self, lead: Option<impl IntoElement>) -> Self {
        self.lead = lead.map(IntoElement::into_any_element);
        self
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
            .child(self.lead.unwrap_or_else(|| {
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(rems_from_px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(colors.text_muted)
                    .ellipsis(self.title)
                    .into_any_element()
            }))
            .child(h_flex().flex_none().gap_0p5().children(self.actions))
    }
}
