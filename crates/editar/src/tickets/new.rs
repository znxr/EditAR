use gpui::{EventEmitter, FocusHandle, Focusable, Subscription};
use serde_json::json;
use ui::{Switch, prelude::*};

use super::{
    Account, Choice, Source, Ticket,
    composer::{Composer, ComposerEvent},
};
use crate::{
    git::{self, Git},
    settings,
};

pub struct Made(pub Ticket, pub Option<String>);

type Choices = Option<Vec<Choice>>;

pub struct NewTicket {
    git: Entity<Git>,
    sources: Vec<Source>,
    source: Source,
    places: Choices,
    place: usize,
    kinds: Choices,
    kind: usize,
    title: Entity<TextInput>,
    body: Entity<Composer>,
    mine: bool,
    busy: bool,
    issue: Option<SharedString>,
    turn: usize,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<Made> for NewTicket {}

impl Focusable for NewTicket {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.title.focus_handle(cx)
    }
}

fn kept(key: &str) -> String {
    let state = settings::state();
    state["new_ticket"][key].as_str().unwrap_or_default().into()
}

impl NewTicket {
    pub fn new(git: Entity<Git>, sources: Vec<Source>, cx: &mut Context<Self>) -> Self {
        let title = cx.new(|cx| TextInput::new(cx).placeholder("What has to be done"));
        let body = cx.new(|cx| {
            let hint = "Details. Markdown works, and @ mentions someone";
            Composer::new(hint, 18, cx)
        });
        let last = kept("source");
        let source = sources.iter().find(|one| one.id() == last);
        let mut this = Self {
            _subscriptions: [
                cx.observe(&title, |_, _, cx| cx.notify()),
                cx.subscribe(&body, |this, _, event, cx| match event {
                    ComposerEvent::Changed => cx.notify(),
                    ComposerEvent::Wanted => this.meet(cx),
                    ComposerEvent::Send => this.create(cx),
                }),
            ],
            git,
            source: source
                .or(sources.first())
                .copied()
                .unwrap_or(Source::GitHub),
            sources,
            places: None,
            place: 0,
            kinds: None,
            kind: 0,
            title,
            body,
            mine: true,
            busy: false,
            issue: None,
            turn: 0,
        };
        this.load_places(cx);
        this
    }

    fn ask<T: Send + 'static>(
        &mut self,
        work: impl FnOnce(Account) -> Result<T, String> + Send + 'static,
        then: impl FnOnce(&mut Self, Result<T, SharedString>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let turn = self.turn;
        let account = Account::load(self.source, self.git.read(cx).web.clone(), cx);
        cx.spawn(async move |this, cx| {
            let done = match account.await {
                Some(account) => {
                    let Ok(task) = cx.update(|cx| git::query(cx, move || work(account))) else {
                        return;
                    };
                    task.await
                }
                None => Err("This service is not connected.".into()),
            };
            this.update(cx, |this, cx| {
                if this.turn == turn {
                    then(this, done.map_err(Into::into), cx);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn load_places(&mut self, cx: &mut Context<Self>) {
        self.turn += 1;
        (self.places, self.kinds, self.issue) = (None, None, None);
        self.ask(
            |account| account.places(),
            |this, found, cx| match found {
                Ok(found) => {
                    let last = kept("place");
                    let at = found.iter().position(|one| one.id == last);
                    this.places = Some(found);
                    this.choose_place(at.unwrap_or(0), cx);
                }
                Err(error) => this.issue = Some(error),
            },
            cx,
        );
    }

    fn choose_place(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.turn += 1;
        (self.place, self.kinds, self.kind, self.issue) = (ix, None, 0, None);
        self.body
            .update(cx, |body, _| (body.people, body.asked) = (None, false));
        let Some(place) = self.place_id() else {
            return;
        };
        self.ask(
            move |account| account.kinds(&place),
            |this, found, _| match found {
                Ok(found) => {
                    let last = kept("kind");
                    let at = found.iter().position(|one| one.id == last);
                    this.kind = at.unwrap_or(0);
                    this.kinds = Some(found);
                }
                Err(error) => this.issue = Some(error),
            },
            cx,
        );
    }

    fn place_id(&self) -> Option<String> {
        let places = self.places.as_ref()?;
        places.get(self.place).map(|one| one.id.clone())
    }

    fn meet(&mut self, cx: &mut Context<Self>) {
        let Some(place) = self.place_id() else {
            return;
        };
        self.ask(
            move |account| account.people(&place, true),
            |this, found, cx| this.body.update(cx, |body, cx| body.meet(found, cx)),
            cx,
        );
    }

    fn ready(&self, cx: &App) -> bool {
        let kind =
            self.source == Source::GitHub || self.kinds.as_ref().is_some_and(|all| !all.is_empty());
        let title = !self.title.read(cx).text().trim().is_empty();
        !self.busy && kind && title && self.place_id().is_some()
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        if !self.ready(cx) {
            return;
        }
        let place = self.place_id().unwrap_or_default();
        let kind = self.kinds.as_ref().and_then(|all| all.get(self.kind));
        let kind = kind.map(|one| one.id.clone()).unwrap_or_default();
        let title = self.title.read(cx).text().trim().to_string();
        let (body, mine) = (self.body.read(cx).text(cx), self.mine);
        settings::update_state(|state| {
            state["new_ticket"] =
                json!({ "source": self.source.id(), "place": place, "kind": kind });
        });
        (self.busy, self.issue) = (true, None);
        self.ask(
            move |account| account.create(&place, &kind, (&title, &body), mine),
            |this, done, cx| {
                this.busy = false;
                match done {
                    Ok((ticket, issue)) => cx.emit(Made(ticket, issue)),
                    Err(error) => this.issue = Some(error),
                }
            },
            cx,
        );
    }
}

fn pick(
    id: &'static str,
    all: &Choices,
    at: usize,
    choose: impl Fn(usize, &mut App) + Clone + 'static,
) -> Select {
    let all = all.as_deref();
    let name = all.map_or("Loading…".into(), |all| {
        all.get(at)
            .map_or("None".to_string(), |one| one.name.clone())
    });
    Select::new(id, name)
        .size(ButtonSize::Compact)
        .disabled(all.is_none_or(<[_]>::is_empty))
        .options(all.unwrap_or_default().iter().enumerate().map(|(ix, one)| {
            let choose = choose.clone();
            SelectOption::new(one.name.clone())
                .selected(ix == at)
                .on_select(move |_, cx| choose(ix, cx))
        }))
}

impl Render for NewTicket {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let row = |label: &'static str| {
            h_flex().w_full().gap_3().child(
                div()
                    .w(rems_from_px(90.))
                    .flex_none()
                    .child(Label::new(label).size(LabelSize::Small).color(Color::Muted)),
            )
        };
        let weak = cx.entity().downgrade();
        let set = |change: fn(&mut Self, usize, &mut Context<Self>)| {
            let weak = weak.clone();
            move |ix: usize, cx: &mut App| {
                weak.update(cx, |this, cx| {
                    change(this, ix, cx);
                    cx.notify();
                })
                .ok();
            }
        };
        let sources = self.sources.iter().map(|one| Choice {
            id: one.id().into(),
            name: one.name().into(),
        });
        let sources = Some(sources.collect());
        let at = self.sources.iter().position(|one| *one == self.source);
        let (place, kind) = match self.source {
            Source::Jira => ("Project", "Type"),
            Source::Trello => ("Board", "List"),
            Source::GitHub => ("Repository", ""),
        };
        div()
            .id("new-ticket")
            .size_full()
            .overflow_y_scroll()
            .bg(cx.theme().colors.editor)
            .child(
                h_flex().w_full().justify_center().child(
                    v_flex()
                        .w_full()
                        .max_w(rems_from_px(820.))
                        .p_6()
                        .gap_4()
                        .child(Label::new("New ticket").size(LabelSize::Title).semibold())
                        .when(self.sources.len() > 1, |this| {
                            this.child(
                                row("Service").child(
                                    pick(
                                        "new-source",
                                        &sources,
                                        at.unwrap_or(0),
                                        set(|this, ix, cx| {
                                            this.source = this.sources[ix];
                                            this.load_places(cx);
                                        }),
                                    )
                                    .icon(self.source.icon()),
                                ),
                            )
                        })
                        .child(row(place).child(pick(
                            "new-place",
                            &self.places,
                            self.place,
                            set(|this, ix, cx| this.choose_place(ix, cx)),
                        )))
                        .when(!kind.is_empty(), |this| {
                            this.child(row(kind).child(pick(
                                "new-kind",
                                &self.kinds,
                                self.kind,
                                set(|this, ix, _| this.kind = ix),
                            )))
                        })
                        .child(self.title.clone())
                        .child(self.body.clone())
                        .child(
                            h_flex()
                                .gap_2()
                                .child(Switch::new("new-mine", self.mine).on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.mine = !this.mine;
                                        cx.notify();
                                    },
                                )))
                                .child(Label::new("Assign it to me").size(LabelSize::Small)),
                        )
                        .children(
                            self.issue
                                .clone()
                                .map(|issue| div().text_color(Color::Danger.hsla(cx)).child(issue)),
                        )
                        .child(
                            h_flex().gap_2().child(
                                Button::new(
                                    "new-create",
                                    if self.busy {
                                        "Creating…"
                                    } else {
                                        "Create ticket"
                                    },
                                )
                                .style(ButtonStyle::Filled)
                                .icon(IconName::Plus)
                                .disabled(!self.ready(cx))
                                .on_click(cx.listener(|this, _, _, cx| this.create(cx))),
                            ),
                        ),
                ),
            )
    }
}
