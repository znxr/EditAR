mod places;

use std::{ops::Range, rc::Rc, sync::Arc};

use gpui::{
    DismissEvent, EventEmitter, FocusHandle, Focusable, HighlightStyle, MouseMoveEvent,
    ScrollStrategy, Subscription, Task, UniformListScrollHandle, uniform_list,
};
use ui::{
    Clipped, FocusNext, FocusPrevious,
    menu::{Cancel, Confirm, SelectFirst, SelectLast, SelectNext, SelectPrevious},
    prelude::*,
};

use crate::{
    fuzzy,
    workspace::{Target, Workspace, act},
};

pub use places::{Origin, Places};

gpui::actions!(palette, [OpenBeside]);

const MAX_VISIBLE: usize = 12;
const MAX_RESULTS: usize = 400;

type Run = Rc<dyn Fn(&mut Workspace, &mut Window, &mut Context<Workspace>)>;
type Search = Rc<dyn Fn(String, &mut App) -> Task<Vec<Item>>>;
type Submit = Rc<dyn Fn(String, &mut Workspace, &mut Window, &mut Context<Workspace>)>;

#[derive(Clone)]
pub struct Item {
    pub icon: IconName,
    pub color: Color,
    pub title: SharedString,
    pub detail: SharedString,
    pub key: Option<SharedString>,
    pub run: Run,
}

impl Item {
    pub fn new(
        icon: IconName,
        title: impl Into<SharedString>,
        detail: impl Into<SharedString>,
        run: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
    ) -> Self {
        Self {
            icon,
            color: Color::Muted,
            title: title.into(),
            detail: detail.into(),
            key: None,
            run: Rc::new(run),
        }
    }
}

#[derive(Clone)]
pub enum Source {
    Files(Arc<Vec<String>>),
    Items(Rc<Vec<Item>>),
    Input(Submit),
    Search(Search),
    Places(Rc<Places>),
}

pub struct Palette {
    input: Entity<TextInput>,
    source: Source,
    commands: Rc<Vec<Item>>,
    found: Rc<Vec<Item>>,
    label: SharedString,
    query: String,
    shown: Vec<(usize, Vec<usize>)>,
    selected: usize,
    filter: usize,
    scroll: UniformListScrollHandle,
    matching: Option<Task<()>>,
    _subscription: Subscription,
}

impl EventEmitter<DismissEvent> for Palette {}

impl Focusable for Palette {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

impl Palette {
    pub fn new(
        source: Source,
        commands: Rc<Vec<Item>>,
        label: SharedString,
        text: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let placeholder = label.clone();
        let input = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder(placeholder)
                .icon(match source {
                    Source::Input(_) => IconName::Pencil,
                    _ => IconName::Search,
                })
                .borderless()
                .with_text_selected(text)
        });
        let subscription = cx.subscribe(&input, |this, _, event, cx| {
            if *event == TextInputEvent::Changed {
                this.refresh(cx);
            }
        });
        let mut this = Self {
            input,
            source,
            commands,
            found: Rc::default(),
            label,
            query: String::new(),
            shown: Vec::new(),
            selected: 0,
            filter: 0,
            scroll: UniformListScrollHandle::new(),
            matching: None,
            _subscription: subscription,
        };
        this.refresh(cx);
        this
    }

    pub fn keep_prefix(&self, cx: &mut Context<Self>) {
        let text = self.query.clone();
        self.input.update(cx, |input, cx| input.set_text(text, cx));
    }

    fn active(&self) -> Source {
        match &self.source {
            Source::Files(_) if self.query.starts_with('>') => Source::Items(self.commands.clone()),
            Source::Search(_) => Source::Items(self.found.clone()),
            source => source.clone(),
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.query = self.input.read(cx).text().to_string();
        let query = self.query.trim_start_matches('>').trim().to_string();
        if let Source::Search(search) = &self.source {
            let search = search.clone();
            self.matching = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(120))
                    .await;
                let Ok(work) = cx.update(|cx| search(query, cx)) else {
                    return;
                };
                let found = work.await;
                this.update(cx, |this, cx| {
                    let shown = (0..found.len().min(MAX_RESULTS)).map(|ix| (ix, Vec::new()));
                    let shown = shown.collect();
                    this.found = Rc::new(found);
                    this.show(shown, cx);
                })
                .ok();
            }));
            return;
        }
        match self.active() {
            Source::Items(items) => {
                self.matching = None;
                let loose = |title: &str, hits: &[usize]| {
                    let starts = |at: usize| {
                        title[..at]
                            .chars()
                            .next_back()
                            .is_none_or(|before| !before.is_alphanumeric())
                    };
                    hits.iter().enumerate().any(|(ix, at)| {
                        !starts(*at)
                            && (ix == 0
                                || title[hits[ix - 1]..]
                                    .chars()
                                    .next()
                                    .map(|c| hits[ix - 1] + c.len_utf8())
                                    != Some(*at))
                    }) && !title.to_lowercase().contains(&query.to_lowercase())
                };
                let mut scored: Vec<_> = items
                    .iter()
                    .enumerate()
                    .filter_map(|(ix, item)| {
                        let (score, hits) = fuzzy::score(&query, &item.title).or_else(|| {
                            fuzzy::score(&query, &item.detail)
                                .map(|(score, _)| (score / 2, Vec::new()))
                        })?;
                        Some((-score, ix, hits))
                    })
                    .collect();
                if scored
                    .iter()
                    .any(|(_, ix, hits)| !hits.is_empty() && !loose(&items[*ix].title, hits))
                {
                    scored.retain(|(_, ix, hits)| !loose(&items[*ix].title, hits));
                }
                scored.sort();
                self.show(
                    scored.into_iter().map(|(_, ix, hits)| (ix, hits)).collect(),
                    cx,
                );
            }
            Source::Files(files) => {
                let (query, _) = split_target(&query);
                if query.is_empty() {
                    self.matching = None;
                    self.show(
                        (0..files.len().min(MAX_RESULTS))
                            .map(|ix| (ix, Vec::new()))
                            .collect(),
                        cx,
                    );
                    return;
                }
                let query = query.to_string();
                let work = crate::git::query(cx, move || rank(&query, &files));
                self.matching = Some(cx.spawn(async move |this, cx| {
                    let shown = work.await;
                    this.update(cx, |this, cx| this.show(shown, cx)).ok();
                }));
            }
            Source::Places(places) => {
                let shown = places.matching(&query, self.filter);
                let start = places.start(&shown);
                self.show(shown, cx);
                if query.is_empty() {
                    self.selected = start;
                    self.reveal(&places, ScrollStrategy::Center);
                }
            }
            _ => cx.notify(),
        }
    }

    fn show(&mut self, shown: Vec<(usize, Vec<usize>)>, cx: &mut Context<Self>) {
        self.shown = shown;
        self.selected = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    fn select(&mut self, at: usize, cx: &mut Context<Self>) {
        if !self.shown.is_empty() {
            self.selected = at % self.shown.len();
            match &self.source {
                Source::Places(places) => self.reveal(places, ScrollStrategy::Center),
                _ => self
                    .scroll
                    .scroll_to_item(self.selected, ScrollStrategy::Center),
            }
            cx.notify();
        }
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = self.shown.get(self.selected).map(|(ix, _)| *ix);
        match self.active() {
            Source::Search(_) => {}
            Source::Places(_) => self.open_place(false, window, cx),
            Source::Input(submit) => {
                let text = self.query.trim().to_string();
                if text.is_empty() {
                    return;
                }
                cx.emit(DismissEvent);
                act(window, cx, move |workspace, window, cx| {
                    submit(text, workspace, window, cx)
                });
            }
            Source::Items(items) => {
                let Some(item) = picked.map(|ix| items[ix].clone()) else {
                    return;
                };
                cx.emit(DismissEvent);
                act(window, cx, move |workspace, window, cx| {
                    (item.run)(workspace, window, cx)
                });
            }
            Source::Files(files) => {
                let (rest, target) = split_target(&self.query);
                let file = picked
                    .filter(|_| !rest.is_empty() || target.is_none())
                    .map(|ix| files[ix].clone());
                if file.is_none() && target.is_none() {
                    return;
                }
                cx.emit(DismissEvent);
                act(window, cx, move |workspace, window, cx| match file {
                    Some(file) => workspace.open(workspace.locate(&file), target, window, cx),
                    None => workspace.go_to(target, cx),
                });
            }
        }
    }

    fn render_rows(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let colors = cx.theme().colors;
        let source = self.active();
        range
            .filter_map(|ix| {
                let (entry, found) = self.shown.get(ix)?;
                let (icon, color, title, detail, key, hits_shown) = match &source {
                    Source::Items(items) => {
                        let item = items.get(*entry)?;
                        (
                            item.icon,
                            item.color,
                            item.title.to_string(),
                            item.detail.clone(),
                            item.key.clone(),
                            found.clone(),
                        )
                    }
                    Source::Files(files) => {
                        let path = files.get(*entry)?;
                        let name = path.rfind('/').map_or(0, |at| at + 1);
                        let inside = found
                            .iter()
                            .filter(|at| **at >= name)
                            .map(|at| at - name)
                            .collect();
                        let (icon, color) = crate::explorer::file_icon(path);
                        let folder = path[..name].trim_end_matches('/').to_string();
                        (
                            icon,
                            color,
                            path[name..].to_string(),
                            folder.into(),
                            None,
                            inside,
                        )
                    }
                    _ => return None,
                };
                Some(
                    h_flex()
                        .id(("palette-entry", ix))
                        .h(ui::density_rems(32., 25., cx))
                        .w_full()
                        .px_2()
                        .gap_2()
                        .rounded_md()
                        .cursor_pointer()
                        .map(|this| {
                            if ix == self.selected {
                                this.bg(colors.element_selected)
                            } else {
                                this.hover(|style| style.bg(colors.element_hover))
                            }
                        })
                        .on_mouse_move(cx.listener(move |this, _: &MouseMoveEvent, _, cx| {
                            if this.selected != ix {
                                this.selected = ix;
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.selected = ix;
                            this.confirm(window, cx);
                        }))
                        .child(Icon::new(icon).size(IconSize::Small).color(color))
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_2()
                                .overflow_hidden()
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .max_w(relative(0.7))
                                        .overflow_hidden()
                                        .text_size(LabelSize::Default.px())
                                        .child(hits(&title, &hits_shown, colors.text_accent)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(LabelSize::XSmall.px())
                                        .text_color(colors.text_placeholder)
                                        .ellipsis(detail),
                                ),
                        )
                        .children(key.map(Kbd::new))
                        .into_any_element(),
                )
            })
            .collect()
    }
}

pub fn hits(text: &str, found: &[usize], accent: Hsla) -> Clipped {
    let style = HighlightStyle {
        color: Some(accent),
        font_weight: Some(FontWeight::SEMIBOLD),
        ..Default::default()
    };
    let ranges = found
        .iter()
        .filter_map(|at| Some((*at..at + text.get(*at..)?.chars().next()?.len_utf8(), style)))
        .collect::<Vec<_>>();
    Clipped::new(text.to_string()).highlights(ranges)
}

pub fn split_target(query: &str) -> (&str, Option<Target>) {
    let mut parts = query.rsplitn(3, ':');
    let (last, middle, first) = (parts.next(), parts.next(), parts.next());
    let number = |part: Option<&str>| part.and_then(|part| part.trim().parse::<usize>().ok());
    match (first, middle, last) {
        (Some(path), line, column) if number(line).is_some() && number(column).is_some() => (
            path,
            number(line).map(|line| Target::Line(line, number(column).unwrap_or(1))),
        ),
        (None, Some(path), line) if number(line).is_some() => {
            (path, number(line).map(|line| Target::Line(line, 1)))
        }
        (None, Some(path), Some("")) => (path, None),
        _ => (query, None),
    }
}

pub fn rank(query: &str, files: &[String]) -> Vec<(usize, Vec<usize>)> {
    let size = files.len().div_ceil(4).max(1);
    let mut scored: Vec<(i32, usize, usize, Vec<usize>)> = std::thread::scope(|scope| {
        let workers: Vec<_> = files
            .chunks(size)
            .enumerate()
            .map(|(chunk, part)| {
                scope.spawn(move || {
                    part.iter()
                        .enumerate()
                        .filter_map(|(ix, path)| {
                            let (score, hits) = fuzzy::score(query, path)?;
                            Some((-score, path.len(), chunk * size + ix, hits))
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().unwrap_or_default())
            .collect()
    });
    scored.sort_unstable();
    scored.truncate(MAX_RESULTS);
    scored
        .into_iter()
        .map(|(_, _, ix, hits)| (ix, hits))
        .collect()
}

impl Render for Palette {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let height = ui::density_rems(32., 25., cx);
        let count = self.shown.len();
        let input = matches!(self.source, Source::Input(_));
        let places = match &self.source {
            Source::Places(places) => Some(places.clone()),
            _ => None,
        };
        let width = match places {
            Some(_) => (window.viewport_size().width * 0.92).min(px(1180.)),
            None => rems_from_px(640.).to_pixels(window.rem_size()),
        };
        let hint = |keys: &'static str, label: &'static str| {
            h_flex().gap_1().child(Kbd::new(keys)).child(
                Label::new(label)
                    .size(LabelSize::XSmall)
                    .color(Color::Placeholder),
            )
        };
        v_flex()
            .key_context("Palette")
            .w(width)
            .font_ui(cx)
            .elevation_3(cx)
            .overflow_hidden()
            .on_action(
                cx.listener(|this, _: &SelectNext, _, cx| this.select(this.selected + 1, cx)),
            )
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| {
                this.select(this.selected + this.shown.len().max(1) - 1, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectFirst, _, cx| this.select(0, cx)))
            .on_action(cx.listener(|this, _: &SelectLast, _, cx| {
                this.select(this.shown.len().max(1) - 1, cx)
            }))
            .on_action(cx.listener(|this, _: &Confirm, window, cx| this.confirm(window, cx)))
            .on_action(
                cx.listener(|this, _: &OpenBeside, window, cx| this.open_place(true, window, cx)),
            )
            .on_action(cx.listener(|this, _: &FocusNext, _, cx| this.turn_filter(true, cx)))
            .on_action(cx.listener(|this, _: &FocusPrevious, _, cx| this.turn_filter(false, cx)))
            .on_action(cx.listener(|_, _: &Cancel, _, cx| cx.emit(DismissEvent)))
            .children(
                places
                    .as_ref()
                    .map(|places| self.render_places_head(places, cx)),
            )
            .child(
                h_flex()
                    .flex_none()
                    .h(ui::fit(48., 38.))
                    .px_2()
                    .border_b_1()
                    .border_color(colors.border_variant)
                    .child(div().flex_1().min_w_0().child(self.input.clone())),
            )
            .when_some(places.as_ref(), |this, places| {
                this.child(self.render_places(places, window, cx))
            })
            .when(!input && places.is_none() && count > 0, |this| {
                this.child(
                    div()
                        .relative()
                        .w_full()
                        .child(
                            uniform_list(
                                "palette-rows",
                                count,
                                cx.processor(|this, range: Range<usize>, _, cx| {
                                    this.render_rows(range, cx)
                                }),
                            )
                            .track_scroll(self.scroll.clone())
                            .w_full()
                            .h(height * count.min(MAX_VISIBLE) as f32 + rems_from_px(8.))
                            .px_1p5()
                            .py(rems_from_px(4.)),
                        )
                        .child(ui::EdgeFade::new(&self.scroll.0.borrow().base_handle)),
                )
            })
            .when(!input && places.is_none() && count == 0, |this| {
                this.child(
                    h_flex().h(rems_from_px(88.)).justify_center().child(
                        Label::new("No results")
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    ),
                )
            })
            .child(
                h_flex()
                    .flex_none()
                    .h(ui::fit(34., 27.))
                    .px_3()
                    .gap_3()
                    .border_t_1()
                    .border_color(colors.border_variant)
                    .bg(colors.surface)
                    .rounded_b_xl()
                    .when(!input, |this| {
                        this.child(hint("\u{2191}\u{2193}", "navigate"))
                    })
                    .child(hint("Enter", if input { "confirm" } else { "open" }))
                    .when(places.is_some(), |this| {
                        let beside = if cfg!(target_os = "macos") {
                            "\u{2318}Enter"
                        } else {
                            "Ctrl Enter"
                        };
                        this.child(hint(beside, "open beside"))
                            .child(hint("Tab", "filter"))
                            .child(hint("F4", "next after closing"))
                    })
                    .child(hint("Esc", "close"))
                    .child(div().flex_1())
                    .when(matches!(self.source, Source::Files(_)), |this| {
                        this.child(hint(">", "commands")).child(hint(":", "line"))
                    })
                    .when(input, |this| {
                        this.child(
                            Label::new(self.label.clone())
                                .size(LabelSize::XSmall)
                                .color(Color::Placeholder),
                        )
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets() {
        assert!(matches!(
            split_target("a.php:12:3"),
            ("a.php", Some(Target::Line(12, 3)))
        ));
        assert!(matches!(
            split_target("a.php:12"),
            ("a.php", Some(Target::Line(12, 1)))
        ));
        assert!(matches!(split_target(":7"), ("", Some(Target::Line(7, 1)))));
        assert!(matches!(split_target("a.php:"), ("a.php", None)));
        assert!(matches!(split_target("a.php"), ("a.php", None)));
    }

    #[test]
    fn ranks_across_chunks() {
        let files: Vec<String> = (0..50).map(|ix| format!("dir/file{ix}.rs")).collect();
        assert_eq!(rank("file42", &files)[0].0, 42);
    }
}
