use super::*;
use crate::editor::excerpts;

const FEW: usize = 40;
const BESIDE: Pixels = px(300.);
const USUAL: Pixels = px(160.);

impl Workspace {
    pub(super) fn add_editor(
        &mut self,
        editor: Entity<Editor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let subscription = cx.subscribe_in(&editor, window, Self::editor_event);
        self.subscriptions.insert(editor.entity_id(), subscription);
        self.add(Item::Editor(editor), window, cx);
    }

    pub(super) fn add(&mut self, item: Item, window: &mut Window, cx: &mut Context<Self>) {
        let at = (self.active + 1).min(self.items.len()).max(self.pinned);
        self.items.insert(at, item);
        self.activate(at, window, cx);
    }

    pub fn step_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(before) = self.active.checked_sub(1) {
            self.activate(before, window, cx);
        }
    }

    pub fn activate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.items.get(ix).cloned() else {
            return;
        };
        if self.active != ix {
            self.save_on_leave(cx);
            self.note(cx);
        }
        self.turn_to_item(&item, window, cx);
        self.problems
            .update(cx, |problems, cx| problems.set_current(item.path(cx), cx));
        self.active = ix;
        self.tab_glide = Some(Instant::now());
        window.focus(&item.focus(cx));
        if let Some(path) = item.path(cx) {
            self.pilot_seen(&path, cx);
            self.recent.retain(|recent| *recent != path);
            self.recent.push_front(path.clone());
        }
        let shown = match &item {
            Item::Diff(view) => Some(view.read(cx).path.clone()),
            item => item.path(cx),
        };
        self.explorer
            .update(cx, |explorer, cx| explorer.follow(shown, false, cx));
        if let Item::Editor(editor) = &item {
            editor.update(cx, |editor, cx| editor.blink(cx));
        }
        self.settling = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            this.update(cx, |this, cx| this.catch_up(cx)).ok();
        }));
        cx.notify();
    }

    pub(super) fn catch_up(&mut self, cx: &mut Context<Self>) {
        if self.settling.take().is_some() {
            if settings::flag("explorer_reveal", cx) {
                self.explorer
                    .update(cx, |explorer, cx| explorer.show_open(cx));
            }
            self.remember(cx);
            self.find_runs(cx);
            cx.notify();
        }
    }

    fn tab_width(&self, item: &Item) -> Pixels {
        let widths = self.tab_widths.borrow();
        widths.get(&item.id()).copied().unwrap_or(USUAL)
    }

    pub(super) fn save_on_leave(&mut self, cx: &mut Context<Self>) {
        if settings::text("auto_save", cx) == "On focus change" {
            for editor in self.editors() {
                editor.update(cx, |editor, cx| editor.autosave(cx));
            }
        }
    }

    pub(super) fn glide_tabs(&mut self, window: &mut Window) {
        let Some(last) = self.tab_glide else {
            return;
        };
        let (view, offset) = (self.tabs.bounds(), self.tabs.offset());
        let Some(item) = self.items.get(self.active) else {
            return;
        };
        let width = self.tab_width(item);
        let before = self.items[..self.active].iter();
        let peek = px(48.).min((view.size.width - width).max(px(0.)) / 2.);
        let most = self.tabs.max_offset().width;
        let start = before.fold(px(0.), |sum, item| sum + self.tab_width(item));
        let target = if start + offset.x < peek {
            (peek - start).clamp(-most, px(0.))
        } else if start + width + offset.x > view.size.width - peek {
            (view.size.width - peek - start - width).clamp(-most, px(0.))
        } else {
            offset.x
        };
        let next = target + (offset.x - target) * (-last.elapsed().as_secs_f32() / 0.06).exp();
        if (next - target).abs() < px(0.5) {
            self.tabs.set_offset(gpui::point(target, offset.y));
            self.tab_glide = None;
        } else {
            self.tabs.set_offset(gpui::point(next, offset.y));
            self.tab_glide = Some(Instant::now());
        }
        window.request_animation_frame();
    }

    pub(super) fn remember(&self, cx: &App) {
        let Some((first, others)) = self.folders.split_first() else {
            return;
        };
        let folders: Vec<_> = others.iter().map(|folder| folder.root.clone()).collect();
        let panes: Vec<_> = (0..=self.panes.others.len())
            .map(|ix| {
                let pane = self.shown_pane(ix);
                let place = |item: &Item| match item {
                    Item::Editor(editor)
                        if editor.read(cx).path.is_none()
                            && editor.read(cx).unsaved()
                            && history::can_hold(editor.read(cx)) =>
                    {
                        Some(history::draft_file(editor, cx))
                    }
                    item => item.path(cx),
                };
                let paths: Vec<_> = pane.items.iter().map(place).collect();
                let active = paths.iter().take(pane.active).flatten().count();
                let pinned = paths.iter().take(pane.pinned).flatten().count();
                let tabs: Vec<_> = paths.into_iter().flatten().collect();
                json!({ "tabs": tabs, "active": active, "pinned": pinned })
            })
            .collect();
        let root = first.root.to_string_lossy().into_owned();
        settings::update_state(|state| {
            if !state["sessions"].is_object() {
                state["sessions"] = json!({});
            }
            state["sessions"][root] = json!({ "panes": panes, "at": self.panes.at, "stacked": self.panes.stacked, "shares": self.panes.shares, "folders": folders });
        });
    }

    pub(super) fn new_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editor = cx.new(|cx| Editor::new(None, "", None, self.git.clone(), cx));
        self.add_editor(editor, window, cx);
    }

    pub(super) fn save(
        &mut self,
        editor: &Entity<Editor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let peek = editor.read(cx).peek.as_ref().map(|peek| peek.view.clone());
        let peek = peek.filter(|view| view.focus_handle(cx).contains_focused(window, cx));
        if let Some(results) = peek
            .as_ref()
            .or(Some(editor).filter(|editor| editor.read(cx).results.is_some()))
        {
            return self.save_results(results, cx);
        }
        if editor.read(cx).path.is_none() {
            self.save_as(editor.clone(), window, cx);
            return;
        }
        if !editor.read(cx).changed_on_disk() {
            editor.update(cx, |editor, cx| editor.save(cx));
            return;
        }
        let title = editor.read(cx).title.clone();
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("“{title}” changed on disk since you opened it"),
            Some("Saving replaces the version on disk with yours."),
            &["Overwrite", "Cancel"],
            cx,
        );
        let editor = editor.clone();
        cx.spawn(async move |_, cx| {
            if answer.await == Ok(0) {
                editor.update(cx, |editor, cx| editor.save(cx)).ok();
            }
        })
        .detach();
    }

    pub(super) fn save_results(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        let (mut saved, mut kept, mut failed) = (Vec::new(), 0, Vec::new());
        for (path, parts) in editor.read(cx).changed_results() {
            let open = self.editor_for(&path, cx);
            let stale = open
                .as_ref()
                .is_some_and(|open| open.read(cx).changed_on_disk());
            let text = match &open {
                Some(open) => Some(open.read(cx).buffer.rope.to_string()),
                None => std::fs::read_to_string(&path).ok(),
            };
            let new = text
                .as_ref()
                .filter(|_| !stale)
                .and_then(|text| excerpts::put(text, &parts));
            let done = match (new, open) {
                (Some(new), Some(open)) => {
                    let dirty = open.read(cx).buffer.is_dirty();
                    kept += dirty as usize;
                    open.update(cx, |open, cx| {
                        open.buffer.replace_all(&new);
                        open.edited(cx);
                        if !dirty {
                            open.write(cx);
                        }
                        dirty || !open.buffer.is_dirty()
                    })
                }
                (Some(new), None) => {
                    let done = std::fs::write(&path, &new).is_ok();
                    if done {
                        history::keep(&path, text, new, cx);
                    }
                    done
                }
                _ => false,
            };
            if done {
                saved.push(path);
            } else {
                failed.push(
                    path.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                );
            }
        }
        editor.update(cx, |editor, cx| {
            editor.results_saved(&saved);
            if failed.is_empty() {
                editor.buffer.mark_saved();
            }
            cx.notify();
        });
        self.git.update(cx, |git, cx| git.refresh(cx));
        let count = |count: usize| match count {
            1 => "1 file".to_string(),
            _ => format!("{count} files"),
        };
        if !failed.is_empty() {
            failed.truncate(4);
            let names = failed.join(", ");
            let text =
                format!("Not saved, they changed since the search or can't be written: {names}");
            self.toast(text, true, cx);
        } else if kept > 0 {
            let text = format!(
                "{} had other unsaved changes, save them in their own tab",
                count(kept)
            );
            self.toast(text, false, cx);
        } else if !saved.is_empty() {
            self.toast(format!("Saved in {}", count(saved.len())), false, cx);
        }
    }

    pub(super) fn edit_results(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((title, mut files, pattern)) = self.search.read(cx).wanted(cx) else {
            self.toast("Search for something first", false, cx);
            return self.reveal_panel(Panel::Search, window, cx);
        };
        for file in &mut files {
            file.text = self.text_of(&file.path, cx);
        }
        let (git, with) = (self.git.clone(), self.search.read(cx).change(cx));
        let finder = pattern.clone();
        let work = cx.background_spawn(async move {
            excerpts::gather(files, excerpts::AROUND, |path, text| {
                finder.find(path, text)
            })
        });
        cx.spawn_in(window, async move |this, cx| {
            let page = work.await;
            this.update_in(cx, |this, window, cx| {
                let count = page.found.len();
                if count == 0 {
                    return this.toast("Nothing found", false, cx);
                }
                let editor = cx.new(|cx| Editor::for_results(title, page, git, cx));
                this.add_editor(editor.clone(), window, cx);
                if let Some(with) = with {
                    let changed = editor.update(cx, |editor, cx| {
                        editor.change_results(|path, old| pattern.change(path, old, &with), cx)
                    });
                    let text = format!(
                        "{changed} places changed here: look at them and save to write every file"
                    );
                    return this.toast(text, false, cx);
                }
                let most = if count == excerpts::MOST { "first " } else { "" };
                let text = format!(
                    "{most}{count} matches selected: type to change them together, save to write every file"
                );
                this.toast(text, false, cx);
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn show_peek(
        &mut self,
        host: &Entity<Editor>,
        (title, at): (String, usize),
        found: &[Value],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut places: Vec<(PathBuf, Vec<Value>)> = Vec::new();
        for (path, range) in found.iter().filter_map(editor::location) {
            match places.iter_mut().find(|(other, _)| *other == path) {
                Some((_, ranges)) => ranges.push(range),
                None => places.push((path, vec![range])),
            }
        }
        let files = places.iter().map(|(path, _)| excerpts::Wanted {
            path: path.clone(),
            label: self.shown(path),
            text: self.text_of(path, cx),
        });
        let files: Vec<_> = files.collect();
        let first = files
            .first()
            .map_or(String::new(), |file| file.label.clone());
        let around = if found.len() == 1 { 2000 } else { 4 };
        let work = cx.background_spawn(async move {
            excerpts::gather(files, around, |path, text| {
                let mut buffer = editor::buffer::Buffer::new("", Lang::for_path("".as_ref()));
                buffer.rope = text.into();
                let ranges = places.iter().filter(|(other, _)| other == path);
                let ranges = ranges.flat_map(|(_, ranges)| ranges);
                let mut hits: Vec<_> = ranges.map(|range| buffer.lsp_range(range)).collect();
                hits.sort_by_key(|hit| (hit.start, hit.end));
                hits.dedup();
                hits
            })
        });
        let (host, git) = (host.downgrade(), self.git.clone());
        cx.spawn_in(window, async move |this, cx| {
            let page = work.await;
            this.update_in(cx, |_, window, cx| {
                if page.found.is_empty() {
                    return;
                }
                let title = match page.found.len() {
                    1 => format!("{title} · {first}"),
                    count => format!("{title} · {count}"),
                };
                let view = cx.new(|cx| Editor::for_peek(page, git, cx));
                let events = cx.subscribe_in(&view, window, Self::editor_event);
                host.update(cx, |host, cx| {
                    host.show_peek((title.into(), at), view, events, window, cx)
                })
                .ok();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn save_as(
        &mut self,
        editor: Entity<Editor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if editor.read(cx).results.is_some() {
            return self.save_results(&editor, cx);
        }
        let folder = self
            .root
            .as_ref()
            .map_or(PathBuf::from("/"), |root| root.to_path_buf());
        let picked = cx.prompt_for_new_path(&folder, None);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(path))) = picked.await {
                this.update(cx, |this, cx| {
                    this.drop_draft(&editor, cx);
                    let place = this
                        .owner_of(&path)
                        .map(|folder| (folder.lsp.clone(), folder.git.clone()))
                        .or(this.lsp.clone().map(|lsp| (lsp, this.git.clone())));
                    editor.update(cx, |editor, cx| {
                        if let Some((lsp, git)) = place {
                            editor.follow(lsp, git, cx);
                        }
                        editor.set_path(path, cx);
                        editor.write(cx);
                    });
                    this.remember(cx);
                })
                .ok();
            }
        })
        .detach();
    }

    pub(super) fn close(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.items.get(ix).cloned() else {
            return;
        };
        if let Item::Editor(editor) = &item
            && editor
                .read(cx)
                .peek
                .as_ref()
                .is_some_and(|peek| peek.view.read(cx).buffer.is_dirty())
        {
            editor.update(cx, |editor, cx| editor.leave_peek(true, window, cx));
            return self.toast(
                "The peek has changes to save, it is in its own tab now",
                false,
                cx,
            );
        }
        let dirty = match &item {
            Item::Editor(editor) if editor.read(cx).unsaved() && !self.has_twin(editor, cx) => {
                Some(editor.clone())
            }
            _ => None,
        };
        let Some(editor) = dirty else {
            self.remove(ix, window, cx);
            return;
        };
        let title = editor.read(cx).title.clone();
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("Save the changes to “{title}”?"),
            Some("Your changes are lost if you don't save them."),
            &["Save", "Don't save", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            this.update_in(cx, |this, window, cx| {
                match answer {
                    Ok(0) if editor.read(cx).results.is_some() => this.save_results(&editor, cx),
                    Ok(0) if editor.read(cx).path.is_none() => {
                        return this.save_as(editor.clone(), window, cx);
                    }
                    Ok(0) if editor.read(cx).changed_on_disk() => {
                        return this.save(&editor, window, cx);
                    }
                    Ok(0) => editor.update(cx, |editor, cx| editor.write(cx)),
                    Ok(1) => {}
                    _ => return,
                }
                if answer == Ok(0) && editor.read(cx).buffer.is_dirty() {
                    return;
                }
                let at = this
                    .items
                    .iter()
                    .position(|item| matches!(item, Item::Editor(other) if *other == editor));
                if let Some(ix) = at {
                    this.remove(ix, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn remove(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let item = self.items.remove(ix);
        self.tab_widths.borrow_mut().remove(&item.id());
        if let Item::Editor(editor) = &item
            && self.has_twin(editor, cx)
        {
            self.subscriptions.remove(&editor.entity_id());
        } else if let Item::Editor(editor) = &item {
            editor.read(cx).path.iter().for_each(|path| {
                self.closed.push(path.clone());
                self.waiters.remove(path);
            });
            editor.update(cx, |editor, cx| {
                editor.close_in_lsp(cx);
                if let Some(map) = editor.map.take() {
                    figures::discard(map.image, cx);
                }
            });
            self.subscriptions.remove(&editor.entity_id());
            self.drop_draft(editor, cx);
        }
        if let Item::Image(view) = &item {
            view.update(cx, |view, cx| view.release(cx));
            self.subscriptions.remove(&view.entity_id());
        }
        if self.active > ix || self.active >= self.items.len() {
            self.active = self.active.saturating_sub(1);
        }
        self.pinned -= (ix < self.pinned) as usize;
        if self.items.is_empty() && self.is_split() {
            self.drop_pane(window, cx);
        } else if self.items.is_empty() {
            window.focus(&self.focus);
            self.explorer
                .update(cx, |explorer, cx| explorer.follow(None, false, cx));
            self.remember(cx);
            self.find_runs(cx);
            cx.notify();
        } else {
            self.activate(self.active, window, cx);
        }
    }

    pub(super) fn close_many(
        &mut self,
        keep: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for ix in (self.pinned..self.items.len())
            .rev()
            .filter(|ix| Some(*ix) != keep)
        {
            self.close(ix, window, cx);
        }
    }

    pub(super) fn move_tab(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if from == to || from.max(to) >= self.items.len() {
            return;
        }
        let item = self.items.remove(from);
        self.items.insert(to, item);
        self.active = match self.active {
            active if active == from => to,
            active if from < active && active <= to => active - 1,
            active if to <= active && active < from => active + 1,
            active => active,
        };
        self.tab_glide = Some(Instant::now());
        self.remember(cx);
        cx.notify();
    }

    pub(super) fn shift_tab(&mut self, by: isize, cx: &mut Context<Self>) {
        let (first, last) = self.tab_limits(self.active);
        self.move_tab(
            self.active,
            self.active.saturating_add_signed(by).clamp(first, last),
            cx,
        );
    }

    pub(super) fn tab_limits(&self, ix: usize) -> (usize, usize) {
        if ix < self.pinned {
            (0, self.pinned - 1)
        } else {
            (
                self.pinned,
                self.items.len().saturating_sub(1).max(self.pinned),
            )
        }
    }

    pub(super) fn pin_tab(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix >= self.items.len() {
            return;
        }
        if ix < self.pinned {
            self.pinned -= 1;
            self.move_tab(ix, self.pinned, cx);
        } else {
            self.move_tab(ix, self.pinned, cx);
            self.pinned += 1;
        }
        self.remember(cx);
        cx.notify();
    }

    pub(super) fn render_tab_bar(&self, pane: panes::Shown, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        let choice = pane
            .items
            .get(pane.active)
            .and_then(|item| Self::view_choice(item, cx))
            .map(|(name, on)| {
                h_flex().flex_none().h_full().px_2().child(
                    SegmentedControl::new("view-choice")
                        .option(name, None)
                        .option("Text", None)
                        .selected(!on as usize)
                        .size(ButtonSize::Compact)
                        .on_select(move |ix, window, cx| {
                            if (ix == 0) != on {
                                window.dispatch_action(ToggleView.boxed_clone(), cx);
                            }
                        }),
                )
            });
        h_flex()
            .flex_none()
            .h(ui::toolbar_height(cx))
            .w_full()
            .bg(colors.tab_bar)
            .border_b_1()
            .border_color(colors.border_variant)
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(self.render_tabs(pane, cx))
                    .child(
                        h_flex().flex_none().px_1().child(
                            IconButton::new("new-file", IconName::Plus)
                                .size(ButtonSize::Compact)
                                .tooltip_with_action("New file", &NewFile, cx)
                                .on_click(|_, window, cx| {
                                    window.dispatch_action(NewFile.boxed_clone(), cx)
                                }),
                        ),
                    ),
            )
            .children(choice)
            .when(
                matches!(pane.items.get(pane.active), Some(Item::Editor(_))),
                |this| {
                    this.child(
                        h_flex().flex_none().px_1().child(
                            IconButton::new("split-editor", IconName::Columns2)
                                .size(ButtonSize::Compact)
                                .tooltip_with_action("Split to the right", &SplitEditorRight, cx)
                                .on_click(|_, window, cx| {
                                    window.dispatch_action(SplitEditorRight.boxed_clone(), cx)
                                }),
                        ),
                    )
                },
            )
            .into_any_element()
    }

    pub(super) fn render_tabs(&self, pane: panes::Shown, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        let titles: Vec<_> = pane.items.iter().map(|item| item.title(cx)).collect();
        let mut names: HashMap<&str, usize> = HashMap::new();
        for (title, ..) in &titles {
            *names.entry(title).or_default() += 1;
        }
        let (mut shown, mut gaps) = (0..titles.len(), [px(0.); 2]);
        if titles.len() > FEW {
            let left = -pane.tabs.offset().x - BESIDE;
            let view = pane.tabs.bounds().size.width.max(px(800.));
            let right = left + view + BESIDE * 2.;
            let (mut at, mut first, mut last) = (px(0.), None, 0);
            for (ix, item) in pane.items.iter().enumerate() {
                let end = at + self.tab_width(item);
                if end < left {
                    gaps[0] = end;
                } else if at <= right {
                    first.get_or_insert(ix);
                    (last, gaps[1]) = (ix + 1, end);
                }
                at = end;
            }
            gaps[1] = at - gaps[1];
            shown = first.unwrap_or(0)..last;
        }
        let gap = |width: Pixels| (width > px(0.)).then(|| div().flex_none().h_full().w(width));
        let strip =
            h_flex()
                .id("tab-bar")
                .h_full()
                .overflow_x_scroll()
                .track_scroll(pane.tabs)
                .on_scroll_wheel(cx.listener(|this, _, _, _| this.tab_glide = None))
                .children(gap(gaps[0]))
                .children(shown.map(|ix| {
                    let (item, (title, icon, color)) = (&pane.items[ix], &titles[ix]);
                    let dirty =
                        matches!(item, Item::Editor(editor) if editor.read(cx).buffer.is_dirty());
                    let twin = names[title.as_ref()] > 1;
                    let place = match item {
                        Item::Diff(view) => Some(view.read(cx).path.clone()),
                        item => item.path(cx),
                    };
                    let folder = place.filter(|_| twin).and_then(|path| {
                        Some(path.parent()?.file_name()?.to_string_lossy().into_owned())
                    });
                    let label =
                        folder.map_or(title.clone(), |folder| format!("{title} · {folder}").into());
                    let dragged = panes::DraggedTab {
                        ix,
                        title: title.clone(),
                        icon: *icon,
                        color: *color,
                    };
                    let (at, accent) = (pane.at, colors.element_selected);
                    let (widths, id) = (self.tab_widths.clone(), item.id());
                    let measure = canvas(
                        move |bounds, _, _| widths.borrow_mut().insert(id, bounds.size.width),
                        |_, _, _, _| {},
                    );
                    div()
                        .id(("tab-slot", ix))
                        .relative()
                        .child(measure.absolute().size_full())
                        .h_full()
                        .flex_none()
                        .on_drag(dragged, |tab, _, _, cx| cx.new(|_| tab.clone()))
                        .drag_over::<panes::DraggedTab>(move |style, _, _, _| style.bg(accent))
                        .on_drop(
                            cx.listener(move |this, tab: &panes::DraggedTab, window, cx| {
                                this.drop_tab(tab.ix, at, panes::Place::Tab(ix), window, cx)
                            }),
                        )
                        .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                        .on_mouse_up(
                            MouseButton::Middle,
                            cx.listener(move |this, _, window, cx| {
                                if ix >= this.pinned {
                                    this.close(ix, window, cx)
                                }
                            }),
                        )
                        .child(
                            Tab::new(("tab", ix), label)
                                .icon(*icon, *color)
                                .active(ix == pane.active)
                                .quiet(!pane.current)
                                .dirty(dirty)
                                .worker(
                                    self.pilot_badge(
                                        item.path(cx)
                                            .as_deref()
                                            .filter(|_| matches!(item, Item::Editor(_))),
                                        cx,
                                    ),
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.activate(ix, window, cx)
                                }))
                                .pinned(ix < pane.pinned)
                                .on_close(cx.listener(move |this, _, window, cx| {
                                    if ix < this.pinned {
                                        this.pin_tab(ix, cx)
                                    } else {
                                        this.close(ix, window, cx)
                                    }
                                }))
                                .context_menu(move |menu, window, cx| {
                                    let workspace = window.root::<Workspace>().flatten();
                                    let path = workspace.as_ref().and_then(|workspace| {
                                        workspace.read(cx).items.get(ix)?.path(cx)
                                    });
                                    let found = workspace.as_ref().and_then(|workspace| {
                                        Some(actions::for_file(
                                            path.as_ref()?,
                                            workspace.read(cx).root.as_deref()?,
                                            cx,
                                        ))
                                    });
                                    let run = |run: fn(
                                        &mut Workspace,
                                        usize,
                                        &mut Window,
                                        &mut Context<Workspace>,
                                    )| {
                                        move |window: &mut Window, cx: &mut App| {
                                            act(window, cx, move |this, window, cx| {
                                                run(this, ix, window, cx)
                                            })
                                        }
                                    };
                                    let shown = path.clone();
                                    let menu = match (&found, &shown) {
                                        (Some(found), Some(_)) => actions::add_to_menu(menu, found),
                                        _ => menu,
                                    };
                                    let menu = menu
                                        .entry(
                                            "Close",
                                            Some(IconName::Close),
                                            run(|this, ix, window, cx| this.close(ix, window, cx)),
                                        )
                                        .entry(
                                            "Close others",
                                            None,
                                            run(|this, ix, window, cx| {
                                                this.close_many(Some(ix), window, cx)
                                            }),
                                        )
                                        .entry(
                                            "Close all",
                                            None,
                                            run(|this, _, window, cx| {
                                                this.close_many(None, window, cx)
                                            }),
                                        );
                                    let (pinned, (first, last)) =
                                        workspace.as_ref().map_or((false, (ix, ix)), |workspace| {
                                            (
                                                ix < workspace.read(cx).pinned,
                                                workspace.read(cx).tab_limits(ix),
                                            )
                                        });
                                    let menu = menu.separator().entry(
                                        if pinned { "Unpin" } else { "Pin" },
                                        Some(IconName::Pin),
                                        run(|this, ix, _, cx| this.pin_tab(ix, cx)),
                                    );
                                    let menu = menu
                                        .entry(
                                            "Split right",
                                            Some(IconName::Columns2),
                                            run(|this, ix, window, cx| {
                                                this.activate(ix, window, cx);
                                                this.split(false, window, cx)
                                            }),
                                        )
                                        .entry(
                                            "Split down",
                                            Some(IconName::PanelBottom),
                                            run(|this, ix, window, cx| {
                                                this.activate(ix, window, cx);
                                                this.split(true, window, cx)
                                            }),
                                        );
                                    let menu = if workspace
                                        .as_ref()
                                        .is_some_and(|one| one.read(cx).is_split())
                                    {
                                        menu.entry(
                                            "Move to the next group",
                                            Some(IconName::ArrowLeftRight),
                                            run(|this, ix, window, cx| {
                                                this.activate(ix, window, cx);
                                                this.send_to_pane(false, None, window, cx)
                                            }),
                                        )
                                    } else {
                                        menu
                                    };
                                    let menu = if ix > first {
                                        menu.entry(
                                            "Move to the start",
                                            Some(IconName::ArrowLeft),
                                            run(|this, ix, _, cx| {
                                                this.move_tab(ix, this.tab_limits(ix).0, cx)
                                            }),
                                        )
                                    } else {
                                        menu
                                    };
                                    let menu = if ix < last {
                                        menu.entry(
                                            "Move to the end",
                                            Some(IconName::ArrowRight),
                                            run(|this, ix, _, cx| {
                                                this.move_tab(ix, this.tab_limits(ix).1, cx)
                                            }),
                                        )
                                    } else {
                                        menu
                                    };
                                    let Some(path) = shown else {
                                        return menu;
                                    };
                                    let (copied, revealed, asked) =
                                        (path.clone(), path.clone(), path.clone());
                                    let menu = menu.separator().entry(
                                        "Show in the explorer",
                                        Some(IconName::ListTree),
                                        run(|this, ix, window, cx| {
                                            this.activate(ix, window, cx);
                                            window.dispatch_action(Box::new(RevealActive), cx)
                                        }),
                                    );
                                    let menu = if settings::flag("ai", cx) {
                                        menu.entry(
                                            "Add to chat",
                                            Some(IconName::Sparkles),
                                            move |window, cx| {
                                                let path = asked.clone();
                                                act(window, cx, move |this, window, cx| {
                                                    this.add_to_agent(path, window, cx)
                                                })
                                            },
                                        )
                                    } else {
                                        menu
                                    };
                                    menu.separator()
                                        .entry("Copy path", Some(IconName::Copy), move |_, cx| {
                                            actions::copy(copied.to_string_lossy().into_owned(), cx)
                                        })
                                        .entry(
                                            "Open terminal here",
                                            Some(IconName::Terminal),
                                            move |window, cx| {
                                                let folder = revealed
                                                    .parent()
                                                    .unwrap_or(&revealed)
                                                    .to_path_buf();
                                                act(window, cx, move |this, window, cx| {
                                                    this.open_terminal_at(folder, window, cx)
                                                })
                                            },
                                        )
                                        .entry(
                                            "Show in the file manager",
                                            Some(IconName::FolderOpen),
                                            move |_, _| crate::os::reveal(&path),
                                        )
                                }),
                        )
                }))
                .children(gap(gaps[1]));
        let this = cx.weak_entity();
        div()
            .relative()
            .min_w_0()
            .h_full()
            .child(strip)
            .when(pane.current, |tabs| {
                tabs.child(
                    canvas(
                        move |_, window, cx| {
                            this.update(cx, |this, _| this.glide_tabs(window)).ok()
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .size_0(),
                )
            })
            .into_any_element()
    }
}
