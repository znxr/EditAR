use std::path::PathBuf;

use gpui::{AnyView, ClipboardItem, WeakEntity};
use ui::prelude::*;

use crate::{
    avatar::avatar,
    git::diff::Side,
    git::{self, Git},
    workspace::act,
};

struct Info {
    author: String,
    email: String,
    time: i64,
    date: String,
    parent: Option<String>,
    message: String,
    stat: String,
}

pub struct CommitCard {
    git: Entity<Git>,
    hash: SharedString,
    file: Option<PathBuf>,
    info: Option<Info>,
}

fn load(root: &std::path::Path, hash: &str) -> Option<Info> {
    let format = "--format=%an%x1f%ae%x1f%at%x1f%ad%x1f%P%x1f%B%x1f";
    let date = "--date=format-local:%d %b %Y, %H:%M";
    let text = git::run(
        root,
        &[
            "show",
            "--shortstat",
            "--first-parent",
            "-m",
            date,
            format,
            hash,
        ],
    )
    .ok()?;
    let fields: Vec<&str> = text.splitn(7, '\x1f').collect();
    let [author, email, time, date, parents, message, stat] = fields[..] else {
        return None;
    };
    Some(Info {
        author: author.into(),
        email: email.into(),
        time: time.parse().ok()?,
        date: date.into(),
        parent: parents
            .split(' ')
            .next()
            .filter(|hash| !hash.is_empty())
            .map(str::to_string),
        message: message.trim().into(),
        stat: stat.trim().into(),
    })
}

impl CommitCard {
    pub fn build(
        git: WeakEntity<Git>,
        hash: SharedString,
        file: Option<PathBuf>,
    ) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
        move |_, cx| {
            let Some(git) = git.upgrade() else {
                return cx.new(|_| gpui::EmptyView).into();
            };
            let (hash, file) = (hash.clone(), file.clone());
            cx.new(|cx: &mut Context<Self>| {
                if let Some(root) = git.read(cx).root.clone() {
                    let wanted = hash.clone();
                    let info = git::query(cx, move || load(&root, &wanted));
                    cx.spawn(async move |this, cx| {
                        let info = info.await;
                        this.update(cx, |this: &mut Self, cx| {
                            this.info = info;
                            cx.notify();
                        })
                        .ok();
                    })
                    .detach();
                }
                Self {
                    git,
                    hash,
                    file,
                    info: None,
                }
            })
            .into()
        }
    }
}

impl Render for CommitCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let remote = self.git.read(cx).web.clone();
        let github = self.git.read(cx).on_github();
        let short: String = self.hash.chars().take(8).collect();
        let card = v_flex()
            .mt_1()
            .w(rems_from_px(440.))
            .font_ui(cx)
            .text_color(colors.text)
            .elevation_1(cx)
            .rounded_lg()
            .occlude();
        let Some(info) = &self.info else {
            return card.p_3().child(
                h_flex()
                    .gap_2()
                    .child(Spinner::new().id("card-loading").size(IconSize::XSmall))
                    .child(
                        Label::new(format!("Loading {short}…"))
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    ),
            );
        };
        let (title, body) = info.message.split_once('\n').unwrap_or((&info.message, ""));
        let body = body.trim().to_string();
        let copied = self.hash.to_string();
        let revealed = self.hash.clone();
        let picture = avatar(&info.author, &info.email, github, 36., cx);
        let button = |id: &'static str, label: &'static str, icon: IconName| {
            Button::new(id, label)
                .icon(icon)
                .size(ButtonSize::Compact)
                .style(ButtonStyle::Ghost)
        };
        let diff = self.file.clone().and_then(|path| {
            let relative = self.git.read(cx).relative(&path)?;
            let left = info.parent.as_ref().map_or(Side::Empty, |parent| {
                Side::Object(format!("{parent}:{relative}"))
            });
            Some((
                path,
                short.clone(),
                left,
                Side::Object(format!("{}:{relative}", self.hash)),
            ))
        });
        card.child(
            h_flex().items_start().p_3().gap_3().child(picture).child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(Label::new(info.author.clone()).semibold())
                            .child(
                                Label::new(info.email.clone())
                                    .size(LabelSize::XSmall)
                                    .color(Color::Placeholder)
                                    .truncate(),
                            ),
                    )
                    .child(
                        Label::new(format!("{}  ·  {}", git::ago(info.time), info.date))
                            .size(LabelSize::XSmall)
                            .color(Color::Muted),
                    ),
            ),
        )
        .child(ui::Faded::new(
            "card-message",
            v_flex()
                .px_3()
                .pb_3()
                .gap_1p5()
                .max_h(rems_from_px(220.))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .line_height(rems_from_px(19.))
                        .child(title.to_string()),
                )
                .when(!body.is_empty(), |this| {
                    this.child(
                        div()
                            .text_size(rems_from_px(12.5))
                            .line_height(rems_from_px(18.))
                            .text_color(colors.text_muted)
                            .child(body),
                    )
                }),
        ))
        .when(!info.stat.is_empty(), |this| {
            this.child(
                div().px_3().pb_2().child(
                    Label::new(info.stat.clone())
                        .size(LabelSize::XSmall)
                        .color(Color::Placeholder),
                ),
            )
        })
        .child(
            h_flex()
                .px_1p5()
                .py_1()
                .gap_0p5()
                .border_t_1()
                .border_color(colors.border_variant)
                .child(
                    button("card-copy", "", IconName::Copy)
                        .tooltip(format!("Copy {short}"))
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))
                        }),
                )
                .child(
                    Label::new(short.clone())
                        .size(LabelSize::XSmall)
                        .color(Color::Accent)
                        .mono(),
                )
                .child(div().flex_1())
                .children(diff.map(|(path, note, left, right)| {
                    button("card-diff", "Changes", IconName::GitCompare).on_click(
                        move |_, window, cx| {
                            let (path, note, left, right) =
                                (path.clone(), note.clone(), left.clone(), right.clone());
                            act(window, cx, move |workspace, window, cx| {
                                workspace.open_diff(path, &note, left, right, window, cx)
                            });
                        },
                    )
                }))
                .children(self.file.clone().map(|path| {
                    button("card-history", "File history", IconName::History).on_click(
                        move |_, window, cx| {
                            let path = path.clone();
                            act(window, cx, move |workspace, window, cx| {
                                workspace.open_graph(Some(path), window, cx)
                            });
                        },
                    )
                }))
                .child(button("card-graph", "Graph", IconName::Workflow).on_click(
                    move |_, window, cx| {
                        let hash = revealed.clone();
                        act(window, cx, move |workspace, window, cx| {
                            workspace.reveal_commit(hash, window, cx)
                        });
                    },
                ))
                .children(remote.map(|web| {
                    let url = format!("{web}/commit/{}", self.hash);
                    button("card-web", "", IconName::ExternalLink)
                        .tooltip("Open in the browser")
                        .on_click(move |_, _, cx| crate::os::browse(&url, cx))
                })),
        )
    }
}
