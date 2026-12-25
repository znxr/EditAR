use super::*;

const MOST: usize = 4;

pub(super) struct Pane {
    pub items: Vec<Item>,
    pub active: usize,
    pub pinned: usize,
    pub tabs: ScrollHandle,
    pub glide: Option<Instant>,
}

#[derive(Clone, Copy)]
pub(super) struct Shown<'a> {
    pub items: &'a [Item],
    pub active: usize,
    pub pinned: usize,
    pub tabs: &'a ScrollHandle,
    pub at: usize,
    pub current: bool,
}

#[derive(Clone, Copy)]
pub(super) enum Place {
    Whole,
    Tab(usize),
    Edge(bool),
}

#[derive(Clone)]
pub(super) struct DraggedTab {
    pub ix: usize,
    pub title: SharedString,
    pub icon: IconName,
    pub color: Color,
}

impl Render for DraggedTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .font_ui(cx)
            .gap_1p5()
            .px_2()
            .py_1()
            .elevation_1(cx)
            .child(Icon::new(self.icon).size(IconSize::Small).color(self.color))
            .child(Label::new(self.title.clone()).size(LabelSize::Small))
    }
}

pub(super) struct Panes {
    pub others: Vec<Pane>,
    pub at: usize,
    pub stacked: bool,
    pub shares: Vec<f32>,
}

impl Default for Panes {
    fn default() -> Self {
        Self {
            others: Vec::new(),
            at: 0,
            stacked: false,
            shares: vec![1.],
        }
    }
}

impl Workspace {
    pub(super) fn all_items(&self) -> impl Iterator<Item = &Item> {
        let others = self.panes.others.iter().flat_map(|pane| &pane.items);
        self.items.iter().chain(others)
    }

    pub(super) fn is_split(&self) -> bool {
        !self.panes.others.is_empty()
    }

    fn pane_count(&self) -> usize {
        self.panes.others.len() + 1
    }

    pub(super) fn shown_pane(&self, ix: usize) -> Shown<'_> {
        if ix == self.panes.at {
            return Shown {
                items: &self.items,
                active: self.active,
                pinned: self.pinned,
                tabs: &self.tabs,
                at: ix,
                current: true,
            };
        }
        let pane = &self.panes.others[ix - (ix > self.panes.at) as usize];
        Shown {
            items: &pane.items,
            active: pane.active,
            pinned: pane.pinned,
            tabs: &pane.tabs,
            at: ix,
            current: false,
        }
    }

    fn swap_with(&mut self, pane: &mut Pane) {
        std::mem::swap(&mut self.items, &mut pane.items);
        std::mem::swap(&mut self.active, &mut pane.active);
        std::mem::swap(&mut self.pinned, &mut pane.pinned);
        std::mem::swap(&mut self.tabs, &mut pane.tabs);
        std::mem::swap(&mut self.tab_glide, &mut pane.glide);
    }

    pub(super) fn turn_to_pane(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.panes.at;
        if ix == at || ix >= self.pane_count() {
            return;
        }
        let mut pane = self.panes.others.remove(ix - (ix > at) as usize);
        self.swap_with(&mut pane);
        self.panes.others.insert(at - (at > ix) as usize, pane);
        self.panes.at = ix;
        self.activate(self.active, window, cx);
    }

    pub(super) fn add_pane(&mut self) {
        let mut pane = Pane {
            items: Vec::new(),
            active: 0,
            pinned: 0,
            tabs: ScrollHandle::new(),
            glide: None,
        };
        self.swap_with(&mut pane);
        let at = self.panes.at;
        self.panes.others.insert(at, pane);
        let count = self.pane_count();
        self.panes.shares = vec![1. / count as f32; count];
        self.panes.at = at + 1;
    }

    pub(super) fn drop_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.panes.at;
        let next = at.saturating_sub(1);
        let mut pane = self.panes.others.remove(next);
        self.swap_with(&mut pane);
        let share = self.panes.shares.remove(at);
        self.panes.shares[next] += share;
        self.panes.at = next;
        self.activate(self.active, window, cx);
    }

    pub(super) fn split(&mut self, stacked: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.pane_count() >= MOST {
            return self.toast(format!("{MOST} groups is the most"), false, cx);
        }
        let Some(item) = self.items.get(self.active).cloned() else {
            return self.toast("Open a file first", false, cx);
        };
        self.panes.stacked = stacked;
        if let Item::Editor(editor) = &item
            && let Some(path) = editor.read(cx).path.clone()
        {
            let twin = self.build_editor(path, "", cx);
            twin.update(cx, |twin, cx| twin.copy_from(editor, cx));
            self.add_pane();
            return self.add_editor(twin, window, cx);
        }
        self.send_to_pane(true, None, window, cx);
    }

    pub(super) fn drop_tab(
        &mut self,
        tab: usize,
        to: usize,
        place: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if tab >= self.items.len() {
            return;
        }
        if let Place::Edge(stacked) = place {
            if self.pane_count() >= MOST {
                return self.toast(format!("{MOST} groups is the most"), false, cx);
            }
            if self.items.len() > 1 || self.is_split() {
                self.panes.stacked = stacked;
            }
            self.activate(tab, window, cx);
            return self.send_to_pane(true, Some(to), window, cx);
        }
        let mut from = tab;
        if to != self.panes.at {
            self.activate(tab, window, cx);
            self.send_to_pane(false, Some(to), window, cx);
            from = self.active;
        }
        if let Place::Tab(spot) = place {
            let (first, last) = self.tab_limits(from);
            self.move_tab(from, spot.clamp(first, last), cx);
        }
    }

    pub(super) fn go_beside(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_split() {
            self.turn_to_pane((self.panes.at + 1) % self.pane_count(), window, cx);
        } else if self.active_path(cx).as_deref() == Some(path) {
            self.split(false, window, cx);
        } else {
            self.panes.stacked = false;
            self.add_pane();
        }
    }

    pub(super) fn send_to_pane(
        &mut self,
        fresh: bool,
        to: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.items.is_empty() || self.items.len() == 1 && !self.is_split() {
            return self.toast("Open another file first", false, cx);
        }
        let item = self.items.remove(self.active);
        self.pinned -= (self.active < self.pinned) as usize;
        self.active = self.active.min(self.items.len().saturating_sub(1));
        let (mut from, emptied) = (self.panes.at, self.items.is_empty());
        if fresh || !self.is_split() {
            self.turn_to_pane(to.unwrap_or(from), window, cx);
            self.add_pane();
            from += (self.panes.at <= from) as usize;
        } else {
            let next = (from + 1) % self.pane_count();
            self.turn_to_pane(to.unwrap_or(next), window, cx);
        }
        let path = item.path(cx);
        let same = self
            .items
            .iter()
            .position(|other| path.is_some() && other.path(cx) == path);
        match same {
            Some(ix) => self.activate(ix, window, cx),
            None => self.add(item, window, cx),
        }
        if emptied {
            let to = self.panes.at;
            self.turn_to_pane(from, window, cx);
            self.drop_pane(window, cx);
            let to = to - (to > from) as usize;
            self.turn_to_pane(to, window, cx);
        }
    }

    pub(super) fn step_pane(&mut self, by: usize, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.pane_count();
        self.turn_to_pane((self.panes.at + by) % count, window, cx);
    }

    pub(super) fn join_panes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        while self.is_split() {
            let paths: Vec<_> = self.items.iter().map(|item| item.path(cx)).collect();
            let mut pane = self.panes.others.remove(0);
            for item in std::mem::take(&mut pane.items) {
                let path = item.path(cx);
                if path.is_some() && paths.contains(&path) {
                    if let Item::Editor(editor) = &item {
                        self.subscriptions.remove(&editor.entity_id());
                    }
                } else {
                    self.items.push(item);
                }
            }
        }
        self.panes = Panes::default();
        self.activate(self.active, window, cx);
    }

    pub(super) fn restore_panes(
        &mut self,
        session: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let own = [session.clone()];
        let saved = session["panes"].as_array().map_or(&own[..], Vec::as_slice);
        let number = |value: &Value| value.as_u64().unwrap_or(0) as usize;
        for pane in saved.iter().take(MOST) {
            let files: Vec<_> = crate::language::lsp::strings(&pane["tabs"])
                .unwrap_or_default()
                .into_iter()
                .map(PathBuf::from)
                .enumerate()
                .filter(|(_, file)| file.is_file())
                .collect();
            if files.is_empty() {
                continue;
            }
            if !self.items.is_empty() {
                self.add_pane();
            }
            for (at, file) in files {
                if !history::is_draft(&file) {
                    self.open(file, None, window, cx);
                } else if let Some(draft) = history::read_draft(file) {
                    self.bring(&draft, window, cx);
                }
                self.pinned += (at < number(&pane["pinned"])) as usize;
            }
            self.pinned = self.pinned.min(self.items.len());
            self.activate(number(&pane["active"]), window, cx);
        }
        self.panes.stacked = session["stacked"] == true;
        let shares: Vec<f32> = session["shares"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|one| Some(one.as_f64()? as f32))
            .collect();
        let whole = (shares.iter().sum::<f32>() - 1.).abs() < 0.02;
        if whole && shares.len() == self.panes.shares.len() && shares.iter().all(|one| *one > 0.) {
            self.panes.shares = shares;
        }
        self.turn_to_pane(number(&session["at"]), window, cx);
    }

    pub(super) fn has_twin(&self, editor: &Entity<Editor>, cx: &App) -> bool {
        self.twins(editor, cx).next().is_some()
    }

    pub(super) fn twin_of(
        &self,
        editor: &Option<Entity<Editor>>,
        cx: &App,
    ) -> Option<Entity<Editor>> {
        self.twins(editor.as_ref()?, cx).next()
    }

    fn twins<'a>(
        &'a self,
        editor: &'a Entity<Editor>,
        cx: &'a App,
    ) -> impl Iterator<Item = Entity<Editor>> + 'a {
        let path = editor.read(cx).path.clone();
        self.editors()
            .into_iter()
            .filter(move |other| other != editor && path.is_some() && other.read(cx).path == path)
    }

    pub(super) fn mirror(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        if !self.is_split() {
            return;
        }
        let twins: Vec<_> = self.twins(editor, cx).collect();
        for twin in twins {
            twin.update(cx, |twin, cx| twin.mirror(editor, cx));
        }
    }

    pub(super) fn render_drop_zones(&self, at: usize, cx: &mut Context<Self>) -> AnyElement {
        let shade = cx.theme().colors.accent.opacity(0.18);
        let (split, stacked) = (self.is_split(), self.panes.stacked);
        let zone = |id: &'static str, place: Place| {
            div()
                .id(id)
                .absolute()
                .drag_over::<DraggedTab>(move |style, _, _, _| style.bg(shade))
                .on_drop(cx.listener(move |this, tab: &DraggedTab, window, cx| {
                    this.drop_tab(tab.ix, at, place, window, cx)
                }))
        };
        div()
            .absolute()
            .inset_0()
            .child(
                zone("drop-whole", Place::Whole)
                    .top_0()
                    .left_0()
                    .w(relative(if split && stacked { 1. } else { 0.75 }))
                    .h(relative(if split && !stacked { 1. } else { 0.75 })),
            )
            .when(!split || !stacked, |this| {
                this.child(
                    zone("drop-right", Place::Edge(false))
                        .top_0()
                        .right_0()
                        .w(relative(0.25))
                        .h_full(),
                )
            })
            .when(!split || stacked, |this| {
                this.child(
                    zone("drop-down", Place::Edge(true))
                        .bottom_0()
                        .left_0()
                        .w(relative(if split { 1. } else { 0.75 }))
                        .h(relative(0.25)),
                )
            })
            .into_any_element()
    }

    pub(super) fn render_panes(&self, cx: &mut Context<Self>) -> AnyElement {
        if !self.is_split() || self.calm.is_some() {
            return self.render_center(self.shown_pane(self.panes.at), cx);
        }
        let stacked = self.panes.stacked;
        let colors = cx.theme().colors;
        let mut before = 0.;
        div()
            .id("panes")
            .flex()
            .when(stacked, |this| this.flex_col())
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<DraggedResize>, _, cx| {
                    let dragged = event.drag(cx).id.clone();
                    let Some(ix) = dragged
                        .strip_prefix("pane-")
                        .and_then(|ix| ix.parse::<usize>().ok())
                        .filter(|ix| (1..this.panes.shares.len()).contains(ix))
                    else {
                        return;
                    };
                    let (at, bounds) = (event.event.position, event.bounds);
                    let place = if stacked {
                        (at.y - bounds.top()) / bounds.size.height
                    } else {
                        (at.x - bounds.left()) / bounds.size.width
                    };
                    let shares = &mut this.panes.shares;
                    let start: f32 = shares[..ix - 1].iter().sum();
                    let both = shares[ix - 1] + shares[ix];
                    let least = (both / 2.).min(0.12);
                    shares[ix - 1] = (place - start).clamp(least, both - least);
                    shares[ix] = both - shares[ix - 1];
                    cx.notify();
                }),
            )
            .children((0..self.pane_count()).map(|ix| {
                let share = self.panes.shares[ix];
                before += share;
                let shown = self.shown_pane(ix);
                div()
                    .id(("pane", ix))
                    .relative()
                    .flex()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .map(|this| {
                        if stacked {
                            this.w_full().h(relative(share))
                        } else {
                            this.h_full().w(relative(share))
                        }
                    })
                    .when(ix > 0 && stacked, |this| this.border_t_1())
                    .when(ix > 0 && !stacked, |this| this.border_l_1())
                    .border_color(colors.border)
                    .capture_any_mouse_down(
                        cx.listener(move |this, _, window, cx| this.turn_to_pane(ix, window, cx)),
                    )
                    .child(self.render_center(shown, cx))
                    .when(ix > 0, |this| {
                        let id = SharedString::from(format!("pane-{ix}"));
                        let handle = if stacked {
                            ResizeHandle::horizontal(id)
                        } else {
                            ResizeHandle::vertical(id)
                        };
                        let weak = cx.weak_entity();
                        this.child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .map(|this| {
                                    if stacked {
                                        this.w_full()
                                    } else {
                                        this.h_full()
                                    }
                                })
                                .child(handle.on_reset(move |_, cx| {
                                    weak.update(cx, |this, cx| {
                                        let count = this.panes.shares.len();
                                        this.panes.shares = vec![1. / count as f32; count];
                                        cx.notify();
                                    })
                                    .ok();
                                })),
                        )
                    })
            }))
            .into_any_element()
    }
}
