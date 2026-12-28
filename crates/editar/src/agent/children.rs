use super::*;

pub struct Watched {
    pub parent: WeakEntity<AgentPanel>,
    pub id: String,
    pub title: SharedString,
}

pub struct Child {
    pub id: String,
    pub title: SharedString,
    about: SharedString,
    state: String,
    reason: String,
    pub panel: Entity<AgentPanel>,
}

impl Child {
    pub fn is_working(&self) -> bool {
        ["running", "requires_action"].contains(&self.state.as_str())
    }

    pub fn look(&self) -> (IconName, Color, &'static str) {
        match (self.state.as_str(), self.reason.as_str()) {
            ("running", _) => (IconName::Loader, Color::Accent, "Working"),
            ("requires_action", _) => (IconName::AlertTriangle, Color::Warning, "Needs you"),
            ("idle", "cancelled") => (IconName::Stop, Color::Muted, "Stopped"),
            ("idle", "error") => (IconName::AlertCircle, Color::Danger, "Failed"),
            ("idle", _) => (IconName::CheckCircle, Color::Success, "Finished"),
            _ => (IconName::HelpCircle, Color::Muted, "No news"),
        }
    }

    pub fn doing(&self, cx: &App) -> SharedString {
        let entries = &self.panel.read(cx).entries;
        let step = entries.iter().rev().find_map(|entry| match entry {
            Entry::Tool(tool) => Some(tool.title.clone()),
            _ => None,
        });
        step.filter(|_| self.is_working())
            .unwrap_or_else(|| self.about.clone())
    }
}

impl AgentPanel {
    pub(super) fn child_news(&mut self, update: &Value, cx: &mut Context<Self>) {
        let Some(id) = update["sessionId"]
            .as_str()
            .filter(|id| !self.gone.contains(*id))
        else {
            return;
        };
        let known = self.children.iter().position(|child| child.id == id);
        let at = known.unwrap_or_else(|| {
            let watched = Watched {
                parent: cx.entity().downgrade(),
                id: id.into(),
                title: "Subagent".into(),
            };
            let (workspace, tests, root) = (
                self.workspace.clone(),
                self.tests.clone(),
                self.root.clone(),
            );
            let panel = cx.new(|cx| {
                let mut panel = AgentPanel::new(workspace, tests, root, cx);
                panel.watched = Some(watched);
                panel.phase = Phase::Working;
                panel.dock.set(px(0.));
                panel.placed = px(0.);
                panel
            });
            self.children.push(Child {
                id: id.into(),
                title: "Subagent".into(),
                about: SharedString::default(),
                state: String::new(),
                reason: String::new(),
                panel,
            });
            self.push(Entry::Child(id.into()), cx);
            self.children.len() - 1
        });
        let child = &mut self.children[at];
        if let Some(title) = update["title"].as_str() {
            child.title = title.to_string().into();
        }
        if let Some(about) = update["description"].as_str() {
            child.about = about.to_string().into();
        }
        let state = &update["state"];
        if let Some(name) = state["state"].as_str() {
            child.state = name.into();
            child.reason = state["stopReason"].as_str().unwrap_or_default().into();
        }
        let (title, working) = (child.title.clone(), child.is_working());
        let error = state["error"]["message"].as_str().map(str::to_string);
        child.panel.update(cx, |panel, cx| {
            if let Some(watched) = &mut panel.watched {
                watched.title = title;
            }
            panel.phase = if working {
                Phase::Working
            } else {
                Phase::Ready
            };
            if let Some(error) = error {
                panel.push(Entry::Issue(error.into()), cx);
            }
            cx.notify();
        });
        cx.notify();
    }

    pub(super) fn child_says(&mut self, id: &str, update: &Value, cx: &mut Context<Self>) -> bool {
        let Some(child) = self.children.iter().find(|child| child.id == id) else {
            return self.gone.contains(id);
        };
        child.panel.clone().update(cx, |panel, cx| {
            if update["sessionUpdate"] == "session_message" {
                let parts = update["content"].as_array().into_iter().flatten();
                let text: Vec<_> = parts.filter_map(|part| part["text"].as_str()).collect();
                if update["senderSessionId"] != id && !text.is_empty() {
                    panel.push(Entry::User(text.join("\n").into(), Vec::new()), cx);
                }
            } else {
                panel.update(update, cx);
            }
        });
        if let Some(status) = update["status"].as_str()
            && let Some(Entry::Tool(tool)) = self.entries.iter_mut().find(
                |entry| matches!(entry, Entry::Tool(tool) if update["toolCallId"] == *tool.id),
            )
        {
            tool.status = status.into();
        }
        cx.notify();
        true
    }

    pub fn stop_child(&self, id: &str) {
        if let Some(rpc) = &self.rpc {
            rpc.notify("session/cancel", json!({ "sessionId": id }));
        }
    }

    pub fn show(panel: Entity<Self>, cx: &mut Context<Self>, window: &mut Window) {
        cx.notify();
        window.defer(cx, move |window, cx| {
            let workspace = panel.read(cx).workspace.clone();
            workspace
                .update(cx, |this, cx| this.show_talker(panel, window, cx))
                .ok();
        });
    }

    pub(super) fn child_row(&self, id: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let child = self.children.iter().find(|child| child.id == id)?;
        let colors = cx.theme().colors;
        let (icon, color, state) = child.look();
        let (panel, stopped) = (child.panel.clone(), child.id.clone());
        let name = |part: &str| SharedString::from(format!("child-{part}-{id}"));
        Some(
            h_flex()
                .id(name("row"))
                .w_full()
                .px_2()
                .py_1p5()
                .gap_2()
                .rounded_md()
                .border_1()
                .border_color(colors.border_variant)
                .cursor_pointer()
                .hover(|style| style.bg(colors.element_hover))
                .on_click(
                    cx.listener(move |_, _, window, cx| Self::show(panel.clone(), cx, window)),
                )
                .child(Icon::new(icon).size(IconSize::Small).color(color))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            Label::new(child.title.clone())
                                .size(LabelSize::Small)
                                .truncate(),
                        )
                        .child(
                            Label::new(child.doing(cx))
                                .size(LabelSize::XSmall)
                                .color(Color::Muted)
                                .truncate(),
                        ),
                )
                .child(Label::new(state).size(LabelSize::XSmall).color(color))
                .when(child.is_working(), |this| {
                    this.child(
                        IconButton::new(name("stop"), IconName::Stop)
                            .size(ButtonSize::Compact)
                            .icon_size(IconSize::XSmall)
                            .tooltip("Stop this subagent")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.stop_child(&stopped)
                            })),
                    )
                })
                .into_any_element(),
        )
    }

    pub(super) fn child_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut children: Vec<_> = self.children.iter().collect();
        children.sort_by_key(|child| !child.is_working());
        let ids: Vec<_> = children.iter().map(|child| child.id.clone()).collect();
        let rows = ids.iter().filter_map(|id| self.child_row(id, cx));
        rows.map(|row| div().px_1().pb_1().child(row).into_any_element())
            .collect()
    }
}
