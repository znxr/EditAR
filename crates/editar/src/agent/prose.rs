use std::{cell::RefCell, collections::BTreeMap, ops::Range, path::Path, rc::Rc, sync::Arc};

use gpui::{Bounds, Corners, StyledText, TextLayout, canvas, fill, point};
use ui::prelude::*;

use crate::viewer::figures::Figure;

pub type Key = (usize, usize);
pub type Spot = (Key, usize);

struct Seen {
    layout: TextLayout,
    bounds: Bounds<Pixels>,
    map: Rc<Map>,
}

#[derive(Clone, Default)]
pub struct Page(Rc<RefCell<BTreeMap<Key, Seen>>>);

#[derive(Default)]
pub struct Map(Vec<(Range<usize>, Range<usize>)>);

impl Map {
    pub fn shown(&self, at: usize) -> usize {
        let mut shift = 0isize;
        for (from, to) in &self.0 {
            if at <= from.start {
                break;
            }
            if at < from.end {
                return to.end;
            }
            shift = to.end as isize - from.end as isize;
        }
        (at as isize + shift) as usize
    }

    pub fn source(&self, at: usize) -> usize {
        let mut shift = 0isize;
        for (from, to) in &self.0 {
            if at <= to.start {
                break;
            }
            if at < to.end {
                return if at - to.start < to.len() / 2 {
                    from.start
                } else {
                    from.end
                };
            }
            shift = from.end as isize - to.end as isize;
        }
        (at as isize + shift) as usize
    }
}

impl Page {
    pub fn clear(&self) {
        self.0.borrow_mut().clear();
    }

    pub fn place(&self, key: Key, at: usize) -> Option<gpui::Point<Pixels>> {
        let seen = self.0.borrow();
        let one = seen.get(&key)?;
        one.layout.position_for_index(one.map.shown(at))
    }

    pub fn spot(&self, at: gpui::Point<Pixels>) -> Option<(Spot, bool)> {
        let seen = self.0.borrow();
        let away = |bounds: &Bounds<Pixels>| {
            let gap = |low: Pixels, high: Pixels, at: Pixels| {
                f32::from((low - at).max(at - high).max(px(0.)))
            };
            gap(bounds.top(), bounds.bottom(), at.y) * 1000.
                + gap(bounds.left(), bounds.right(), at.x)
        };
        let (key, near) = seen
            .iter()
            .min_by(|(_, a), (_, b)| away(&a.bounds).total_cmp(&away(&b.bounds)))?;
        let (ix, exact) = match near.layout.index_for_position(at) {
            Ok(ix) => (ix, true),
            Err(ix) => (ix, false),
        };
        Some(((*key, near.map.source(ix)), exact))
    }
}

pub struct Unit {
    pub text: String,
    pub marks: Vec<(Range<usize>, gpui::HighlightStyle)>,
    pub figures: Vec<(Range<usize>, Figure)>,
    pub nowrap: bool,
}

pub struct Weave<'a> {
    pub page: Page,
    pub entry: usize,
    pub next: usize,
    pub picked: Option<(Spot, Spot)>,
    pub root: Arc<Path>,
    pub window: &'a Window,
}

impl<'a> Weave<'a> {
    pub fn loose(window: &'a Window) -> Self {
        Self {
            page: Page::default(),
            entry: 0,
            next: 0,
            picked: None,
            root: Path::new("").into(),
            window,
        }
    }

    pub fn text(
        &mut self,
        text: impl Into<String>,
        marks: Vec<(Range<usize>, gpui::HighlightStyle)>,
        line: f32,
        nowrap: bool,
        cx: &App,
    ) -> Div {
        let key = (self.entry, self.next);
        self.next += 1;
        let line = rems_from_px(line).to_pixels(self.window.rem_size());
        Unit {
            text: text.into(),
            marks,
            figures: Vec::new(),
            nowrap,
        }
        .render(key, &self.page, self.picked, line, line, self.window, cx)
        .cursor_text()
    }
}

const FILL: char = '\u{a0}';

impl Unit {
    pub fn render(
        self,
        key: Key,
        page: &Page,
        picked: Option<(Spot, Spot)>,
        size: Pixels,
        line: Pixels,
        window: &Window,
        cx: &App,
    ) -> Div {
        let colors = cx.theme().colors;
        let font = cx.theme().fonts.ui.clone();
        let gap = if self.figures.is_empty() {
            px(1.)
        } else {
            let run = gpui::TextRun {
                len: FILL.len_utf8(),
                font: gpui::font(font),
                color: colors.text,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            window
                .text_system()
                .shape_line(FILL.to_string().into(), size, &[run], None)
                .width
                .max(px(1.))
        };
        let (mut shown, mut map, mut at) =
            (String::with_capacity(self.text.len()), Map::default(), 0);
        let mut tallest = f32::from(line);
        let mut placed = Vec::new();
        for (range, figure) in self.figures {
            shown.push_str(&self.text[at..range.start]);
            let start = shown.len();
            let count = (figure.width / f32::from(gap)).ceil().max(1.) as usize;
            shown.extend(std::iter::repeat_n(FILL, count));
            map.0.push((range.clone(), start..shown.len()));
            let middle = f32::from(size) * 0.28;
            tallest = tallest
                .max((figure.height - figure.depth - middle).max(figure.depth + middle) * 2. + 2.);
            placed.push((
                start,
                px((f32::from(gap) * count as f32 - figure.width) / 2.),
                figure,
            ));
            at = range.end;
        }
        shown.push_str(&self.text[at..]);
        let marks: Vec<_> = self
            .marks
            .into_iter()
            .map(|(range, style)| (map.shown(range.start)..map.shown(range.end), style))
            .collect();
        let picked = picked
            .filter(|(from, to)| from.0 <= key && to.0 >= key)
            .map(|(from, to)| {
                let first = if from.0 == key {
                    map.shown(from.1.min(self.text.len()))
                } else {
                    0
                };
                let last = if to.0 == key {
                    map.shown(to.1.min(self.text.len()))
                } else {
                    shown.len()
                };
                (first, last.min(shown.len()))
            });
        let map = Rc::new(map);
        let text = StyledText::new(shown).with_highlights(marks);
        let layout = text.layout().clone();
        let (page, under, over) = (page.clone(), layout.clone(), layout.clone());
        div()
            .relative()
            .when(!self.nowrap, |this| this.min_w_0())
            .line_height(px(tallest))
            .child(
                canvas(
                    move |bounds, _, _| {
                        page.0.borrow_mut().insert(
                            key,
                            Seen {
                                layout,
                                bounds,
                                map,
                            },
                        );
                    },
                    move |bounds, _, window, _| {
                        let Some((first, last)) = picked.filter(|(first, last)| first < last)
                        else {
                            return;
                        };
                        let (Some(from), Some(to)) = (
                            under.position_for_index(first),
                            under.position_for_index(last),
                        ) else {
                            return;
                        };
                        let height = under.line_height();
                        let mut rows = Vec::new();
                        if to.y - from.y < height / 2. {
                            rows.push(Bounds::from_corners(from, point(to.x, from.y + height)));
                        } else {
                            rows.push(Bounds::from_corners(
                                from,
                                point(bounds.right(), from.y + height),
                            ));
                            rows.push(Bounds::from_corners(
                                point(bounds.left(), from.y + height),
                                point(bounds.right(), to.y),
                            ));
                            rows.push(Bounds::from_corners(
                                point(bounds.left(), to.y),
                                point(to.x, to.y + height),
                            ));
                        }
                        for row in rows {
                            window.paint_quad(fill(row, colors.selection));
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            .child(text)
            .when(!placed.is_empty(), |this| {
                this.child(
                    canvas(
                        |_, _, _| {},
                        move |_, _, window, _| {
                            let style = window.text_style();
                            let id = window.text_system().resolve_font(&style.font());
                            let (up, down) = (
                                window.text_system().ascent(id, size),
                                window.text_system().descent(id, size).abs(),
                            );
                            let base = (over.line_height() - up - down) / 2. + up;
                            for (start, pad, figure) in placed {
                                let Some(next) = over.position_for_index(start + FILL.len_utf8())
                                else {
                                    continue;
                                };
                                let place = point(
                                    next.x - gap + pad,
                                    next.y + base - px(figure.height - figure.depth),
                                );
                                let _ = window.paint_image(
                                    Bounds::new(
                                        place,
                                        gpui::size(px(figure.width), px(figure.height)),
                                    ),
                                    Corners::default(),
                                    figure.image,
                                    0,
                                    false,
                                );
                            }
                        },
                    )
                    .absolute()
                    .size_full(),
                )
            })
    }
}

pub fn word(text: &str, at: usize) -> Range<usize> {
    let inside = |c: &char| c.is_alphanumeric() || *c == '_';
    let at = text.floor_char_boundary(at);
    let start = at
        - text[..at]
            .chars()
            .rev()
            .take_while(inside)
            .map(char::len_utf8)
            .sum::<usize>();
    let end = at
        + text[at..]
            .chars()
            .take_while(inside)
            .map(char::len_utf8)
            .sum::<usize>();
    if start < end {
        start..end
    } else {
        at..at + text[at..].chars().next().map_or(0, char::len_utf8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_positions_around_figures() {
        let map = Map(vec![(2..7, 2..4), (10..12, 7..17)]);
        assert_eq!(
            [0, 2, 3, 7, 10, 12, 15].map(|at| map.shown(at)),
            [0, 2, 4, 4, 7, 17, 20]
        );
        assert_eq!(
            [0, 2, 4, 7, 8, 16, 17, 20].map(|at| map.source(at)),
            [0, 2, 7, 10, 10, 12, 12, 15]
        );
        assert_eq!((word("hola que tal", 6), word("a  b", 1)), (5..8, 0..1));
    }
}
