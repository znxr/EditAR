#![recursion_limit = "512"]
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod actions;
mod agent;
mod api;
mod avatar;
mod caption_buttons;
mod cli;
mod commands;
mod copilot;
mod crash;
mod cryo;
mod debug;
mod desktop;
mod dialog;
mod docker;
mod editor;
mod explorer;
mod fuzzy;
mod git;
mod guard;
mod hunt;
mod language;
mod motion;
mod onboarding;
mod os;
mod palette;
mod remote;
mod report;
mod search;
mod services;
mod settings;
mod terminal;
mod tests;
mod tickets;
mod trace;
mod trust;
mod viewer;
mod vim;
mod web;
mod window_frame;
mod workspace;

use std::path::{Path, PathBuf};

use assets::Assets;
use futures::StreamExt;
use gpui::{
    App, AppContext, Application, Bounds, Focusable, TitlebarOptions, WindowBounds,
    WindowDecorations, WindowHandle, WindowOptions, point, px, size,
};
use workspace::Workspace;

pub fn open_window(root: Option<PathBuf>, cx: &mut App) {
    create_window(root, cx);
}

fn create_window(root: Option<PathBuf>, cx: &mut App) -> Option<WindowHandle<Workspace>> {
    let wanted = size(px(1440.), px(900.));
    let fitted = cx.primary_display().map_or(wanted, |display| {
        let screen = display.bounds().size;
        size(
            wanted.width.min(screen.width - px(48.)),
            wanted.height.min(screen.height - px(120.)),
        )
    });
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, fitted, cx))),
        titlebar: Some(TitlebarOptions {
            title: Some(ui::NAME.into()),
            appears_transparent: true,
            traffic_light_position: cfg!(target_os = "macos").then_some(point(px(14.), px(12.))),
        }),
        window_min_size: Some(size(px(720.), px(480.))),
        window_decorations: Some(WindowDecorations::Client),
        app_id: Some(format!("dev.editar.{}", ui::NAME)),
        ..Default::default()
    };
    let opened = cx.open_window(options, |window, cx| {
        ui::apply_ui_scale(window, cx);
        let view = cx.new(|cx| Workspace::new(root, window, cx));
        if window.focused(cx).is_none() {
            window.focus(&view.focus_handle(cx));
        }
        view
    });
    opened
        .inspect_err(|error| eprintln!("editar: the window could not open: {error:#}"))
        .ok()
}

fn windows(cx: &App) -> Vec<WindowHandle<Workspace>> {
    let active = cx.active_window();
    let mut all: Vec<_> = cx
        .windows()
        .into_iter()
        .filter_map(|window| window.downcast::<Workspace>())
        .collect();
    all.sort_by_key(|window| Some((*window).into()) != active);
    all
}

fn window_for(folder: &Path, exact: bool, cx: &mut App) -> Option<WindowHandle<Workspace>> {
    windows(cx).into_iter().find(|window| {
        window.read(cx).is_ok_and(|workspace| {
            if exact {
                workspace.has_root(folder)
            } else {
                workspace.holds(folder)
            }
        })
    })
}

fn blank(cx: &mut App) -> Option<WindowHandle<Workspace>> {
    windows(cx)
        .into_iter()
        .find(|window| window.read(cx).is_ok_and(Workspace::is_blank))
}

fn open_request(request: cli::Request, cx: &mut App) {
    let mut last = None;
    for folder in &request.folders {
        if let Some(window) = last
            .or(windows(cx).first().copied())
            .filter(|_| request.add)
        {
            let _ = window.update(cx, |workspace, window, cx| {
                workspace.add_folder(folder.clone(), window, cx)
            });
            last = Some(window);
            continue;
        }
        let known = window_for(folder, true, cx).filter(|_| !request.new_window);
        last = known.or_else(|| {
            let window = blank(cx)?;
            window
                .update(cx, |workspace, window, cx| {
                    workspace.open_root(folder.clone(), window, cx)
                })
                .ok()?;
            Some(window)
        });
        last = last.or_else(|| create_window(Some(folder.clone()), cx));
    }
    for (path, line, column) in request.files {
        let window = last
            .or_else(|| {
                (!request.new_window)
                    .then(|| window_for(&path, false, cx).or(windows(cx).first().copied()))
                    .flatten()
            })
            .or_else(|| create_window(None, cx));
        last = window;
        let guard = request
            .guard
            .as_ref()
            .and_then(|stream| stream.try_clone().ok());
        if let Some(window) = window {
            let target = line.map(|line| workspace::Target::Line(line, column.unwrap_or(1)));
            let _ = window.update(cx, |workspace, window, cx| {
                workspace.open(path.clone(), target, window, cx);
                if let Some(guard) = guard {
                    workspace.wait_for(os::real(&path).unwrap_or(path), Box::new(guard));
                }
            });
        }
    }
    if let Some((left, right)) = request.diff {
        let window = windows(cx)
            .first()
            .copied()
            .or_else(|| create_window(None, cx));
        last = window;
        if let Some(window) = window {
            let _ = window.update(cx, |workspace, window, cx| {
                let side = git::diff::Side::Disk;
                workspace.open_diff(
                    right.clone(),
                    "compare",
                    side(left),
                    side(right),
                    window,
                    cx,
                )
            });
        }
    }
    if last.is_none() {
        last = if request.new_window {
            None
        } else {
            windows(cx).first().copied()
        };
        last = last.or_else(|| create_window(None, cx));
    }
    if let Some(window) = last {
        let _ = window.update(cx, |_, window, _| window.activate_window());
    }
    cx.activate(true);
}

#[cfg(target_os = "macos")]
fn menus(cx: &mut App) {
    use gpui::{Menu, MenuItem};
    use workspace::*;
    let menu = |name: &'static str, items: Vec<MenuItem>| Menu {
        name: name.into(),
        items,
    };
    cx.set_menus(vec![
        menu(
            "EditAR",
            vec![
                MenuItem::action("About EditAR", OpenAbout),
                MenuItem::action("Check for Updates…", CheckForUpdates),
                MenuItem::separator(),
                MenuItem::action("Settings…", OpenSettings),
                MenuItem::action("Keyboard Shortcuts", OpenKeymap),
                MenuItem::separator(),
                MenuItem::action("Quit EditAR", Quit),
            ],
        ),
        menu(
            "File",
            vec![
                MenuItem::action("New File", NewFile),
                MenuItem::action("New Window", NewWindow),
                MenuItem::separator(),
                MenuItem::action("Open File…", OpenFile),
                MenuItem::action("Open Folder…", OpenFolder),
                MenuItem::action("Open Recent…", OpenRecent),
                MenuItem::separator(),
                MenuItem::action("Save", Save),
                MenuItem::action("Save As…", SaveAs),
                MenuItem::action("Close Tab", CloseTab),
            ],
        ),
        menu(
            "Go",
            vec![
                MenuItem::action("Go to File…", OpenFiles),
                MenuItem::action("Command Palette…", OpenPalette),
                MenuItem::action("Go to Symbol…", GoToSymbol),
                MenuItem::action("Go to Line…", GoToLine),
            ],
        ),
        menu(
            "View",
            vec![
                MenuItem::action("Sidebar", ToggleSidebar),
                MenuItem::action("Terminal", ToggleTerminal),
                MenuItem::action("Agent", ToggleAgent),
                MenuItem::separator(),
                MenuItem::action("Full Screen", ToggleFullScreen),
            ],
        ),
    ]);
}

fn main() {
    guard::supervise();
    remote::run_there();
    workspace::bridge::pipe();
    let Some(start) = cli::start() else {
        return;
    };
    updater::install::adopt();
    crash::watch();
    let app = Application::new().with_assets(Assets);
    let opened = start.sender.clone();
    app.on_open_urls(move |urls| {
        let paths: Vec<_> = urls
            .iter()
            .filter_map(|url| language::lsp::from_uri(url))
            .collect();
        let _ = opened.unbounded_send(cli::Request::of(paths));
    });
    app.run(move |cx| {
        if let Err(error) = cx.text_system().add_fonts(Assets::fonts()) {
            eprintln!("editar: the bundled fonts did not load: {error:#}");
        }
        theme::init(cx);
        settings::themes::load(cx);
        if let Some(issue) = settings::load(cx) {
            eprintln!("editar: {issue}");
        }
        ui::init(cx);
        settings::keymap::init(cx);
        workspace::bridge::listen(cx);
        dialog::init(cx);
        vim::view::init(cx);
        avatar::init(cx);
        viewer::pictures::init(cx);
        cx.intercept_keystrokes(|event, window, cx| {
            let workspace = window.root::<Workspace>().flatten();
            let held = workspace.as_ref().is_some_and(|workspace| {
                workspace.update(cx, |workspace, _| !workspace.press(&event.keystroke))
            });
            if held && settings::keymap::runs_once(&event.keystroke, cx) {
                return cx.stop_propagation();
            }
            settings::enter(
                workspace
                    .and_then(|workspace| workspace.read(cx).root.clone())
                    .as_deref(),
                cx,
            );
        })
        .detach();
        cx.on_app_quit(|_| {
            crash::left_well();
            async {}
        })
        .detach();
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let cli::Start {
            mut request,
            mut incoming,
            ready,
            ..
        } = start;
        trust::add(&[]);
        workspace::updates::init(cx);
        #[cfg(target_os = "macos")]
        menus(cx);
        if request.is_empty() {
            request = cli::Request::of(workspace::updates::resume());
        }
        let first = onboarding::is_due() && request.files.is_empty() && request.diff.is_none();
        open_request(request, cx);
        if let Some(window) = windows(cx).first().filter(|_| first) {
            let _ = window.update(cx, |workspace, window, cx| workspace.start_tour(window, cx));
        }
        workspace::history::tidy(cx);
        if let Some(window) = windows(cx).first() {
            let _ = window.update(cx, |workspace, window, cx| {
                workspace.recover(true, window, cx);
                workspace.ask_about_crash(window, cx);
                workspace::updates::greet(workspace, cx);
                if let Some(ready) = ready {
                    window.defer(cx, move |_, _| updater::install::mark_ready(&ready));
                }
            });
        }
        cx.spawn(async move |cx| {
            while let Some(request) = incoming.next().await {
                if cx.update(|cx| open_request(request, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    });
}
