use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use gpui::{ClipboardItem, FocusHandle, Focusable, ScrollHandle, Subscription, WeakEntity};
use serde_json::json;
use ui::{
    ContextMenuExt, ContextMenuItem, EmptyState, ListItem, SectionHeader,
    menu::{Cancel, Confirm, SelectNext, SelectPrevious},
    prelude::*,
};

use super::{Account, Scope, Source, Sprint, Ticket, view::TicketView};
use crate::{
    git::{self, Git, GitEvent},
    settings, web,
    workspace::act,
};

const JIRA_KEYS: &str = "https://id.atlassian.com/manage-profile/security/api-tokens";
const TRELLO_KEYS: &str = "https://trello.com/power-ups/admin";

const SCOPES: [(Scope, &str); 3] = [
    (Scope::Yours, "Yours"),
    (Scope::Sprint, "Sprint"),
    (Scope::All, "Everyone"),
];
const FACETS: [&str; 7] = [
    "Sprint", "Status", "Person", "Type", "Priority", "Project", "Service",
];

fn facet_of(ticket: &Ticket, facet: &str) -> (u8, String) {
    let (rank, name) = match facet {
        "Sprint" => match &ticket.sprint {
            Some(sprint) => {
                let rank = match sprint {
                    Sprint::Current(_) => 0,
                    Sprint::Next(_) => 1,
                    Sprint::Backlog => 2,
                };
                (rank, sprint.title())
            }
            None => (3, String::new()),
        },
        "Status" => (ticket.stage, ticket.state.clone()),
        "Person" => (0, ticket.who.clone()),
        "Type" => (0, ticket.kind.clone()),
        "Priority" => (u8::from(!ticket.is_urgent()), ticket.level.clone()),
        "Project" => (0, ticket.place.clone()),
        _ => (0, ticket.source.name().to_string()),
    };
    match name.as_str() {
        "" if facet == "Person" => (9, "No one".into()),
        "" => (9, format!("No {}", facet.to_lowercase())),
        _ => (rank, name),
    }
}

type Loaded = Result<Vec<Ticket>, SharedString>;

struct Form {
    source: Source,
    fields: Vec<(&'static str, &'static str, Entity<TextInput>)>,
    busy: bool,
    issue: Option<SharedString>,
}

pub struct TicketsPanel {
    pub git: Entity<Git>,
    lists: HashMap<Source, Loaded>,
    loading: usize,
    turn: usize,
    asked: Option<std::time::Instant>,
    views: HashMap<(Source, String), WeakEntity<TicketView>>,
    selected: Option<String>,
    search: Entity<TextInput>,
    searched: String,
    scope: Scope,
    group: Option<String>,
    filters: BTreeMap<String, BTreeSet<String>>,
    folded: HashSet<String>,
    form: Option<Form>,
    adding: bool,
    pub visible: bool,
    scroll: ScrollHandle,
    focus: FocusHandle,
    _subscriptions: [Subscription; 2],
}

impl Focusable for TicketsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TicketsPanel {
    pub fn new(git: Entity<Git>, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("Filter, Enter searches all")
                .icon(IconName::Search)
                .compact()
        });
        let kept = settings::state()["tickets_view"].take();
        let scope = kept["scope"].as_u64().unwrap_or(0) as usize;
        let filters = kept["filters"].as_object().into_iter().flatten();
        let filters = filters.map(|(facet, wanted)| {
            let wanted = wanted.as_array().into_iter().flatten();
            let wanted = wanted.filter_map(|one| one.as_str()).map(String::from);
            (facet.clone(), wanted.collect())
        });
        Self {
            _subscriptions: [
                cx.subscribe(&git, |this, _, event, cx| {
                    if matches!(event, GitEvent::Changed) && this.visible && this.asked.is_none() {
                        this.refresh(cx);
                    }
                }),
                cx.subscribe(&search, |this, _, _, cx| {
                    if this.search.read(cx).is_empty() && !this.searched.is_empty() {
                        this.refresh(cx);
                    }
                    cx.notify();
                }),
            ],
            git,
            lists: HashMap::new(),
            loading: 0,
            turn: 0,
            asked: None,
            views: HashMap::new(),
            selected: None,
            search,
            searched: String::new(),
            scope: SCOPES.get(scope).map_or(Scope::Yours, |(scope, _)| *scope),
            group: kept["group"].as_str().map(String::from),
            filters: filters.collect(),
            folded: HashSet::new(),
            form: None,
            adding: false,
            visible: false,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle().tab_stop(true),
        }
    }

    pub fn show(&mut self, cx: &mut Context<Self>) {
        self.visible = true;
        let old = |asked: std::time::Instant| asked.elapsed().as_secs() > 60;
        if self.asked.is_none_or(old) {
            self.refresh(cx);
        }
    }

    pub fn sources(&self, cx: &App) -> Vec<Source> {
        let git = self.git.read(cx);
        Source::ALL
            .into_iter()
            .filter(|source| source.is_on(cx))
            .filter(|source| *source != Source::GitHub || git.web.is_some())
            .collect()
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let sources = self.sources(cx);
        if sources.is_empty() {
            self.lists.clear();
            cx.notify();
            return;
        }
        self.asked = Some(std::time::Instant::now());
        self.turn += 1;
        self.loading = sources.len();
        self.lists.retain(|source, _| sources.contains(source));
        let words = self.search.read(cx).text().trim().to_string();
        self.searched = words.clone();
        let (turn, scope) = (self.turn, self.scope);
        for source in sources {
            let (web, words) = (self.git.read(cx).web.clone(), words.clone());
            let account = Account::load(source, web, cx);
            cx.spawn(async move |this, cx| {
                let found = match account.await {
                    Some(account) => {
                        cx.update(|cx| git::query(cx, move || account.list(&words, scope)))
                    }
                    None => cx.update(|_| {
                        gpui::Task::ready(Err(
                            "The key is not in the keychain. Connect it again.".into()
                        ))
                    }),
                };
                let Ok(found) = found else {
                    return;
                };
                let found = found.await.map_err(Into::into);
                this.update(cx, |this, cx| {
                    if this.turn == turn {
                        this.loading -= 1;
                        this.lists.insert(source, found);
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
        cx.notify();
    }

    fn matches(&self, ticket: &Ticket, skip: Option<&str>) -> bool {
        self.filters.iter().all(|(facet, wanted)| {
            Some(facet.as_str()) == skip || wanted.contains(&facet_of(ticket, facet).1)
        })
    }

    fn all(&self, cx: &App) -> impl Iterator<Item = &Ticket> {
        let sources = self.sources(cx).into_iter();
        sources.flat_map(|source| self.lists.get(&source).into_iter().flatten().flatten())
    }

    pub fn known(&self, cx: &App) -> Vec<Ticket> {
        self.all(cx).cloned().collect()
    }

    fn shown(&self, cx: &App) -> Vec<(String, Vec<Ticket>)> {
        let query = self.search.read(cx).text().trim().to_lowercase();
        let found = query == self.searched.to_lowercase();
        let sources = self.sources(cx);
        let mut out = Vec::new();
        for source in &sources {
            let list = self.lists.get(source).into_iter().flatten().flatten();
            let planned = |one: &Ticket| !matches!(one.sprint, None | Some(Sprint::Backlog));
            let auto = if list.clone().any(planned) {
                "Sprint"
            } else {
                "Status"
            };
            let group = self.group.as_deref().unwrap_or(auto);
            let mut groups: BTreeMap<(u8, String), Vec<Ticket>> = BTreeMap::new();
            for one in list.filter(|one| self.matches(one, None)) {
                let text = format!(
                    "{} {} {} {} {}",
                    one.key, one.title, one.state, one.place, one.who
                );
                if found || text.to_lowercase().contains(&query) {
                    groups
                        .entry(facet_of(one, group))
                        .or_default()
                        .push(one.clone());
                }
            }
            out.extend(
                groups
                    .into_iter()
                    .map(|((_, name), list)| match sources.len() {
                        1 => (name, list),
                        _ if group == "Service" => (name, list),
                        _ => (format!("{}: {name}", source.name()), list),
                    }),
            );
        }
        out
    }

    fn only(&mut self, source: Option<Source>, cx: &mut Context<Self>) {
        self.filters.remove("Service");
        if let Some(source) = source {
            let name = source.name().to_string();
            self.filters
                .insert("Service".into(), BTreeSet::from([name]));
        }
        self.keep(cx);
    }

    fn keep(&mut self, cx: &mut Context<Self>) {
        let scope = SCOPES.iter().position(|(one, _)| *one == self.scope);
        settings::update_state(|state| {
            state["tickets_view"] =
                json!({ "scope": scope, "group": self.group, "filters": self.filters });
        });
        cx.notify();
    }

    fn toggle(&mut self, facet: &str, value: &str, cx: &mut Context<Self>) {
        let wanted = self.filters.entry(facet.into()).or_default();
        if !wanted.remove(value) {
            wanted.insert(value.into());
        }
        self.filters.retain(|_, wanted| !wanted.is_empty());
        self.keep(cx);
    }

    fn show_filters(&self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let facets: Vec<_> = FACETS
            .iter()
            .map(|facet| {
                let mut values: BTreeMap<(u8, String), usize> = BTreeMap::new();
                for one in self.all(cx) {
                    let count = values.entry(facet_of(one, facet)).or_default();
                    *count += usize::from(self.matches(one, Some(facet)));
                }
                (*facet, values)
            })
            .collect();
        let (weak, filters) = (cx.entity().downgrade(), self.filters.clone());
        let group = self.group.clone();
        ui::deploy_context_menu(at, window, cx, move |mut menu, _, _| {
            menu = menu.header("Show only");
            for (facet, mut values) in facets {
                let wanted = filters.get(facet).cloned().unwrap_or_default();
                values.retain(|(_, name), count| *count > 0 || wanted.contains(name));
                if values.len() < 2 && wanted.is_empty() {
                    continue;
                }
                let weak = weak.clone();
                menu = menu.submenu(facet, None, move |mut menu, _, _| {
                    for ((_, name), count) in &values {
                        let (weak, value) = (weak.clone(), name.clone());
                        menu = menu.item(
                            ContextMenuItem::new(name.clone())
                                .detail(count.to_string())
                                .checked(wanted.contains(name))
                                .on_click(move |_, cx| {
                                    weak.update(cx, |this, cx| this.toggle(facet, &value, cx))
                                        .ok();
                                }),
                        );
                    }
                    menu
                });
            }
            let grouping = weak.clone();
            menu = menu
                .separator()
                .submenu("Group by", None, move |mut menu, _, _| {
                    for (name, value) in std::iter::once(("Automatic", None))
                        .chain(FACETS.iter().map(|facet| (*facet, Some(facet.to_string()))))
                    {
                        let (weak, chosen) = (grouping.clone(), value.clone());
                        menu =
                            menu.item(ContextMenuItem::new(name).checked(value == group).on_click(
                                move |_, cx| {
                                    weak.update(cx, |this, cx| {
                                        this.group = chosen.clone();
                                        this.keep(cx);
                                    })
                                    .ok();
                                },
                            ));
                    }
                    menu
                });
            if filters.is_empty() {
                return menu;
            }
            menu.item(
                ContextMenuItem::new("Clear filters").on_click(move |_, cx| {
                    weak.update(cx, |this, cx| {
                        this.filters.clear();
                        this.keep(cx);
                    })
                    .ok();
                }),
            )
        });
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let ids: Vec<_> = self
            .shown(cx)
            .into_iter()
            .filter(|(name, _)| !self.folded.contains(name))
            .flat_map(|(_, list)| list.into_iter().map(|one| one.id))
            .collect();
        let at = ids.iter().position(|id| Some(id) == self.selected.as_ref());
        let next = at.map_or(0, |at| {
            (at as isize + by).clamp(0, ids.len() as isize - 1) as usize
        });
        self.selected = ids.get(next).cloned();
        let mut row = self.lists.values().filter(|list| list.is_err()).count();
        for (name, list) in self.shown(cx) {
            row += 1;
            if self.folded.contains(&name) {
                continue;
            }
            if let Some(at) = list
                .iter()
                .position(|one| Some(&one.id) == self.selected.as_ref())
            {
                self.scroll.scroll_to_item(row + at);
                break;
            }
            row += list.len();
        }
        cx.notify();
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.form.is_some() {
            return self.connect(window, cx);
        }
        if self.search.read(cx).is_focused(window) && !self.search.read(cx).is_empty() {
            window.focus(&self.focus);
            return self.refresh(cx);
        }
        let mut all = self.shown(cx).into_iter().flat_map(|(_, list)| list);
        let chosen = match &self.selected {
            Some(id) => all.find(|one| one.id == *id),
            None => all.next(),
        };
        if let Some(ticket) = chosen {
            self.open(ticket, window, cx);
        }
    }

    pub fn open(&mut self, ticket: Ticket, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = Some(ticket.id.clone());
        let key = (ticket.source, ticket.id.clone());
        let known = self.views.get(&key).and_then(WeakEntity::upgrade);
        let view = known.unwrap_or_else(|| {
            let git = self.git.clone();
            let view = cx.new(|cx| TicketView::new(git, ticket, cx));
            cx.observe(&view, |this, view, cx| {
                let now = &view.read(cx).ticket;
                let list = this.lists.get_mut(&now.source);
                let mut list = list.into_iter().flatten().flatten();
                if let Some(one) = list.find(|one| {
                    one.id == now.id && (&one.state, &one.who) != (&now.state, &now.who)
                }) {
                    *one = now.clone();
                    cx.notify();
                }
            })
            .detach();
            view
        });
        self.views.insert(key, view.downgrade());
        act(window, cx, move |workspace, window, cx| {
            workspace.open_ticket(view, window, cx)
        });
        cx.notify();
    }

    fn begin(&mut self, source: Source, window: &mut Window, cx: &mut Context<Self>) {
        if source == Source::GitHub {
            source.turn(true, cx);
            window.focus(&self.focus);
            self.adding = false;
            return self.refresh(cx);
        }
        let wanted: &[(&str, &str, &str)] = match source {
            Source::Jira => &[
                ("site", "Address", "your-team.atlassian.net"),
                (
                    "email",
                    "Email of your account",
                    "Leave empty on your own server",
                ),
                ("token", "API token", ""),
            ],
            _ => &[("key", "API key", ""), ("token", "Token", "")],
        };
        let fields: Vec<_> = wanted
            .iter()
            .map(|(id, label, hint)| {
                let input = cx.new(|cx| {
                    let input = TextInput::new(cx).placeholder(*hint).compact();
                    if *id == "token" {
                        input.masked()
                    } else {
                        input
                    }
                });
                (*id, *label, input)
            })
            .collect();
        fields[0].2.read(cx).focus(window);
        self.form = Some(Form {
            source,
            fields,
            busy: false,
            issue: None,
        });
        cx.notify();
    }

    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.form.as_mut().filter(|form| !form.busy) else {
            return;
        };
        let source = form.source;
        let mut keys = json!({});
        for (id, _, input) in &form.fields {
            keys[*id] = json!(input.read(cx).text().trim());
        }
        let Some(account) = Account::from_keys(source, &keys) else {
            form.issue = Some("Fill in the address and the key.".into());
            return cx.notify();
        };
        form.busy = true;
        form.issue = None;
        cx.notify();
        let tried = git::query(cx, move || account.list("", Scope::Yours));
        cx.spawn_in(window, async move |this, cx| {
            let mut found = tried.await.map(drop);
            if found.is_ok() {
                let saved =
                    cx.update(|_, cx| web::keep(&format!("tickets/{}", source.id()), &keys, cx));
                found = match saved {
                    Ok(saved) => saved.await,
                    Err(_) => return,
                };
            }
            this.update_in(cx, |this, window, cx| {
                match found {
                    Ok(()) => {
                        (this.form, this.adding) = (None, false);
                        source.turn(true, cx);
                        window.focus(&this.focus);
                        this.refresh(cx);
                    }
                    Err(error) => {
                        if let Some(form) = &mut this.form {
                            (form.busy, form.issue) = (false, Some(error.into()));
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn render_form(&self, form: &Form, cx: &mut Context<Self>) -> AnyElement {
        let small =
            |text: &'static str, color| Label::new(text).size(LabelSize::Small).color(color);
        let key = form.fields[0].2.clone();
        let source = form.source;
        let danger = Color::Danger.hsla(cx);
        v_flex()
            .px_3()
            .gap_3()
            .child(Label::new(format!("Connect {}", source.name())).semibold())
            .children(form.fields.iter().map(|(id, label, input)| {
                let get = match (source, *id) {
                    (Source::Jira, "token") => Some(("Create one", None)),
                    (Source::Trello, "key") => Some(("Find it", None)),
                    (Source::Trello, "token") => Some(("Allow EditAR", Some(key.clone()))),
                    _ => None,
                };
                v_flex()
                    .gap_1()
                    .child(small(label, Color::Muted))
                    .child(input.clone())
                    .child(
                        h_flex()
                            .children(get.map(|(text, key)| {
                                Button::new(SharedString::from(format!("get-{id}")), text)
                                    .style(ButtonStyle::Ghost)
                                    .size(ButtonSize::Compact)
                                    .icon(IconName::ExternalLink)
                                    .disabled(key.as_ref().is_some_and(|key| key.read(cx).is_empty()))
                                    .on_click(move |_, _, cx| {
                                        let url = match &key {
                                            Some(key) => format!(
                                                "https://trello.com/1/authorize?expiration=never&scope=read,write&response_type=token&name=EditAR&key={}",
                                                crate::avatar::encode(key.read(cx).text().trim())
                                            ),
                                            None if source == Source::Jira => JIRA_KEYS.into(),
                                            None => TRELLO_KEYS.into(),
                                        };
                                        crate::os::browse(&url, cx)
                                    })
                            })),
                    )
            }))
            .child(
                div()
                    .text_size(LabelSize::Small.px())
                    .text_color(Color::Placeholder.hsla(cx))
                    .child("The key stays in the keychain of your system."),
            )
            .children(form.issue.clone().map(|issue| {
                div()
                    .text_size(LabelSize::Small.px())
                    .text_color(danger)
                    .child(issue)
            }))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("ticket-connect", if form.busy { "Trying…" } else { "Connect" })
                            .style(ButtonStyle::Filled)
                            .disabled(form.busy)
                            .on_click(cx.listener(|this, _, window, cx| this.connect(window, cx))),
                    )
                    .child(
                        Button::new("ticket-cancel", "Cancel")
                            .style(ButtonStyle::Ghost)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.form = None;
                                window.focus(&this.focus);
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_sources(&self, cx: &mut Context<Self>) -> AnyElement {
        let github = self.git.read(cx).web.is_some();
        v_flex()
            .px_3()
            .gap_3()
            .child(
                div()
                    .text_size(LabelSize::Small.px())
                    .text_color(Color::Muted.hsla(cx))
                    .child("Bring your tickets here: read them, start a branch and hand them to the agent."),
            )
            .children(Source::ALL.map(|source| {
                let on = source.is_on(cx);
                let about = match source {
                    Source::GitHub if !github => "This project is not on GitHub",
                    Source::GitHub => "Uses your gh session",
                    Source::Jira => "Cloud, or your own server",
                    Source::Trello => "Your cards",
                };
                h_flex()
                    .w_full()
                    .gap_2()
                    .justify_between()
                    .child(
                        v_flex()
                            .min_w_0()
                            .child(
                                h_flex()
                                    .gap_1p5()
                                    .child(
                                        Icon::new(source.icon())
                                            .size(IconSize::Small)
                                            .color(source.color()),
                                    )
                                    .child(Label::new(source.name()).medium()),
                            )
                            .child(
                                Label::new(about)
                                    .size(LabelSize::Small)
                                    .color(Color::Placeholder)
                                    .truncate(),
                            ),
                    )
                    .child(
                        Button::new(source.id(), if on { "Disconnect" } else { "Connect" })
                            .size(ButtonSize::Compact)
                            .disabled(source == Source::GitHub && !github && !on)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if on {
                                    source.turn(false, cx);
                                    this.refresh(cx);
                                } else {
                                    this.begin(source, window, cx);
                                }
                            })),
                    )
            }))
            .into_any_element()
    }

    fn render_ticket(&self, ticket: &Ticket, cx: &mut Context<Self>) -> AnyElement {
        let small = |text: String| {
            Label::new(text)
                .size(LabelSize::XSmall)
                .color(Color::Placeholder)
        };
        let (own, menu) = (ticket.clone(), ticket.clone());
        let weak = cx.entity().downgrade();
        let who = ticket.who.split_whitespace().next().unwrap_or("No one");
        let color = match ticket.stage {
            0 => Color::Accent,
            2 => Color::Success,
            _ => Color::Muted,
        };
        let row = ListItem::new(SharedString::from(format!("ticket-{}", ticket.id)))
            .skip_focus()
            .height(rems_from_px(46.))
            .start_slot(
                Icon::new(ticket.source.icon())
                    .size(IconSize::Small)
                    .color(ticket.source.color()),
            )
            .selected(self.selected.as_ref() == Some(&ticket.id))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(Label::new(ticket.title.clone()).truncate())
                    .child(
                        h_flex()
                            .gap_1p5()
                            .child(small(ticket.key.clone()).mono())
                            .when(ticket.source != Source::GitHub, |this| {
                                this.child(
                                    Label::new(ticket.state.clone())
                                        .size(LabelSize::XSmall)
                                        .color(color),
                                )
                            })
                            .when(ticket.is_urgent(), |this| {
                                this.child(
                                    Label::new(ticket.level.clone())
                                        .size(LabelSize::XSmall)
                                        .color(Color::Danger),
                                )
                            })
                            .when(
                                self.scope != Scope::Yours || !self.searched.is_empty(),
                                |this| this.child(small(who.to_string())),
                            )
                            .when(ticket.source == Source::Trello, |this| {
                                this.child(small(ticket.place.clone()).truncate())
                            })
                            .child(
                                div()
                                    .min_w_0()
                                    .child(small(git::ago(ticket.time)).truncate()),
                            ),
                    ),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                window.focus(&this.focus);
                this.open(own.clone(), window, cx)
            }));
        div()
            .child(row)
            .context_menu(move |mut entries, _, _| {
                let (weak, ticket) = (weak.clone(), menu.clone());
                entries = entries.entry("Open", None, move |window, cx| {
                    let ticket = ticket.clone();
                    weak.update(cx, |this, cx| this.open(ticket, window, cx))
                        .ok();
                });
                let url = menu.url.clone();
                entries = entries
                    .entry(
                        "Open in the browser",
                        Some(IconName::ExternalLink),
                        move |_, cx| crate::os::browse(&url, cx),
                    )
                    .separator();
                for (label, text) in [("Copy key", &menu.key), ("Copy link", &menu.url)] {
                    let text = text.clone();
                    entries = entries.entry(label, Some(IconName::Copy), move |_, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
                    });
                }
                entries
            })
            .into_any_element()
    }
}

impl Render for TicketsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sources = self.sources(cx);
        let none = Source::ALL.iter().all(|source| !source.is_on(cx));
        let shown = self.shown(cx);
        let weak = cx.entity().downgrade();
        let mut scopes = SCOPES.to_vec();
        scopes.retain(|(one, _)| *one != Scope::Sprint || sources.contains(&Source::Jira));
        let scope = scopes
            .iter()
            .position(|(one, _)| *one == self.scope)
            .unwrap_or(0);
        let mut rows = Vec::new();
        for source in &sources {
            if let Some(Err(error)) = self.lists.get(source) {
                rows.push(
                    div()
                        .p_2()
                        .text_size(LabelSize::Small.px())
                        .text_color(Color::Danger.hsla(cx))
                        .child(format!("{}: {error}", source.name()))
                        .into_any_element(),
                );
            }
        }
        for (title, list) in &shown {
            let (folded, name) = (self.folded.contains(title), title.clone());
            rows.push(
                h_flex()
                    .id(SharedString::from(format!("group-{title}")))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.folded.remove(&name) {
                            this.folded.insert(name.clone());
                        }
                        cx.notify();
                    }))
                    .px_2()
                    .pt_2()
                    .pb_1()
                    .gap_1p5()
                    .child(
                        Icon::new(if folded {
                            IconName::ChevronRight
                        } else {
                            IconName::ChevronDown
                        })
                        .size(IconSize::XSmall),
                    )
                    .when(sources.len() > 1, |this| {
                        this.children(list.first().map(|one| {
                            Icon::new(one.source.icon())
                                .size(IconSize::XSmall)
                                .color(one.source.color())
                        }))
                    })
                    .child(
                        Label::new(title.clone())
                            .size(LabelSize::XSmall)
                            .color(Color::Muted)
                            .semibold()
                            .truncate(),
                    )
                    .child(CountBadge::new(list.len()))
                    .into_any_element(),
            );
            if !folded {
                rows.extend(list.iter().map(|ticket| self.render_ticket(ticket, cx)));
            }
        }
        if self.lists.values().flatten().any(|list| list.len() >= 100) {
            rows.push(
                div()
                    .p_2()
                    .child(
                        Label::new("Only the latest 100 of each service. Search for older ones.")
                            .size(LabelSize::XSmall)
                            .color(Color::Placeholder),
                    )
                    .into_any_element(),
            );
        }
        let body = if let Some(form) = &self.form {
            self.render_form(form, cx)
        } else if none || self.adding {
            self.render_sources(cx)
        } else if rows.is_empty() {
            let (title, detail) = if self.loading > 0 {
                ("Loading…", "")
            } else if sources.is_empty() {
                (
                    "Not on GitHub",
                    "This project has no GitHub remote called origin.",
                )
            } else if !self.filters.is_empty() {
                (
                    "Nothing matches your filters",
                    "Remove one above to see more.",
                )
            } else if self.search.read(cx).is_empty() {
                match self.scope {
                    Scope::Yours => (
                        "Nothing assigned to you",
                        "Look in Everyone, or search above.",
                    ),
                    Scope::Sprint => (
                        "No sprint in progress",
                        "Look in Everyone to see the backlog.",
                    ),
                    Scope::All => ("No open tickets", "Nothing changed in the last 90 days."),
                }
            } else {
                ("Nothing matches", "Press Enter to search everything.")
            };
            EmptyState::new(IconName::Ticket, title, detail).into_any_element()
        } else {
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    v_flex()
                        .id("tickets-list")
                        .size_full()
                        .px_1p5()
                        .pb_2()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .children(rows),
                )
                .child(Scrollbar::new("tickets-scroll", self.scroll.clone()))
                .into_any_element()
        };
        v_flex()
            .size_full()
            .key_context("TicketsPanel")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &crate::editor::Find, window, cx| {
                this.search.read(cx).focus(window)
            }))
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &Confirm, window, cx| this.confirm(window, cx)))
            .on_action(cx.listener(|this, _: &Cancel, window, cx| {
                (this.form, this.adding) = (None, false);
                window.focus(&this.focus);
                cx.notify();
            }))
            .child(
                SectionHeader::new("TICKETS")
                    .action(
                        IconButton::new("tickets-new", IconName::Plus)
                            .size(ButtonSize::Compact)
                            .tooltip("New ticket")
                            .disabled(sources.is_empty())
                            .on_click(|_, window, cx| {
                                act(window, cx, |workspace, window, cx| {
                                    workspace.new_ticket(window, cx)
                                })
                            }),
                    )
                    .action(
                        IconButton::new("tickets-sources", IconName::Plug)
                            .size(ButtonSize::Compact)
                            .tooltip("Services with your tickets")
                            .disabled(none)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.adding = !this.adding;
                                this.form = None;
                                cx.notify();
                            })),
                    )
                    .action(
                        IconButton::new("tickets-refresh", IconName::Refresh)
                            .size(ButtonSize::Compact)
                            .tooltip("Refresh")
                            .disabled(self.loading > 0 || sources.is_empty())
                            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                    ),
            )
            .when(!none && !self.adding && self.form.is_none(), |this| {
                this.child(
                    v_flex()
                        .px_3()
                        .pb_1()
                        .gap_1p5()
                        .child(
                            h_flex()
                                .gap_1()
                                .child(div().flex_1().min_w_0().child(self.search.clone()))
                                .child(
                                    IconButton::new("tickets-filter", IconName::Filter)
                                        .size(ButtonSize::Compact)
                                        .selected(!self.filters.is_empty())
                                        .tooltip("Filter and group")
                                        .on_click(cx.listener(
                                            |this, event: &gpui::ClickEvent, window, cx| {
                                                this.show_filters(event.position(), window, cx)
                                            },
                                        )),
                                ),
                        )
                        .child(
                            scopes
                                .iter()
                                .fold(SegmentedControl::new("tickets-scope"), |all, (_, name)| {
                                    all.option(*name, None)
                                })
                                .size(ButtonSize::Compact)
                                .full_width()
                                .selected(scope)
                                .on_select(move |ix, _, cx| {
                                    let chosen = scopes[ix].0;
                                    weak.update(cx, |this, cx| {
                                        this.scope = chosen;
                                        this.keep(cx);
                                        this.refresh(cx);
                                    })
                                    .ok();
                                }),
                        )
                        .when(sources.len() > 1, |this| {
                            let wanted = self.filters.get("Service");
                            let every = std::iter::once((None, "All"));
                            let each = sources.iter().map(|one| (Some(*one), one.short()));
                            this.child(h_flex().flex_wrap().gap_1().children(
                                every.chain(each).map(|(source, name)| {
                                    let on = match source {
                                        Some(source) => {
                                            wanted.is_some_and(|all| all.contains(source.name()))
                                        }
                                        None => wanted.is_none(),
                                    };
                                    let button = Button::new(
                                        SharedString::from(format!("tickets-only-{name}")),
                                        name,
                                    )
                                    .size(ButtonSize::Compact)
                                    .style(ButtonStyle::Ghost)
                                    .selected(on)
                                    .on_click(
                                        cx.listener(move |this, _, _, cx| this.only(source, cx)),
                                    );
                                    match source {
                                        Some(source) => {
                                            button.icon(source.icon()).icon_color(source.color())
                                        }
                                        None => button,
                                    }
                                }),
                            ))
                        })
                        .when(!self.filters.is_empty(), |this| {
                            this.child(
                                h_flex().flex_wrap().gap_1().children(
                                    self.filters
                                        .iter()
                                        .filter(|(facet, _)| {
                                            *facet != "Service" || sources.len() < 2
                                        })
                                        .flat_map(|(facet, all)| {
                                            all.iter()
                                                .map(move |value| (facet.clone(), value.clone()))
                                        })
                                        .map(|(facet, value)| {
                                            Button::new(
                                                SharedString::from(format!(
                                                    "filter-{facet}-{value}"
                                                )),
                                                value.clone(),
                                            )
                                            .size(ButtonSize::Compact)
                                            .icon(IconName::Close)
                                            .tooltip("Remove this filter")
                                            .on_click(
                                                cx.listener(move |this, _, _, cx| {
                                                    this.toggle(&facet, &value, cx)
                                                }),
                                            )
                                        }),
                                ),
                            )
                        }),
                )
            })
            .child(body)
    }
}
