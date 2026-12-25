use super::*;

impl Workspace {
    pub(super) fn close_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let home: Arc<Path> = crate::os::home().into();
        window.set_window_title(ui::NAME);
        self.root = None;
        (self.mate, self.crew) = (None, Vec::new());
        self.lsp = None;
        self.compare_from = None;
        self.refresh_parts(window, cx);
        self.share_folders(cx);
        self.trail.clear();
        self.trail_at = 0;
        settings::enter(None, cx);
        self.docker
            .update(cx, |docker, cx| docker.set_root(None, cx));
        self.terminals
            .update(cx, |terminals, _| terminals.root = home.to_path_buf());
        self.agent.update(cx, |agent, cx| agent.set_root(home, cx));
        self.find_runs(cx);
        cx.refresh_windows();
    }

    pub(super) fn close_other_windows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let own = window.window_handle();
        let others: Vec<_> = cx
            .windows()
            .into_iter()
            .filter(|other| *other != own)
            .filter_map(|other| other.downcast::<Self>())
            .collect();
        if others.is_empty() {
            return self.toast("There are no other windows", false, cx);
        }
        cx.defer(move |cx| {
            for other in others {
                other
                    .update(cx, |this, window, cx| {
                        if this.may_close(window, cx) {
                            window.remove_window()
                        } else {
                            window.activate_window()
                        }
                    })
                    .ok();
            }
        });
    }

    pub fn switch(&mut self, root: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let weak = cx.weak_entity();
        let change = move |window: &mut Window, cx: &mut App| {
            weak.update(cx, |this, cx| {
                this.remember(cx);
                this.pilot.stop();
                for editor in this.editors() {
                    editor.update(cx, |editor, cx| editor.close_in_lsp(cx));
                }
                this.items.clear();
                this.panes = Default::default();
                this.subscriptions.clear();
                this.autosaves.clear();
                this.drafts.clear();
                this.waiters.clear();
                this.closed.clear();
                this.recent.clear();
                for folder in std::mem::take(&mut this.folders) {
                    folder.api.update(cx, |api, cx| api.close(cx));
                }
                this.root = None;
                this.refresh_parts(window, cx);
                this.active = 0;
                window.focus(&this.focus);
                match root {
                    Some(root) => this.open_root(root, window, cx),
                    None => this.close_project(window, cx),
                }
            })
            .ok();
        };
        if !self.agents_busy(cx) {
            self.settle(window, cx, change);
            return;
        }
        let answer = window.prompt(
            PromptLevel::Warning,
            "The agent is still working here",
            Some("Leaving this project stops it."),
            &["Stop and continue", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await == Ok(0) {
                this.update_in(cx, |this, window, cx| this.settle(window, cx, change))
                    .ok();
            }
        })
        .detach();
    }

    pub fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.catch_up(cx);
        let busy = self.terminals.read(cx).busy(cx);
        if busy > 0 {
            let text = if busy == 1 {
                "A terminal is still running something".to_string()
            } else {
                format!("{busy} terminals are still running something")
            };
            let answer = window.prompt(
                PromptLevel::Warning,
                &text,
                Some("Closing the window stops it."),
                &["Close anyway", "Cancel"],
                cx,
            );
            cx.spawn_in(window, async move |this, cx| {
                if answer.await == Ok(0) {
                    this.update_in(cx, |this, window, cx| {
                        this.settle(window, cx, |window, _| window.remove_window())
                    })
                    .ok();
                }
            })
            .detach();
            return false;
        }
        if !self
            .editors()
            .iter()
            .chain(&self.peeks(cx))
            .any(|editor| editor.read(cx).unsaved())
        {
            return true;
        }
        self.settle(window, cx, |window, _| window.remove_window());
        false
    }

    pub(super) fn settle(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Window, &mut App) + 'static,
    ) {
        let keep = settings::flag("keep_unsaved", cx);
        let dirty = self
            .editors()
            .into_iter()
            .filter(|editor| !keep || !self.keeps(editor, cx))
            .chain(self.peeks(cx))
            .filter(|editor| editor.read(cx).unsaved())
            .collect();
        let weak = cx.weak_entity();
        self.settle_these(dirty, window, cx, move |window, cx| {
            if keep {
                weak.update(cx, |this, cx| {
                    this.drafts.clear();
                    this.hold_all(true, cx);
                })
                .ok();
            }
            then(window, cx);
        });
    }

    pub(super) fn settle_these(
        &mut self,
        dirty: Vec<Entity<Editor>>,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Window, &mut App) + 'static,
    ) {
        if dirty.is_empty() {
            window.defer(cx, then);
            return;
        }
        let names: Vec<_> = dirty
            .iter()
            .map(|editor| editor.read(cx).title.to_string())
            .collect();
        let answer = window.prompt(
            PromptLevel::Warning,
            "Save your changes before closing?",
            Some(&names.join(", ")),
            &["Save all", "Don't save", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            cx.update(|window, cx| {
                if answer == Ok(1) {
                    this.update(cx, |this, cx| {
                        dirty.iter().for_each(|editor| this.drop_draft(editor, cx))
                    })
                    .ok();
                }
                if answer == Ok(0) {
                    for editor in &dirty {
                        if editor.read(cx).results.is_some() {
                            this.update(cx, |this, cx| this.save_results(editor, cx))
                                .ok();
                        } else if !editor.read(cx).changed_on_disk() {
                            editor.update(cx, |editor, cx| editor.write(cx));
                        }
                    }
                }
                let saved = dirty
                    .iter()
                    .all(|editor| !editor.read(cx).buffer.is_dirty());
                if answer == Ok(1) || (answer == Ok(0) && saved) {
                    then(window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn wait_for(&mut self, path: PathBuf, guard: Box<dyn Send>) {
        self.waiters.entry(path).or_default().push(guard);
    }
}
