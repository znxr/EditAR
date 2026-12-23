use std::ops::Range;

use gpui::{
    App, AvailableSpace, Bounds, Element, ElementId, GlobalElementId, HighlightStyle,
    InspectorElementId, IntoElement, LayoutId, Pixels, ShapedLine, SharedString, Style, TextRun,
    Window, size,
};

pub struct Clipped {
    text: SharedString,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
}

pub struct Measured {
    runs: Vec<TextRun>,
    font_size: Pixels,
    line_height: Pixels,
    line: ShapedLine,
}

impl Clipped {
    pub fn new(text: impl Into<SharedString>) -> Self {
        let text = text.into();
        Self {
            text: if text.contains('\n') {
                text.replace('\n', " ").into()
            } else {
                text
            },
            highlights: Vec::new(),
        }
    }

    pub fn highlights(mut self, highlights: Vec<(Range<usize>, HighlightStyle)>) -> Self {
        self.highlights = highlights;
        self
    }
}

impl IntoElement for Clipped {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Clipped {
    type RequestLayoutState = Measured;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        _: &mut App,
    ) -> (LayoutId, Measured) {
        let style = window.text_style();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line_height = window.line_height();
        let mut runs = Vec::new();
        let mut at = 0;
        for (range, highlight) in &self.highlights {
            runs.push(style.to_run(range.start - at));
            runs.push(style.clone().highlight(*highlight).to_run(range.len()));
            at = range.end;
        }
        runs.push(style.to_run(self.text.len() - at));
        runs.retain(|run| run.len > 0);
        let line = window
            .text_system()
            .shape_line(self.text.clone(), font_size, &runs, None);
        let full = line.width.ceil();
        let layout = window.request_measured_layout(Style::default(), move |known, space, _, _| {
            let width = known.width.unwrap_or(match space.width {
                AvailableSpace::Definite(width) => width.min(full),
                _ => full,
            });
            size(width, line_height)
        });
        let measured = Measured {
            runs,
            font_size,
            line_height,
            line,
        };
        (layout, measured)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        measured: &mut Measured,
        window: &mut Window,
        _: &mut App,
    ) {
        let (Some(run), true) = (
            measured.runs.first(),
            bounds.size.width + gpui::px(1.) < measured.line.width,
        ) else {
            return;
        };
        let system = window.text_system();
        let text = system
            .line_wrapper(run.font.clone(), measured.font_size)
            .truncate_line(
                self.text.clone(),
                bounds.size.width,
                "…",
                &mut measured.runs,
            );
        measured.line = system.shape_line(text, measured.font_size, &measured.runs, None);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        measured: &mut Measured,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let (line, height) = (&measured.line, measured.line_height);
        let _ = line.paint_background(bounds.origin, height, window, cx);
        let _ = line.paint(bounds.origin, height, window, cx);
    }
}
