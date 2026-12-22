use std::{collections::HashMap, path::PathBuf};

use gpui::{ClickEvent, Pixels};
use serde_json::Value;
use ui::{CountBadge, EdgeFade, SegmentedControl, Tag};

use super::*;
use crate::{
    editor::{
        buffer::Buffer,
        location,
        syntax::{Kind, Lang},
    },
    explorer::file_icon,
};

const MAX_PARSED: usize = 1_000_000;
const MAX_WIDTH: usize = 240;
const LEAD: usize = 24;
const ROW: f32 = 26.;
const LINE: f32 = 20.;
const FILTERS: [&str; 5] = ["All", "Calls", "Writes", "Imports", "Tests"];

type Runs = Vec<(Range<usize>, (Kind, bool))>;

pub struct Origin {
    pub path: PathBuf,
    pub shown: String,
    pub open: Option<Buffer>,
}

struct Doc {
    path: PathBuf,
    name: SharedString,
    folder: SharedString,
    test: bool,
    buffer: Buffer,
}

struct Place {
    doc: usize,
    at: Range<usize>,
    line: usize,
    target: Value,
    scope: SharedString,
    code: (SharedString, Runs),
    search: String,
    defined: bool,
    groups: [bool; FILTERS.len()],
}

pub struct Places {
    title: SharedString,
    word: SharedString,
    docs: Vec<Doc>,
    items: Vec<Place>,
    start: usize,
}

fn tests(text: &str) -> bool {
    text.split(|c: char| !c.is_alphanumeric()).any(|part| {
        ["test", "tests", "spec", "specs"].contains(&part)
            || ["Test", "Tests", "Spec"]
                .iter()
                .any(|end| part.ends_with(end))
    })
}

fn writes(after: &str) -> bool {
    let after = after.trim_start();
    let equals = after.trim_start_matches(['+', '-', '*', '/', '%', '&', '|', '^', '~', '?', ':']);
    after.starts_with("++")
        || after.starts_with("--")
        || equals.starts_with('=') && !equals.starts_with("==") && !equals.starts_with("=>")
}

fn imports(line: &str) -> bool {
    let line = line.trim_start().trim_start_matches("pub ");
    ["import ", "use ", "from ", "#include", "using ", "require"]
        .iter()
        .any(|start| line.starts_with(start))
}

fn code(buffer: &Buffer, lines: Range<usize>, marks: &[Range<usize>]) -> Vec<(SharedString, Runs)> {
    let from = buffer.line_start(lines.start);
    let to = buffer.line_end(lines.end.max(1) - 1).max(from);
    let text = buffer.slice(from..to).to_string();
    let kinds = buffer.syntax.highlight(&buffer.rope, from..to);
    let lead = text
        .split('\n')
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.len() - line.trim_start_matches([' ', '\t']).len())
        .min()
        .unwrap_or(0);
    let mut start = 0;
    text.split('\n')
        .map(|line| {
            let (mut out, mut runs) = (String::new(), Runs::new());
            for (at, c) in line.char_indices().skip_while(|(at, _)| *at < lead) {
                if out.len() > MAX_WIDTH {
                    break;
                }
                let at = start + at;
                let style = (
                    kinds[at],
                    marks.iter().any(|mark| mark.contains(&(from + at))),
                );
                let before = out.len();
                match c {
                    '\t' => out.push_str("    "),
                    c => out.push(c),
                }
                match runs.last_mut() {
                    Some((range, last)) if *last == style => range.end = out.len(),
                    _ => runs.push((before..out.len(), style)),
                }
            }
            start += line.len() + 1;
            (out.into(), runs)
        })
        .collect()
}

fn centred((text, runs): (SharedString, Runs)) -> (SharedString, Runs) {
    let mark = runs.iter().find(|(_, (_, marked))| *marked);
    let Some(mark) = mark
        .map(|(range, _)| range.start)
        .filter(|at| *at > 2 * LEAD)
    else {
        return (text, runs);
    };
    let cut = (0..=mark - LEAD)
        .rev()
        .find(|at| text.is_char_boundary(*at))
        .unwrap_or(0);
    let shift = |at: usize| at.max(cut) - cut + "…".len();
    let mut moved = vec![(0.."…".len(), (Kind::Comment, false))];
    moved.extend(
        runs.into_iter()
            .filter(|(range, _)| range.end > cut)
            .map(|(range, style)| (shift(range.start)..shift(range.end), style)),
    );
    (format!("…{}", &text[cut..]).into(), moved)
}

fn read(origin: Origin, ranges: Vec<Value>, defined: &[(PathBuf, Value)]) -> (Doc, Vec<Place>) {
    let mut buffer = origin.open.unwrap_or_else(|| {
        let text = std::fs::read_to_string(&origin.path).unwrap_or_default();
        let mut buffer = Buffer::new(&text, Lang::for_path(&origin.path));
        if buffer.len() < MAX_PARSED {
            buffer.syntax = crate::editor::syntax::Syntax::parse(&buffer.rope, buffer.lang, None);
        }
        buffer
    });
    buffer.selections.clear();
    let test = tests(&origin.shown);
    let mut items: Vec<Place> = ranges
        .into_iter()
        .map(|target| {
            let at = buffer.lsp_range(&target);
            let line = buffer.line_of(at.start);
            let scope = buffer.syntax.path(&buffer.rope, at.start);
            let named = scope.iter().any(|symbol| at.contains(&symbol.at));
            let scope: Vec<_> = scope
                .into_iter()
                .filter(|symbol| !at.contains(&symbol.at))
                .map(|symbol| symbol.name)
                .collect();
            let scope = scope[scope.len().saturating_sub(2)..].join(" › ");
            let whole = buffer.line(line);
            let after = buffer
                .slice(at.end..buffer.line_end(line).max(at.end))
                .to_string();
            let defined = named
                || defined.iter().any(|(path, range)| {
                    *path == origin.path && buffer.lsp_range(range).contains(&at.start)
                });
            let import = imports(&whole);
            let used = !defined && !import;
            let groups = [
                true,
                used && after.trim_start().starts_with('('),
                used && writes(&after),
                import,
                test || tests(&scope),
            ];
            let code = code(&buffer, line..line + 1, std::slice::from_ref(&at));
            Place {
                doc: 0,
                search: format!("{} {scope} {whole}", origin.shown).to_lowercase(),
                code: centred(code.into_iter().next().unwrap_or_default()),
                scope: scope.into(),
                at,
                line,
                target,
                defined,
                groups,
            }
        })
        .collect();
    items.sort_by_key(|item| item.at.start);
    items.dedup_by(|a, b| a.at == b.at);
    let (folder, name) = origin.shown.rsplit_once('/').unwrap_or(("", &origin.shown));
    let doc = Doc {
        name: name.to_string().into(),
        folder: folder.to_string().into(),
        path: origin.path,
        test,
        buffer,
    };
    (doc, items)
}

impl Places {
    pub fn new(
        (title, word): (String, String),
        found: &[Value],
        defined: &[Value],
        here: Option<(PathBuf, usize)>,
        origins: Vec<Origin>,
    ) -> Self {
        let mut ranges: HashMap<PathBuf, Vec<Value>> = HashMap::new();
        for (path, range) in found.iter().filter_map(location) {
            ranges.entry(path).or_default().push(range);
        }
        let defined: Vec<_> = defined.iter().filter_map(location).collect();
        let mut work: Vec<_> = origins
            .into_iter()
            .filter_map(|origin| Some((ranges.remove(&origin.path)?, origin)))
            .collect();
        let size = work.len().div_ceil(4).max(1);
        let mut read: Vec<_> = std::thread::scope(|scope| {
            let mut workers = Vec::new();
            while !work.is_empty() {
                let part = work.split_off(work.len().saturating_sub(size));
                let defined = &defined;
                workers.push(scope.spawn(move || {
                    part.into_iter()
                        .map(|(ranges, origin)| read(origin, ranges, defined))
                        .collect::<Vec<_>>()
                }));
            }
            workers
                .into_iter()
                .flat_map(|worker| worker.join().unwrap_or_default())
                .collect()
        });
        read.sort_by_cached_key(|(doc, items)| {
            let away = !items.iter().any(|item| item.defined);
            (doc.test, away, doc.path.clone())
        });
        let (mut docs, mut items) = (Vec::new(), Vec::new());
        for (doc, found) in read {
            items.extend(found.into_iter().map(|item| Place {
                doc: docs.len(),
                ..item
            }));
            docs.push(doc);
        }
        let current = here.and_then(|(path, at)| {
            items.iter().position(|item: &Place| {
                docs[item.doc].path == path && item.at.start <= at && at <= item.at.end
            })
        });
        Self {
            title: title.into(),
            word: word.into(),
            start: current.map_or(0, |ix| (ix + 1) % items.len()),
            docs,
            items,
        }
    }

    pub(super) fn matching(&self, query: &str, filter: usize) -> Vec<(usize, Vec<usize>)> {
        let query = query.to_lowercase();
        let fits = |item: &Place| {
            item.groups[filter]
                && query
                    .split_whitespace()
                    .all(|part| item.search.contains(part))
        };
        let found = self.items.iter().enumerate().filter(|(_, item)| fits(item));
        found.map(|(ix, _)| (ix, Vec::new())).collect()
    }

    pub(super) fn start(&self, shown: &[(usize, Vec<usize>)]) -> usize {
        let at = shown.iter().position(|(ix, _)| *ix == self.start);
        at.unwrap_or(0)
    }

    fn filters(&self) -> Vec<(usize, usize)> {
        (0..FILTERS.len())
            .map(|ix| (ix, self.items.iter().filter(|item| item.groups[ix]).count()))
            .filter(|(ix, count)| *ix == 0 || (1..self.items.len()).contains(count))
            .collect()
    }
}

fn wide(window: &Window) -> bool {
    window.bounds().size.width > px(860.)
}

fn plural(count: usize, word: &str) -> String {
    format!("{count} {word}{}", if count == 1 { "" } else { "s" })
}

fn painted((text, runs): (SharedString, Runs), cx: &App) -> Clipped {
    let (syntax, accent) = (cx.theme().syntax, cx.theme().colors.accent);
    let runs = runs.into_iter().map(|(range, (kind, marked))| {
        let style = HighlightStyle {
            color: Some(kind.color(&syntax)),
            background_color: marked.then(|| accent.opacity(0.32)),
            ..Default::default()
        };
        (range, style)
    });
    Clipped::new(text).highlights(runs.collect())
}

impl Palette {
    fn place_rows(&self, places: &Places) -> Vec<(usize, Option<usize>)> {
        let mut rows = Vec::new();
        let mut last = None;
        for (at, (ix, _)) in self.shown.iter().enumerate() {
            let doc = places.items[*ix].doc;
            if last != Some(doc) {
                rows.push((doc, None));
                last = Some(doc);
            }
            rows.push((doc, Some(at)));
        }
        rows
    }

    pub(super) fn reveal(&self, places: &Places, strategy: ScrollStrategy) {
        let rows = self.place_rows(places);
        let row = rows.iter().position(|(_, at)| *at == Some(self.selected));
        let row = row.unwrap_or(0);
        self.scroll
            .scroll_to_item(if row == 1 { 0 } else { row }, strategy);
    }

    pub(super) fn turn_filter(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Source::Places(places) = &self.source else {
            return;
        };
        let filters = places.filters();
        let at = filters.iter().position(|(ix, _)| *ix == self.filter);
        let step = if forward { 1 } else { filters.len() - 1 };
        self.filter = filters[(at.unwrap_or(0) + step) % filters.len()].0;
        self.refresh(cx);
    }

    pub(super) fn open_place(&mut self, beside: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Source::Places(places) = self.source.clone() else {
            return;
        };
        if self.shown.is_empty() {
            return;
        }
        let spot = |(ix, _): &(usize, Vec<usize>)| {
            let item = &places.items[*ix];
            (
                places.docs[item.doc].path.clone(),
                Target::Range(item.target.clone()),
            )
        };
        let (spots, at) = (self.shown.iter().map(spot).collect(), self.selected);
        cx.emit(DismissEvent);
        act(window, cx, move |workspace, window, cx| {
            workspace.visit(spots, at, beside, window, cx)
        });
    }

    fn render_place_row(
        &self,
        places: &Places,
        ix: usize,
        (doc, at): (usize, Option<usize>),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.theme().colors;
        let small = |text: SharedString| {
            div()
                .min_w_0()
                .text_size(LabelSize::XSmall.px())
                .text_color(colors.text_placeholder)
                .ellipsis(text)
        };
        let row = h_flex().h(ui::fit(ROW, 22.)).w_full().px_2().gap_2();
        let Some(at) = at else {
            let file = &places.docs[doc];
            let (icon, color) = file_icon(&file.name);
            let count = self
                .shown
                .iter()
                .filter(|(ix, _)| places.items[*ix].doc == doc)
                .count();
            return row
                .child(Icon::new(icon).size(IconSize::Small).color(color))
                .child(
                    Label::new(file.name.clone())
                        .size(LabelSize::Small)
                        .weight(FontWeight::SEMIBOLD),
                )
                .child(small(file.folder.clone()).flex_1())
                .when(file.test, |this| this.child(Tag::new("Tests")))
                .child(CountBadge::new(count).color(Color::Muted))
                .into_any_element();
        };
        let item = &places.items[self.shown[at].0];
        row.id(("place", ix))
            .rounded_md()
            .cursor_pointer()
            .map(|this| {
                if at == self.selected {
                    this.bg(colors.element_selected)
                } else {
                    this.hover(|style| style.bg(colors.element_hover))
                }
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                let again = this.selected == at || event.click_count() > 1;
                this.selected = at;
                if again || !wide(window) {
                    this.open_place(false, window, cx);
                }
                cx.notify();
            }))
            .child(
                h_flex()
                    .flex_none()
                    .w(rems_from_px(34.))
                    .justify_end()
                    .font_mono(cx)
                    .text_size(LabelSize::XSmall.px())
                    .text_color(colors.text_placeholder)
                    .child((item.line + 1).to_string()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .font_mono(cx)
                    .text_size(LabelSize::Small.px())
                    .child(painted(item.code.clone(), cx)),
            )
            .when(!item.scope.is_empty(), |this| {
                this.child(small(item.scope.clone()).flex_none().max_w(relative(0.28)))
            })
            .when(item.defined, |this| {
                this.child(Tag::new("Definition").color(Color::Accent))
            })
            .when(item.groups[2], |this| {
                this.child(Tag::new("Write").color(Color::Warning))
            })
            .into_any_element()
    }

    fn render_preview(
        &self,
        places: &Places,
        height: Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let colors = cx.theme().colors;
        let item = &places.items[self.shown.get(self.selected)?.0];
        let doc = &places.docs[item.doc];
        let head = rems_from_px(30.);
        let line_height = rems_from_px(LINE);
        let room = height - head.to_pixels(window.rem_size()) - px(8.);
        let fit = (room / line_height.to_pixels(window.rem_size())) as usize;
        let total = doc.buffer.line_count();
        let from = item
            .line
            .saturating_sub(fit / 3)
            .min(total.saturating_sub(fit));
        let to = (from + fit.max(1)).min(total);
        let marks: Vec<_> = places
            .items
            .iter()
            .filter(|other| other.doc == item.doc && (from..to).contains(&other.line))
            .map(|other| other.at.clone())
            .collect();
        let lines = code(&doc.buffer, from..to, &marks);
        let icon = file_icon(&doc.name);
        let scope = Some(item.scope.clone()).filter(|scope| !scope.is_empty());
        Some(
            v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .bg(colors.editor)
                .border_l_1()
                .border_color(colors.border_variant)
                .child(
                    h_flex()
                        .flex_none()
                        .h(head)
                        .px_3()
                        .gap_1p5()
                        .overflow_hidden()
                        .child(Icon::new(icon.0).size(IconSize::XSmall).color(icon.1))
                        .child(Label::new(doc.name.clone()).size(LabelSize::XSmall))
                        .children(scope.map(|scope| {
                            div()
                                .min_w_0()
                                .text_size(LabelSize::XSmall.px())
                                .text_color(colors.text_muted)
                                .ellipsis(format!("› {scope}"))
                        })),
                )
                .child(
                    v_flex()
                        .id("place-preview")
                        .flex_1()
                        .min_h_0()
                        .overflow_hidden()
                        .cursor_pointer()
                        .font_mono(cx)
                        .text_size(LabelSize::Small.px())
                        .on_click(
                            cx.listener(|this, _, window, cx| this.open_place(false, window, cx)),
                        )
                        .children(lines.into_iter().enumerate().map(|(ix, line)| {
                            let current = from + ix == item.line;
                            h_flex()
                                .flex_none()
                                .h(line_height)
                                .pr_2()
                                .gap_3()
                                .when(current, |this| this.bg(colors.element_selected))
                                .child(
                                    h_flex()
                                        .flex_none()
                                        .w(rems_from_px(44.))
                                        .justify_end()
                                        .text_color(if current {
                                            colors.text
                                        } else {
                                            colors.text_placeholder
                                        })
                                        .child((from + ix + 1).to_string()),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .child(painted(line, cx)),
                                )
                        })),
                ),
        )
    }

    pub(super) fn render_places_head(&self, places: &Places, cx: &mut Context<Self>) -> Div {
        let filters = places.filters();
        let at = filters.iter().position(|(ix, _)| *ix == self.filter);
        let weak = cx.weak_entity();
        let kinds: Vec<_> = filters.iter().map(|(ix, _)| *ix).collect();
        let segments = filters.iter().fold(
            SegmentedControl::new("place-filters")
                .size(ui::ButtonSize::Compact)
                .selected(at.unwrap_or(0)),
            |this, (ix, count)| this.option(format!("{} {count}", FILTERS[*ix]), None),
        );
        let (total, shown) = (places.items.len(), self.shown.len());
        let count = if shown == total {
            let files = plural(places.docs.len(), "file");
            format!("{} in {files}", plural(total, "result"))
        } else {
            format!("{shown} of {}", plural(total, "result"))
        };
        h_flex()
            .flex_none()
            .h(ui::fit(44., 36.))
            .pl_3p5()
            .pr_2()
            .gap_2()
            .child(
                Label::new(places.title.clone())
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            )
            .child(
                div()
                    .flex_none()
                    .max_w(relative(0.4))
                    .font_mono(cx)
                    .text_size(LabelSize::Default.px())
                    .font_weight(FontWeight::SEMIBOLD)
                    .ellipsis(places.word.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(LabelSize::XSmall.px())
                    .text_color(cx.theme().colors.text_placeholder)
                    .ellipsis(count),
            )
            .when(filters.len() > 1, |this| {
                this.child(segments.on_select(move |ix, window, cx| {
                    weak.update(cx, |this, cx| {
                        this.filter = kinds[ix];
                        this.refresh(cx);
                        window.focus(&this.focus_handle(cx));
                    })
                    .ok();
                }))
            })
    }

    pub(super) fn render_places(
        &self,
        places: &Rc<Places>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let rows = self.place_rows(places);
        let row = ui::fit(ROW, 22.).to_pixels(window.rem_size());
        let wide = wide(window);
        let most = (window.bounds().size.height * 0.84 - px(190.)).clamp(px(120.), px(520.));
        let least = if wide { px(300.).min(most) } else { px(0.) };
        let full = places.items.len() + places.docs.len();
        let height = (row * full as f32 + px(16.)).clamp(least, most);
        let list = {
            let places = places.clone();
            uniform_list(
                "place-rows",
                rows.len(),
                cx.processor(move |this, range: Range<usize>, _, cx| {
                    range
                        .filter_map(|ix| {
                            Some(this.render_place_row(&places, ix, *rows.get(ix)?, cx))
                        })
                        .collect::<Vec<_>>()
                }),
            )
        };
        h_flex()
            .relative()
            .items_start()
            .h(height)
            .child(
                div()
                    .relative()
                    .h_full()
                    .map(|this| {
                        if wide {
                            this.w(relative(0.5)).flex_none()
                        } else {
                            this.w_full()
                        }
                    })
                    .child(
                        list.track_scroll(self.scroll.clone())
                            .size_full()
                            .px_1p5()
                            .py(rems_from_px(4.)),
                    )
                    .child(EdgeFade::new(&self.scroll.0.borrow().base_handle)),
            )
            .when(wide, |this| {
                this.children(self.render_preview(places, height, window, cx))
            })
            .when(self.shown.is_empty(), |this| {
                this.child(
                    h_flex().absolute().size_full().justify_center().child(
                        Label::new("No results")
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    ),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorts_uses_by_kind() {
        assert!(writes(" = 3") && writes(" += 1") && writes("++") && writes(" := 2"));
        assert!(!writes(" == 3") && !writes(" => 3") && !writes(".x") && !writes(": int"));
        assert!(imports("  use a::b;") && imports("import x") && !imports("user = 1"));
        assert!(super::tests("src/a_test.odin") && super::tests("app/UserTest.php"));
        assert!(!super::tests("src/latest.rs") && !super::tests("contest/a.go"));
    }

    #[test]
    fn places_know_their_function() {
        let path = PathBuf::from("/a/main.odin");
        let text = "package main\n\nhalf :: proc(x: int) -> int {\n\treturn x\n}\n\nmain :: proc() {\n\ty := half(2)\n}\n";
        let mut buffer = Buffer::new(text, Lang::for_path(&path));
        buffer.syntax = crate::editor::syntax::Syntax::parse(&buffer.rope, buffer.lang, None);
        let at = |line: usize, from: usize| {
            serde_json::json!({
                "uri": crate::language::lsp::uri(&path),
                "range": { "start": { "line": line, "character": from }, "end": { "line": line, "character": from + 4 } }
            })
        };
        let origin = Origin {
            path: path.clone(),
            shown: "main.odin".into(),
            open: Some(buffer),
        };
        let places = Places::new(
            ("References to".into(), "half".into()),
            &[at(7, 6), at(2, 0), at(7, 6)],
            &[],
            Some((path.clone(), text.find("half").unwrap())),
            vec![origin],
        );
        let [definition, call] = &places.items[..] else {
            panic!("two places")
        };
        assert!(definition.defined && definition.scope.is_empty());
        assert_eq!((call.scope.as_ref(), call.line), ("main", 7));
        assert_eq!(call.code.0.as_ref(), "y := half(2)");
        assert!(call.groups[1] && places.start == 1);
        assert_eq!(places.matching("MAIN half(", 0).len(), 1);
    }
}
