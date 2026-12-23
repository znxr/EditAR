use super::*;

impl Workspace {
    pub fn show_problems(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.bottom && self.dock == Dock::Problems {
            return self.hide_terminal(window, cx);
        }
        self.bottom = true;
        self.dock = Dock::Problems;
        self.modal = None;
        window.focus(&self.problems.focus_handle(cx));
        cx.notify();
    }

    pub(super) fn show_debugger(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.bottom && self.dock == Dock::Debug {
            return self.hide_terminal(window, cx);
        }
        self.bottom = true;
        self.dock = Dock::Debug;
        self.modal = None;
        window.focus(&self.debugger.focus_handle(cx));
        cx.notify();
    }

    pub fn show_tests(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.bottom && self.dock == Dock::Tests {
            return self.hide_terminal(window, cx);
        }
        self.bottom = true;
        self.dock = Dock::Tests;
        self.modal = None;
        self.tests.update(cx, |tests, cx| tests.look(cx));
        window.focus(&self.tests.focus_handle(cx));
        cx.notify();
    }

    pub(super) fn show_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.bottom = true;
        self.dock = Dock::Terminal;
        self.modal = None;
        self.terminals.update(cx, |terminals, cx| {
            if terminals.is_empty() {
                terminals.open(None, None, None, None, window, cx);
            }
        });
        window.focus(&self.terminals.focus_handle(cx));
        if !settings::flag("terminal_open", cx) {
            settings::set("terminal_open", json!(true), cx);
        }
        cx.notify();
    }

    pub fn hide_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.bottom = false;
        self.terminals
            .update(cx, |terminals, _| terminals.zoomed = false);
        if settings::flag("terminal_open", cx) {
            settings::set("terminal_open", json!(false), cx);
        }
        self.refocus(window, cx);
        cx.notify();
    }

    pub(super) fn toggle_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.bottom
            && self.dock == Dock::Terminal
            && self.terminals.focus_handle(cx).contains_focused(window, cx)
        {
            self.hide_terminal(window, cx);
        } else {
            self.show_terminal(window, cx);
        }
    }

    pub(super) fn toggle_focus_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.calm.take() {
            Some((left, right, bottom)) => {
                (self.left, self.right, self.bottom) = (
                    self.left || left,
                    self.right || right,
                    self.bottom || bottom,
                );
            }
            None => {
                self.calm = Some((self.left, self.right, self.bottom));
                (self.left, self.right, self.bottom) = (false, false, false);
                self.refocus(window, cx);
            }
        }
        self.sync_panels(cx);
        cx.notify();
    }

    pub(super) fn sync_panels(&mut self, cx: &mut Context<Self>) {
        let on = |panel: Panel| self.left && self.panel == panel;
        let (compare, docker) = (on(Panel::Compare), on(Panel::Docker));
        self.compare.update(cx, |view, cx| {
            if compare {
                view.show(cx)
            } else {
                view.visible = false
            }
        });
        let pulls = on(Panel::Pulls);
        self.pulls.update(cx, |view, cx| {
            if pulls {
                view.show(cx)
            } else {
                view.visible = false
            }
        });
        let tickets = on(Panel::Tickets);
        self.tickets.update(cx, |view, cx| {
            if tickets {
                view.show(cx)
            } else {
                view.visible = false
            }
        });
        self.docker.update(cx, |view, cx| {
            if docker {
                view.show(cx)
            } else {
                view.visible = false
            }
        });
    }

    pub(super) fn refocus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal.is_some() {
            return;
        }
        match self.items.get(self.active) {
            Some(item) if !self.talker().read(cx).zoomed => window.focus(&item.focus(cx)),
            _ => window.focus(&self.focus),
        }
    }

    pub(super) fn panel_focus(&self, cx: &App) -> FocusHandle {
        match self.panel {
            Panel::Explorer => self.explorer.focus_handle(cx),
            Panel::Search => self.search.focus_handle(cx),
            Panel::Git => self.git_panel.focus_handle(cx),
            Panel::Api => self.api_panel.focus_handle(cx),
            Panel::Compare => self.compare.focus_handle(cx),
            Panel::Pulls => self.pulls.focus_handle(cx),
            Panel::Tickets => self.tickets.focus_handle(cx),
            Panel::Docker => self.docker.focus_handle(cx),
        }
    }

    pub(super) fn hide_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.left = false;
        settings::set("sidebar_open", json!(false), cx);
        self.sync_panels(cx);
        self.refocus(window, cx);
        cx.notify();
    }

    pub(super) fn show_panel(&mut self, panel: Panel, window: &mut Window, cx: &mut Context<Self>) {
        if self.left && self.panel == panel && self.panel_focus(cx).contains_focused(window, cx) {
            self.hide_panel(window, cx);
        } else {
            self.reveal_panel(panel, window, cx);
        }
    }

    pub(super) fn reveal_panel(
        &mut self,
        panel: Panel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = Panel::ALL
            .iter()
            .find(|(other, _)| *other == panel)
            .map_or("", |(_, name)| name);
        if !settings::flag("sidebar_open", cx) {
            settings::set("sidebar_open", json!(true), cx);
        }
        if settings::text("sidebar_panel", cx) != name {
            settings::set("sidebar_panel", json!(name), cx);
        }
        self.left = true;
        self.panel = panel;
        self.sync_panels(cx);
        if panel == Panel::Explorer && settings::flag("explorer_reveal", cx) {
            self.explorer
                .update(cx, |explorer, cx| explorer.show_open(cx));
        }
        window.focus(&self.panel_focus(cx));
        cx.notify();
    }

    pub(super) fn toggle_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !settings::flag("ai", cx) {
            return self.toast("AI is turned off in Settings › Agent", false, cx);
        }
        self.right = !self.right;
        if self.right {
            window.focus(&self.talker().focus_handle(cx));
            self.talker().update(cx, |agent, cx| agent.opened(cx));
        } else {
            self.talker().update(cx, |agent, _| agent.zoomed = false);
            self.refocus(window, cx);
        }
        let open = self.right;
        settings::set("agent_open", json!(open), cx);
        cx.notify();
    }

    pub fn reset_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for key in settings::LAYOUT {
            settings::set(key, settings::default(key), cx);
        }
        self.left = true;
        self.right = false;
        self.bottom = false;
        self.panel = Panel::Explorer;
        self.sync_panels(cx);
        self.talker().update(cx, |agent, _| agent.zoomed = false);
        self.refocus(window, cx);
        cx.notify();
    }

    pub(super) fn zoom(&mut self, by: i64, cx: &mut Context<Self>) {
        let zoom = if by == 0 {
            0
        } else {
            (settings::zoom(cx) + by).clamp(-4, 8)
        };
        settings::set("zoom", json!(zoom), cx);
    }

    pub(super) fn sync_agent(&mut self, cx: &mut Context<Self>) {
        if !self.right {
            return;
        }
        let key = self.active_editor().map(|editor| {
            let (id, editor) = (editor.entity_id(), editor.read(cx));
            (
                id,
                editor.buffer.version,
                editor.buffer.selections.last().copied(),
            )
        });
        if self.shared == key {
            return;
        }
        self.shared = key;
        let active = self.active_editor().and_then(|editor| {
            let editor = editor.read(cx);
            let selection = editor.buffer.selections.last()?.range();
            let lines = (
                editor.buffer.line_of(selection.start) + 1,
                editor.buffer.line_of(selection.end) + 1,
            );
            let text = (!selection.is_empty()).then(|| editor.buffer.slice(selection).to_string());
            let lines = if text.is_some() { lines } else { (0, 0) };
            Some((editor.path.clone()?, text, lines))
        });
        self.agent
            .update(cx, |agent, cx| agent.set_active(active, cx));
    }

    pub(super) fn resize(
        &mut self,
        event: &DragMoveEvent<DraggedResize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (x, bounds) = (event.event.position.x, event.bounds);
        let distance = |side: &str| {
            if side == "Right" {
                bounds.right() - x
            } else {
                x - bounds.left()
            }
        };
        let (sidebar, agent) = (
            settings::text("sidebar_side", cx),
            settings::text("agent_side", cx),
        );
        let bar = if settings::flag("activity_bar", cx) {
            activity_width().to_pixels(window.rem_size())
        } else {
            px(0.)
        };
        match event.drag(cx).id.as_ref() {
            LEFT => self.left_width = (distance(&sidebar) - bar).clamp(px(180.), px(640.)),
            RIGHT => {
                let before = if sidebar != agent {
                    px(0.)
                } else if self.left {
                    bar + self.left_width
                } else {
                    bar
                };
                self.right_width = (distance(&agent) - before).clamp(px(300.), px(900.));
            }
            _ => return,
        }
        cx.notify();
    }
}
