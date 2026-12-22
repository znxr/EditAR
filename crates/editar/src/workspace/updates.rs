use gpui::{Global, PromptLevel};
use updater::{Check, Install, Release, feed, install};

use super::*;
use crate::{desktop, language::store};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const PAGE: &str = "https://github.com/znxr/EditAR";
const FIRST: Duration = Duration::from_secs(5);
const AGAIN: Duration = Duration::from_secs(6 * 3600);
const READY: Duration = Duration::from_secs(120);

#[derive(Clone, PartialEq)]
pub enum Status {
    Idle,
    Checking,
    Current,
    Unsupported,
    Available(Release),
    Downloading(Release, u8),
    Restarting(Release),
    Failed(Release, String),
    Unknown(String),
}

pub struct Updates {
    pub status: Status,
    pub install: Install,
    hidden: bool,
}

impl Global for Updates {}

impl Updates {
    fn busy(&self) -> bool {
        matches!(
            self.status,
            Status::Checking | Status::Downloading(..) | Status::Restarting(_)
        )
    }

    fn release(&self) -> Option<&Release> {
        match &self.status {
            Status::Available(release)
            | Status::Downloading(release, _)
            | Status::Restarting(release)
            | Status::Failed(release, _) => Some(release),
            _ => None,
        }
    }

    pub fn describe(&self) -> String {
        match &self.status {
            Status::Idle => format!("You have EditAR {VERSION}."),
            Status::Checking => "Looking for a new version…".into(),
            Status::Current => format!("EditAR {VERSION} is the latest version."),
            Status::Unsupported => "New versions are not published for this system yet.".into(),
            Status::Available(release) => format!(
                "EditAR {} is ready to install. You have {VERSION}.",
                release.version
            ),
            Status::Downloading(release, done) => {
                format!("Downloading EditAR {}… {done} %", release.version)
            }
            Status::Restarting(release) => format!("Starting EditAR {}…", release.version),
            Status::Failed(release, error) => format!(
                "EditAR {} was not installed. {}.",
                release.version,
                sentence(error)
            ),
            Status::Unknown(error) => format!(
                "It was not possible to look for updates. {}.",
                sentence(error)
            ),
        }
    }
}

fn sentence(text: &str) -> String {
    let mut rest = text.trim_end_matches('.').chars();
    rest.next().map_or(String::new(), |first| {
        first.to_uppercase().chain(rest).collect()
    })
}

fn set(status: Status, cx: &mut App) {
    cx.global_mut::<Updates>().status = status;
    cx.refresh_windows();
}

pub fn init(cx: &mut App) {
    let install = install::detect();
    let own = install.clone();
    cx.background_spawn(async move {
        install::clean_stale(&own);
        if let Install::AppImage(path) = &own {
            desktop::keep_entry(path);
        }
    })
    .detach();
    cx.set_global(Updates {
        status: Status::Idle,
        install,
        hidden: false,
    });
    cx.spawn(async move |cx| {
        let mut wait = FIRST;
        loop {
            cx.background_executor().timer(wait).await;
            wait = AGAIN;
            let going = cx.update(|cx| {
                if !ui::DEV
                    && settings::flag("updates", cx)
                    && cx.global::<Updates>().release().is_none()
                {
                    check(false, cx);
                }
            });
            if going.is_err() {
                return;
            }
        }
    })
    .detach();
}

pub fn check(asked: bool, cx: &mut App) {
    if cx.global::<Updates>().busy() {
        return;
    }
    let before = cx.global::<Updates>().status.clone();
    set(Status::Checking, cx);
    let work = git::query(cx, || {
        feed::check(
            |url| {
                let file =
                    settings::cache_dir().join(format!("versions-{}.json", std::process::id()));
                std::fs::create_dir_all(settings::cache_dir())
                    .map_err(|error| error.to_string())?;
                let found = store::download(url, &file)
                    .and_then(|_| std::fs::read(&file).map_err(|error| error.to_string()));
                let _ = std::fs::remove_file(&file);
                found
            },
            VERSION,
        )
    });
    cx.spawn(async move |cx| {
        let found = work.await;
        cx.update(|cx| {
            let status = match found {
                Ok(Check::Available(release)) => {
                    cx.global_mut::<Updates>().hidden = false;
                    Status::Available(release)
                }
                Ok(Check::UpToDate) => Status::Current,
                Ok(Check::Unsupported) => Status::Unsupported,
                Err(error) if asked => Status::Unknown(error),
                Err(_) => before,
            };
            set(status, cx);
        })
        .ok();
    })
    .detach();
}

fn open_windows(cx: &App) -> Vec<Entity<Workspace>> {
    cx.windows()
        .into_iter()
        .filter_map(|window| window.downcast::<Workspace>()?.entity(cx).ok())
        .collect()
}

fn unkept(cx: &App) -> Option<SharedString> {
    let editors = open_windows(cx)
        .into_iter()
        .flat_map(|window| window.read(cx).editors())
        .collect::<Vec<_>>();
    editors
        .into_iter()
        .find(|editor| editor.read(cx).buffer.is_dirty() && !history::can_hold(editor.read(cx)))
        .map(|editor| editor.read(cx).title.clone())
}

fn install(cx: &mut App) {
    let Some(release) = cx
        .global::<Updates>()
        .release()
        .cloned()
        .filter(|_| !cx.global::<Updates>().busy())
    else {
        return;
    };
    let target = cx.global::<Updates>().install.clone();
    set(Status::Downloading(release.clone(), 0), cx);
    let prepared = match install::prepare(&target).and_then(|prepared| {
        if feed::allowed(&release.artifact.url) {
            Ok(prepared)
        } else {
            Err("the address of the download is not safe".into())
        }
    }) {
        Ok(prepared) => prepared,
        Err(error) => return set(Status::Failed(release, error), cx),
    };
    let (artifact, payload) = (release.artifact.clone(), prepared.payload.clone());
    let work = git::query(cx, move || {
        store::download(&artifact.url, &payload).and_then(|_| feed::verify(&payload, &artifact))
    });
    let (payload, size) = (prepared.payload.clone(), release.artifact.size.max(1));
    let shown = release.clone();
    let progress = cx.spawn(async move |cx| {
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(200))
                .await;
            let done = std::fs::metadata(&payload)
                .map_or(0, |data| (data.len() * 100 / size).min(100) as u8);
            let status = Status::Downloading(shown.clone(), done);
            if cx
                .update(|cx| {
                    if cx.global::<Updates>().status != status {
                        set(status, cx)
                    }
                })
                .is_err()
            {
                return;
            }
        }
    });
    cx.spawn(async move |cx| {
        let outcome = work.await;
        drop(progress);
        if let Err(error) = outcome {
            prepared.discard();
            return cx
                .update(|cx| set(Status::Failed(release, error), cx))
                .unwrap_or_default();
        }
        let ready = cx.update(|cx| match unkept(cx) {
            Some(name) => {
                set(
                    Status::Failed(
                        release.clone(),
                        format!("{name} has changes that can't be kept. Save it and try again"),
                    ),
                    cx,
                );
                false
            }
            None => {
                set(Status::Restarting(release.clone()), cx);
                let windows = open_windows(cx);
                windows
                    .iter()
                    .for_each(|window| window.read(cx).hold_all(cx));
                let roots: Vec<PathBuf> = windows
                    .iter()
                    .flat_map(|window| {
                        let window = window.read(cx);
                        match window.folders.first() {
                            Some(folder) => vec![folder.root.to_path_buf()],
                            None => {
                                let items = window.all_items();
                                items.filter_map(|item| item.path(cx)).collect()
                            }
                        }
                    })
                    .collect();
                settings::update_state(|state| state["resume"] = json!(roots));
                true
            }
        });
        if !ready.unwrap_or(false) {
            return prepared.discard();
        }
        let setup = matches!(target, Install::WindowsSetup(_));
        let applied = cx
            .background_spawn(async move {
                if setup {
                    prepared.run_setup()
                } else {
                    prepared.stage()?.launch(READY)
                }
            })
            .await;
        cx.update(|cx| match applied {
            Ok(()) => cx.quit(),
            Err(error) => {
                resume();
                set(Status::Failed(release, error), cx);
            }
        })
        .ok();
    })
    .detach();
}

pub fn resume() -> Vec<PathBuf> {
    let found = crate::language::lsp::strings(&settings::state()["resume"]).unwrap_or_default();
    if !found.is_empty() {
        settings::update_state(|state| state["resume"] = Value::Null);
    }
    found
        .into_iter()
        .map(PathBuf::from)
        .filter(|root| root.exists())
        .collect()
}

pub fn greet(window: &mut Workspace, cx: &mut Context<Workspace>) {
    let before = settings::state()["version"].as_str().map(str::to_string);
    if before.as_deref() == Some(VERSION) {
        return;
    }
    settings::update_state(|state| state["version"] = json!(VERSION));
    if before.is_some_and(|before| feed::is_newer(VERSION, &before)) {
        window.toast(format!("EditAR was updated to {VERSION}"), false, cx);
    }
}

impl Workspace {
    pub fn start_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !cx.global::<Updates>().install.can_update() {
            return cx.open_url(&format!("{PAGE}/releases/latest"));
        }
        if cx.global::<Updates>().release().is_none() {
            window.dispatch_action(Box::new(CheckForUpdates), cx);
            return;
        }
        let own = window.window_handle();
        cx.defer(move |cx| {
            let windows = open_windows(cx);
            let count: usize = windows
                .iter()
                .map(|window| window.read(cx).terminals.read(cx).busy(cx))
                .sum();
            let agent = windows
                .iter()
                .any(|window| window.read(cx).agent.read(cx).is_busy());
            let what = match (count, agent) {
                (0, false) => return install(cx),
                (0, true) => "The agent is still working".to_string(),
                (count, agent) => format!(
                    "{}{} still running something",
                    if count == 1 {
                        "A terminal".to_string()
                    } else {
                        format!("{count} terminals")
                    },
                    if agent {
                        " and the agent are"
                    } else if count == 1 {
                        " is"
                    } else {
                        " are"
                    }
                ),
            };
            let asked = own.update(cx, |_, window, cx| {
                window.prompt(
                    PromptLevel::Warning,
                    &what,
                    Some("Updating restarts EditAR and stops it. Your files and tabs come back."),
                    &["Update anyway", "Later"],
                    cx,
                )
            });
            cx.spawn(async move |cx| {
                if let Ok(answer) = asked
                    && answer.await == Ok(0)
                {
                    cx.update(install).ok();
                }
            })
            .detach();
        });
    }

    pub(super) fn render_update(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let updates = cx
            .try_global::<Updates>()
            .filter(|updates| !updates.hidden)?;
        let (text, color) = match &updates.status {
            Status::Available(release) => (format!("Update {}", release.version), Color::Accent),
            Status::Downloading(_, done) => (format!("Updating {done} %"), Color::Accent),
            Status::Restarting(_) => ("Restarting…".into(), Color::Accent),
            Status::Failed(..) => ("Not updated".into(), Color::Warning),
            _ => return None,
        };
        let busy = updates.busy();
        Some(
            h_flex()
                .id("update-pill")
                .flex_none()
                .h(ButtonSize::Compact.height())
                .px_2()
                .mr_1()
                .gap_1p5()
                .rounded_full()
                .border_1()
                .border_color(color.hsla(cx).opacity(0.45))
                .bg(color
                    .hsla(cx)
                    .opacity(if self.update_open { 0.2 } else { 0.1 }))
                .cursor_pointer()
                .hover(|style| style.bg(cx.theme().colors.element_hover))
                .child(if busy {
                    Spinner::new()
                        .id("update-busy")
                        .size(IconSize::XSmall)
                        .into_any_element()
                } else {
                    Icon::new(IconName::Download)
                        .size(IconSize::Small)
                        .color(color)
                        .into_any_element()
                })
                .child(
                    Label::new(text)
                        .size(LabelSize::Small)
                        .color(Color::Default),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.update_open = !this.update_open;
                    cx.notify();
                }))
                .into_any_element(),
        )
    }

    pub(super) fn render_update_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let updates = cx
            .try_global::<Updates>()
            .filter(|updates| self.update_open && !updates.hidden)?;
        let release = updates.release()?;
        let (title, detail) = match &updates.status {
            Status::Available(_) if updates.install.can_update() => (
                format!("EditAR {} is here", release.version),
                format!(
                    "You have {VERSION}. It restarts by itself: your projects, tabs and unsaved changes come back."
                ),
            ),
            Status::Available(_) => (
                format!("EditAR {} is here", release.version),
                format!(
                    "You have {VERSION}. This copy was not installed from a release, so download the new one from its page."
                ),
            ),
            Status::Failed(_, error) => (
                format!("EditAR {} was not installed", release.version),
                format!("{}. You are still using {VERSION}.", sentence(error)),
            ),
            _ => (
                format!("Installing EditAR {}", release.version),
                format!("{} Keep working, it takes a moment.", updates.describe()),
            ),
        };
        let notes = format!("{PAGE}/releases/tag/v{}", release.version);
        let button = |id: &'static str, label: &'static str, style: ButtonStyle| {
            Button::new(id, label)
                .size(ButtonSize::Compact)
                .style(style)
        };
        let go = if !updates.install.can_update() {
            "Open the download page"
        } else if matches!(updates.status, Status::Failed(..)) {
            "Try again"
        } else {
            "Update and restart"
        };
        let actions = h_flex()
            .w_full()
            .gap_1()
            .when(!updates.busy(), |this| {
                this.child(
                    button("update-go", go, ButtonStyle::Filled)
                        .on_click(cx.listener(|this, _, window, cx| this.start_update(window, cx))),
                )
            })
            .child(
                button("update-notes", "What's new", ButtonStyle::Subtle)
                    .on_click(move |_, _, cx| cx.open_url(&notes)),
            )
            .when(!updates.busy(), |this| {
                this.child(
                    button("update-later", "Later", ButtonStyle::Ghost).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.update_open = false;
                            cx.global_mut::<Updates>().hidden = true;
                            cx.refresh_windows();
                        },
                    )),
                )
            });
        Some(
            v_flex()
                .id("update-card")
                .absolute()
                .top(ui::density_rems(46., 37., cx))
                .right(rems_from_px(10.))
                .w(rems_from_px(360.))
                .p_3()
                .gap_2()
                .font_ui(cx)
                .elevation_1(cx)
                .border_color(cx.theme().colors.accent.opacity(0.5))
                .occlude()
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Icon::new(IconName::Download)
                                .size(IconSize::Small)
                                .color(Color::Accent),
                        )
                        .child(Label::new(title).medium()),
                )
                .child(
                    div()
                        .w_full()
                        .text_size(LabelSize::Small.px())
                        .line_height(rems_from_px(17.))
                        .text_color(cx.theme().colors.text_muted)
                        .child(detail),
                )
                .child(actions)
                .into_any_element(),
        )
    }
}
