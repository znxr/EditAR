pub mod panel;

use std::{
    collections::HashMap,
    ops::Range,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::Duration,
};

use alacritty_terminal::{
    Term,
    event::{Event, EventListener, WindowSize},
    event_loop::{EventLoop, EventLoopSender, Msg},
    grid::{Dimensions, Scroll},
    index::{Column, Point as Cell, Side},
    selection::{Selection, SelectionType},
    sync::FairMutex,
    term::{Config, TermMode, cell::Flags, viewport_to_point},
    tty::{self, Shell},
    vte::ansi::{Color as Ansi, CursorShape, NamedColor, Rgb},
};
use futures::{
    StreamExt,
    channel::mpsc::{UnboundedSender, unbounded},
};
use gpui::{
    Bounds, ClipboardItem, ContentMask, CursorStyle, DispatchPhase, EventEmitter, FocusHandle,
    Focusable, FontStyle, HitboxBehavior, Keystroke, Modifiers, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ScrollWheelEvent, Subscription, TextRun, TouchPhase,
    UnderlineStyle, canvas, fill, font, point, rgb, size,
};
use regex::Regex;
use ui::prelude::*;

use crate::{
    settings,
    workspace::{Target, act},
};

const INSET: Pixels = px(8.);

gpui::actions!(
    terminal,
    [
        CopyText,
        PasteText,
        ClearTerminal,
        ScrollPageUp,
        ScrollPageDown,
        SelectAllText
    ]
);

#[derive(Clone, PartialEq, Debug)]
pub struct Profile {
    pub name: String,
    pub program: String,
    pub args: Vec<String>,
}

pub fn shells(cx: &App) -> Vec<Profile> {
    let own = std::env::var("SHELL").unwrap_or("/bin/sh".into());
    let listed = std::fs::read_to_string("/etc/shells").unwrap_or_default();
    let extra = ["fish", "nu", "pwsh", "zsh", "bash"]
        .iter()
        .filter_map(|name| crate::language::lsp::on_path(name))
        .map(|path| path.to_string_lossy().into_owned());
    let mut out: Vec<Profile> = Vec::new();
    if cfg!(windows) {
        let chosen =
            Some(PathBuf::from(settings::text("terminal_shell", cx))).filter(|path| path.is_file());
        for path in chosen.into_iter().chain(
            ["pwsh", "powershell", "cmd", "nu"]
                .iter()
                .filter_map(|name| crate::os::on_path(name)),
        ) {
            let name = path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            if out.iter().all(|profile| profile.name != name) {
                out.push(Profile {
                    name,
                    program: path.to_string_lossy().into_owned(),
                    args: Vec::new(),
                });
            }
        }
        return out;
    }
    let chosen = settings::text("terminal_shell", cx);
    let all = [chosen, own]
        .into_iter()
        .chain(listed.lines().map(str::to_string))
        .chain(extra);
    for path in all.filter(|path| path.starts_with('/') && Path::new(path).is_file()) {
        let name = path.rsplit('/').next().unwrap_or_default().to_string();
        let useful = ![
            "git-shell",
            "rbash",
            "nologin",
            "systemd-home-fallback-shell",
        ]
        .contains(&name.as_str());
        if useful && out.iter().all(|profile| profile.name != name) {
            out.push(Profile {
                name,
                program: path,
                args: Vec::new(),
            });
        }
    }
    out
}

#[derive(Clone)]
struct Proxy(UnboundedSender<Event>);

impl EventListener for Proxy {
    fn send_event(&self, event: Event) {
        let _ = self.0.unbounded_send(event);
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Grid {
    columns: usize,
    lines: usize,
    cell: gpui::Size<Pixels>,
}

impl Dimensions for Grid {
    fn total_lines(&self) -> usize {
        self.lines
    }
    fn screen_lines(&self) -> usize {
        self.lines
    }
    fn columns(&self) -> usize {
        self.columns
    }
}

impl Grid {
    fn window(self) -> WindowSize {
        WindowSize {
            num_lines: self.lines as u16,
            num_cols: self.columns as u16,
            cell_width: f32::from(self.cell.width) as u16,
            cell_height: f32::from(self.cell.height) as u16,
        }
    }
}

pub enum TerminalEvent {
    Title,
    Closed,
    Focused,
}

pub struct TerminalView {
    term: Arc<FairMutex<Term<Proxy>>>,
    sender: EventLoopSender,
    pub title: SharedString,
    pub profile: Profile,
    pid: u32,
    cwd: PathBuf,
    grid: Grid,
    bounds: Bounds<Pixels>,
    exited: Option<i32>,
    link: Option<(i32, Range<usize>, String)>,
    looked: Option<Cell>,
    armed: bool,
    wheel: f32,
    pressed: Option<MouseButton>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<TerminalEvent> for TerminalView {}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Drop for TerminalView {
    fn drop(&mut self) {
        let _ = self.sender.send(Msg::Shutdown);
    }
}

fn links() -> &'static Regex {
    static FOUND: OnceLock<Regex> = OnceLock::new();
    FOUND.get_or_init(|| Regex::new(r#"https?://[^\s"'<>\x60]+[^\s"'<>\x60.,;:!?)\]]|(?:~|\.{1,2}|[\w@.-]+)?(?:/[\w@.+-]+)+(?::\d+){0,2}|[\w@.-]+\.\w{1,6}:\d+(?::\d+)?"#).expect("valid pattern"))
}

fn control(key: &Keystroke, mode: TermMode) -> Option<Vec<u8>> {
    let Modifiers {
        control,
        alt,
        shift,
        platform,
        ..
    } = key.modifiers;
    if platform {
        return None;
    }
    let composed = cfg!(windows)
        && control
        && alt
        && key
            .key_char
            .as_ref()
            .is_some_and(|typed| !typed.chars().any(char::is_control));
    let code = 1 + shift as u8 + 2 * alt as u8 + 4 * control as u8;
    let arrow = |letter: char| {
        if code > 1 {
            format!("\x1b[1;{code}{letter}")
        } else if mode.contains(TermMode::APP_CURSOR) && !"HF".contains(letter)
            || mode.contains(TermMode::APP_CURSOR)
        {
            format!("\x1bO{letter}")
        } else {
            format!("\x1b[{letter}")
        }
    };
    let tilde = |number: u8| {
        if code > 1 {
            format!("\x1b[{number};{code}~")
        } else {
            format!("\x1b[{number}~")
        }
    };
    let function = |letter: char| {
        if code > 1 {
            format!("\x1b[1;{code}{letter}")
        } else {
            format!("\x1bO{letter}")
        }
    };
    let text = match key.key.as_str() {
        "up" => arrow('A'),
        "down" => arrow('B'),
        "right" => arrow('C'),
        "left" => arrow('D'),
        "home" => arrow('H'),
        "end" => arrow('F'),
        "insert" => tilde(2),
        "delete" => tilde(3),
        "pageup" => tilde(5),
        "pagedown" => tilde(6),
        "f1" => function('P'),
        "f2" => function('Q'),
        "f3" => function('R'),
        "f4" => function('S'),
        "f5" => tilde(15),
        "f6" => tilde(17),
        "f7" => tilde(18),
        "f8" => tilde(19),
        "f9" => tilde(20),
        "f10" => tilde(21),
        "f11" => tilde(23),
        "f12" => tilde(24),
        "enter" if alt => "\x1b\r".into(),
        "enter" => "\r".into(),
        "escape" => "\x1b".into(),
        "tab" if shift => "\x1b[Z".into(),
        "tab" => "\t".into(),
        "backspace" if control => "\x08".into(),
        "backspace" if alt => "\x1b\x7f".into(),
        "backspace" => "\x7f".into(),
        "space" if control => "\0".into(),
        "space" => if alt { "\x1b " } else { " " }.into(),
        _ if composed => key.key_char.clone()?,
        name if control && name.len() == 1 => {
            let byte = name.as_bytes()[0].to_ascii_lowercase();
            let byte = match byte {
                b'a'..=b'z' => byte - b'a' + 1,
                b'[' | b'3' => 27,
                b'\\' | b'4' => 28,
                b']' | b'5' => 29,
                b'^' | b'6' => 30,
                b'_' | b'/' | b'7' => 31,
                b'2' | b'@' => 0,
                b'8' => 127,
                _ => return None,
            };
            let mut out = if alt { vec![27] } else { Vec::new() };
            out.push(byte);
            return Some(out);
        }
        _ => {
            let typed = key
                .key_char
                .clone()
                .or_else(|| (key.key.chars().count() == 1).then(|| key.key.clone()))
                .filter(|_| !control)?;
            let plain = cfg!(target_os = "macos") && !typed.eq_ignore_ascii_case(&key.key);
            if alt && typed.is_ascii() && !plain {
                format!("\x1b{typed}")
            } else {
                typed
            }
        }
    };
    Some(text.into_bytes())
}

fn tone(color: Ansi, bright: bool, cx: &App) -> Hsla {
    let theme = cx.theme();
    let colors = &theme.colors;
    let cube = |index: u8| -> Hsla {
        if index < 16 {
            return theme.ansi(index as usize);
        }
        if index >= 232 {
            let level = (index - 232) as u32 * 10 + 8;
            return rgb(level << 16 | level << 8 | level).into();
        }
        let step = |value: u8| {
            if value == 0 {
                0
            } else {
                value as u32 * 40 + 55
            }
        };
        let index = index - 16;
        rgb(step(index / 36) << 16 | step(index / 6 % 6) << 8 | step(index % 6)).into()
    };
    match color {
        Ansi::Spec(Rgb { r, g, b }) => rgb((r as u32) << 16 | (g as u32) << 8 | b as u32).into(),
        Ansi::Indexed(index) => cube(if bright && index < 8 {
            index + 8
        } else {
            index
        }),
        Ansi::Named(name) => match name {
            NamedColor::Foreground | NamedColor::BrightForeground => colors.text,
            NamedColor::Background => colors.editor,
            NamedColor::Cursor => colors.editor_cursor,
            NamedColor::DimForeground => colors.text_muted,
            other if (other as usize) < 16 => {
                cube((other as usize + if bright && (other as usize) < 8 { 8 } else { 0 }) as u8)
            }
            other => cube(
                (other as usize)
                    .saturating_sub(NamedColor::DimBlack as usize)
                    .min(7) as u8,
            )
            .opacity(0.7),
        },
    }
}

fn box_arms(c: char) -> Option<[u8; 4]> {
    Some(match c {
        '─' | '╌' | '┄' | '┈' => [0, 1, 0, 1],
        '│' | '╎' | '┆' | '┊' => [1, 0, 1, 0],
        '┌' | '╭' => [0, 1, 1, 0],
        '┐' | '╮' => [0, 0, 1, 1],
        '└' | '╰' => [1, 1, 0, 0],
        '┘' | '╯' => [1, 0, 0, 1],
        '├' => [1, 1, 1, 0],
        '┤' => [1, 0, 1, 1],
        '┬' => [0, 1, 1, 1],
        '┴' => [1, 1, 0, 1],
        '┼' => [1, 1, 1, 1],
        '━' => [0, 2, 0, 2],
        '┃' => [2, 0, 2, 0],
        '┏' => [0, 2, 2, 0],
        '┓' => [0, 0, 2, 2],
        '┗' => [2, 2, 0, 0],
        '┛' => [2, 0, 0, 2],
        '╴' => [0, 0, 0, 1],
        '╵' => [1, 0, 0, 0],
        '╶' => [0, 1, 0, 0],
        '╷' => [0, 0, 1, 0],
        _ => return None,
    })
}

fn drawn(c: char, cell: Bounds<Pixels>) -> Option<Vec<Bounds<Pixels>>> {
    let (w, h) = (cell.size.width, cell.size.height);
    let part = |x: f32, y: f32, a: f32, b: f32| {
        Bounds::new(cell.origin + point(w * x, h * y), size(w * a, h * b))
    };
    if let Some([up, right, down, left]) = box_arms(c) {
        let middle = cell.origin + point((w / 2.).floor(), (h / 2.).floor());
        let mut out = Vec::new();
        for (arm, vertical, first) in [
            (up, true, true),
            (right, false, false),
            (down, true, false),
            (left, false, true),
        ] {
            if arm == 0 {
                continue;
            }
            let thick = px(arm as f32);
            out.push(match (vertical, first) {
                (true, true) => Bounds::from_corners(
                    point(middle.x, cell.top()),
                    point(middle.x + thick, middle.y + thick),
                ),
                (true, false) => {
                    Bounds::from_corners(middle, point(middle.x + thick, cell.bottom()))
                }
                (false, true) => Bounds::from_corners(
                    point(cell.left(), middle.y),
                    point(middle.x + thick, middle.y + thick),
                ),
                (false, false) => {
                    Bounds::from_corners(middle, point(cell.right(), middle.y + thick))
                }
            });
        }
        return Some(out);
    }
    Some(match c {
        '█' => vec![part(0., 0., 1., 1.)],
        '▀' => vec![part(0., 0., 1., 0.5)],
        '▁'..='▇' => {
            let height = (c as u32 - '▀' as u32) as f32 / 8.;
            vec![part(0., 1. - height, 1., height)]
        }
        '▉'..='▏' => vec![part(0., 0., 1. - (c as u32 - '█' as u32) as f32 / 8., 1.)],
        '▐' => vec![part(0.5, 0., 0.5, 1.)],
        '▔' => vec![part(0., 0., 1., 0.125)],
        '▕' => vec![part(0.875, 0., 0.125, 1.)],
        '▖' => vec![part(0., 0.5, 0.5, 0.5)],
        '▗' => vec![part(0.5, 0.5, 0.5, 0.5)],
        '▘' => vec![part(0., 0., 0.5, 0.5)],
        '▝' => vec![part(0.5, 0., 0.5, 0.5)],
        '▙' => vec![part(0., 0., 0.5, 0.5), part(0., 0.5, 1., 0.5)],
        '▛' => vec![part(0., 0., 1., 0.5), part(0., 0.5, 0.5, 0.5)],
        '▜' => vec![part(0., 0., 1., 0.5), part(0.5, 0.5, 0.5, 0.5)],
        '▟' => vec![part(0.5, 0., 0.5, 0.5), part(0., 0.5, 1., 0.5)],
        _ => return None,
    })
}

struct Painted {
    quads: Vec<(Bounds<Pixels>, Hsla)>,
    rows: Vec<(gpui::Point<Pixels>, gpui::ShapedLine)>,
    cursor: Option<(Bounds<Pixels>, CursorShape)>,
    marks: Vec<(Bounds<Pixels>, Hsla)>,
    thumb: Option<Bounds<Pixels>>,
    mouse: bool,
}

impl TerminalView {
    pub fn new(
        profile: Profile,
        cwd: PathBuf,
        command: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Self, String> {
        let place = crate::remote::Place::of(&cwd).filter(|_| profile.program != "docker");
        let (mut profile, mut command) = (profile, command);
        if let Some(place) = place {
            let (mut wire, there) = place.terminal(&cwd, command);
            command = there;
            profile.program = wire.remove(0);
            profile.args = wire;
        }
        let (events, mut incoming) = unbounded();
        let proxy = Proxy(events);
        let grid = Grid {
            columns: 80,
            lines: 24,
            cell: size(px(8.), px(18.)),
        };
        let config = Config {
            scrolling_history: settings::get("terminal_scrollback", cx)
                .as_u64()
                .unwrap_or(10_000) as usize,
            ..Default::default()
        };
        let term = Arc::new(FairMutex::new(Term::new(config, &grid, proxy.clone())));
        let env = [
            ("TERM", "xterm-256color"),
            ("COLORTERM", "truecolor"),
            ("TERM_PROGRAM", "EditAR"),
        ];
        let mut env: HashMap<_, _> = env
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .into();
        if profile.program == "env" {
            while let Some((name, value)) = profile.args.first().and_then(|one| one.split_once('='))
            {
                env.insert(name.into(), value.into());
                profile.args.remove(0);
            }
            profile.program = profile.args.remove(0);
        }
        let options = tty::Options {
            shell: Some(Shell::new(profile.program.clone(), profile.args.clone())),
            working_directory: Some(cwd.clone()).filter(|cwd| cwd.is_dir()),
            drain_on_exit: true,
            env,
            #[cfg(windows)]
            escape_args: true,
        };
        let pty = tty::new(&options, grid.window(), 0)
            .map_err(|error| format!("{}: {error}", profile.program))?;
        #[cfg(unix)]
        let pid = pty.child().id();
        #[cfg(windows)]
        let pid = pty.child_watcher().pid().map_or(0, |pid| pid.get());
        let pump = EventLoop::new(term.clone(), proxy, pty, true, false)
            .map_err(|error| error.to_string())?;
        let sender = pump.channel();
        pump.spawn();
        let mut waiting = command;
        let typed = sender.clone();
        cx.spawn(async move |this, cx| {
            while let Some(event) = incoming.next().await {
                if let Some(command) = waiting.take() {
                    let (typed, timer) = (
                        typed.clone(),
                        cx.background_executor().timer(Duration::from_millis(250)),
                    );
                    cx.background_executor()
                        .spawn(async move {
                            timer.await;
                            let _ =
                                typed.send(Msg::Input(format!("{command}\r").into_bytes().into()));
                        })
                        .detach();
                }
                let mut batch = vec![event];
                cx.background_executor()
                    .timer(Duration::from_millis(3))
                    .await;
                while let Ok(event) = incoming.try_recv() {
                    batch.push(event);
                }
                if this.update(cx, |this, cx| this.receive(batch, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let focus = cx.focus_handle();
        let subscriptions = vec![
            cx.on_focus(&focus, window, |this, _, cx| this.focused(true, cx)),
            cx.on_blur(&focus, window, |this, _, cx| this.focused(false, cx)),
        ];
        Ok(Self {
            term,
            sender,
            title: profile.name.clone().into(),
            profile,
            pid,
            cwd,
            grid,
            bounds: Bounds::default(),
            exited: None,
            link: None,
            looked: None,
            armed: false,
            wheel: 0.,
            pressed: None,
            focus,
            _subscriptions: subscriptions,
        })
    }

    fn focused(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.term.lock().mode().contains(TermMode::FOCUS_IN_OUT) {
            self.write(if on { "\x1b[I" } else { "\x1b[O" }.into());
        }
        if on {
            cx.emit(TerminalEvent::Focused);
        }
        cx.notify();
    }

    fn receive(&mut self, batch: Vec<Event>, cx: &mut Context<Self>) {
        for event in batch {
            match event {
                Event::Title(title) if !title.trim().is_empty() => {
                    self.title = title.into();
                    cx.emit(TerminalEvent::Title);
                }
                Event::ResetTitle => {
                    self.title = self.profile.name.clone().into();
                    cx.emit(TerminalEvent::Title);
                }
                Event::PtyWrite(text) => self.write(text.into_bytes()),
                Event::ClipboardStore(_, text) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(text))
                }
                Event::TextAreaSizeRequest(format) => {
                    self.write(format(self.grid.window()).into_bytes())
                }
                Event::ColorRequest(index, format) => {
                    let color = match index {
                        0..=255 => Ansi::Indexed(index as u8),
                        257 => Ansi::Named(NamedColor::Background),
                        258 => Ansi::Named(NamedColor::Cursor),
                        _ => Ansi::Named(NamedColor::Foreground),
                    };
                    let color = tone(color, false, cx).to_rgb();
                    let byte = |channel: f32| (channel * 255.) as u8;
                    self.write(
                        format(Rgb {
                            r: byte(color.r),
                            g: byte(color.g),
                            b: byte(color.b),
                        })
                        .into_bytes(),
                    );
                }
                Event::ChildExit(status) => {
                    self.exited = Some(status.code().unwrap_or(-1));
                    if status.success() || self.profile.args.is_empty() {
                        cx.emit(TerminalEvent::Closed);
                    }
                }
                _ => {}
            }
        }
        cx.notify();
    }

    fn write(&self, bytes: Vec<u8>) {
        let _ = self.sender.send(Msg::Input(bytes.into()));
    }

    pub fn last_lines(&self, count: usize) -> String {
        let term = self.term.lock();
        let grid = term.grid();
        let first = -(grid.history_size() as i32);
        let mut lines: Vec<String> = Vec::new();
        for line in (first..grid.screen_lines() as i32).rev() {
            let row = &grid[alacritty_terminal::index::Line(line)];
            let text: String = (0..term.columns())
                .map(|column| row[Column(column)].c)
                .collect();
            let text = text.trim_end();
            if !(lines.is_empty() && text.is_empty()) {
                lines.push(text.into());
            }
            if lines.len() == count {
                break;
            }
        }
        lines.reverse();
        lines.join("\n")
    }

    pub fn fills_screen(&self) -> bool {
        self.term.lock().mode().contains(TermMode::ALT_SCREEN)
    }

    pub fn is_busy(&self) -> bool {
        self.exited.is_none() && crate::guard::family(self.pid).len() > 1
    }

    pub fn folder(&self) -> PathBuf {
        crate::os::folder_of(self.pid).unwrap_or(self.cwd.clone())
    }

    pub fn typed(&mut self, key: &Keystroke, cx: &mut Context<Self>) -> bool {
        if self.exited.is_some() {
            cx.emit(TerminalEvent::Closed);
            return true;
        }
        let held = key.modifiers;
        let plain = held.control && !held.shift && !held.alt && !held.platform;
        if plain && key.key == "c" && self.picked().is_some() {
            self.copy(cx);
            self.term.lock().selection = None;
            cx.notify();
            return true;
        }
        let mode = *self.term.lock().mode();
        if plain
            && key.key == "v"
            && !mode.contains(TermMode::ALT_SCREEN)
            && let Some(text) = cx
                .read_from_clipboard()
                .and_then(|item| item.text())
                .filter(|text| !text.is_empty())
        {
            self.paste(&text);
            return true;
        }
        let Some(bytes) = control(key, mode) else {
            return false;
        };
        let mut term = self.term.lock();
        term.scroll_display(Scroll::Bottom);
        term.selection = None;
        drop(term);
        self.write(bytes);
        cx.notify();
        true
    }

    fn picked(&self) -> Option<String> {
        self.term
            .lock()
            .selection_to_string()
            .filter(|text| !text.trim().is_empty())
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.picked() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    pub fn paste(&mut self, text: &str) {
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        let bracketed = self.term.lock().mode().contains(TermMode::BRACKETED_PASTE);
        self.write(
            if bracketed {
                format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', ""))
            } else {
                text
            }
            .into_bytes(),
        );
    }

    fn at(&self, position: gpui::Point<Pixels>) -> (Cell, Side) {
        let local = position - self.bounds.origin - point(INSET, px(4.));
        let x = (local.x / self.grid.cell.width).max(0.);
        let column = (x as usize).min(self.grid.columns - 1);
        let line = ((local.y / self.grid.cell.height).max(0.) as usize).min(self.grid.lines - 1);
        let side = if x.fract() < 0.5 {
            Side::Left
        } else {
            Side::Right
        };
        (
            viewport_to_point(
                self.term.lock().grid().display_offset(),
                Cell::new(line, Column(column)),
            ),
            side,
        )
    }

    fn report(&self, code: u8, cell: Cell, modifiers: Modifiers, released: bool) {
        let code = code
            + 4 * modifiers.shift as u8
            + 8 * modifiers.alt as u8
            + 16 * modifiers.control as u8;
        let (column, line) = (cell.column.0 + 1, cell.line.0 + 1);
        if line < 1 {
            return;
        }
        if self.term.lock().mode().contains(TermMode::SGR_MOUSE) {
            self.write(
                format!(
                    "\x1b[<{code};{column};{line}{}",
                    if released { 'm' } else { 'M' }
                )
                .into_bytes(),
            );
        } else if column < 223 && line < 223 {
            self.write(vec![
                27,
                b'[',
                b'M',
                32 + if released { 3 } else { code },
                32 + column as u8,
                32 + line as u8,
            ]);
        }
    }

    fn reports(&self, modifiers: Modifiers) -> bool {
        !modifiers.shift && self.term.lock().mode().intersects(TermMode::MOUSE_MODE)
    }

    fn find_link(&self, cell: Cell) -> Option<(i32, Range<usize>, String)> {
        let term = self.term.lock();
        let grid = term.grid();
        let columns = term.columns();
        let wraps = |line: i32| {
            line >= -(grid.history_size() as i32)
                && line < grid.screen_lines() as i32
                && grid[alacritty_terminal::index::Line(line)][Column(columns - 1)]
                    .flags
                    .contains(Flags::WRAPLINE)
        };
        let (mut top, mut bottom) = (cell.line.0, cell.line.0);
        while cell.line.0 - top < 20 && wraps(top - 1) {
            top -= 1;
        }
        while bottom - cell.line.0 < 20 && wraps(bottom) {
            bottom += 1;
        }
        let first = top + grid.display_offset() as i32;
        let here = (cell.line.0 - top) as usize * columns + cell.column.0;
        if let Some(link) = grid[cell.line][cell.column].hyperlink() {
            return Some((first, here..here + 1, link.uri().to_string()));
        }
        let text: String = (top..=bottom)
            .flat_map(|line| (0..columns).map(move |column| (line, column)))
            .map(|(line, column)| grid[alacritty_terminal::index::Line(line)][Column(column)].c)
            .collect();
        let count = |at: usize| text[..at].chars().count();
        links().find_iter(&text).find_map(|found| {
            let range = count(found.start())..count(found.end());
            range
                .contains(&here)
                .then(|| (first, range, found.as_str().to_string()))
        })
    }

    fn local(&self, link: &str) -> Option<(PathBuf, Option<usize>, usize)> {
        let mut parts = link.splitn(3, ':');
        let path = parts.next().unwrap_or_default();
        let line = parts.next().and_then(|line| line.parse().ok());
        let column = parts
            .next()
            .and_then(|column| column.parse().ok())
            .unwrap_or(1);
        let home = crate::os::home().to_string_lossy().into_owned();
        let path = self
            .folder()
            .join(if let Some(rest) = path.strip_prefix("~/") {
                format!("{home}/{rest}")
            } else {
                path.into()
            });
        path.is_file().then_some((path, line, column))
    }

    fn open_link(&self, link: String, window: &mut Window, cx: &mut App) {
        if link.contains("://") {
            crate::os::browse(&link, cx);
            return;
        }
        if let Some((path, line, column)) = self.local(&link) {
            act(window, cx, move |workspace, window, cx| {
                workspace.open(
                    path,
                    line.map(|line| Target::Line(line, column)),
                    window,
                    cx,
                )
            });
        }
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let was = self.focus.is_focused(window);
        window.focus(&self.focus);
        let (cell, side) = self.at(event.position);
        self.armed = was
            && event.button == MouseButton::Left
            && event.click_count == 1
            && event.modifiers == Modifiers::default();
        if event.modifiers.secondary()
            && event.button == MouseButton::Left
            && let Some((_, _, link)) = self.find_link(cell)
        {
            self.open_link(link, window, cx);
            return;
        }
        if self.reports(event.modifiers) {
            let code = match event.button {
                MouseButton::Left => 0,
                MouseButton::Middle => 1,
                _ => 2,
            };
            self.pressed = Some(event.button);
            self.report(code, cell, event.modifiers, false);
            return;
        }
        match event.button {
            MouseButton::Left => {
                self.pressed = Some(MouseButton::Left);
                let kind = match event.click_count {
                    1 => SelectionType::Simple,
                    2 => SelectionType::Semantic,
                    _ => SelectionType::Lines,
                };
                let mut term = self.term.lock();
                match &mut term.selection {
                    Some(selection) if event.modifiers.shift => selection.update(cell, side),
                    selection => *selection = Some(Selection::new(kind, cell, side)),
                }
            }
            MouseButton::Middle => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.paste(&text);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let (cell, side) = self.at(event.position);
        if event.pressed_button.is_none() {
            self.pressed = None;
        }
        if self.looked != Some(cell) {
            self.looked = Some(cell);
            let link = self.find_link(cell).filter(|(.., link)| {
                link.contains("://") || event.modifiers.secondary() && self.local(link).is_some()
            });
            if link != self.link {
                self.link = link;
                cx.notify();
            }
        }
        let mode = *self.term.lock().mode();
        if self.reports(event.modifiers) {
            if self.pressed.is_some()
                && mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION)
            {
                self.report(32, cell, event.modifiers, false);
            } else if mode.contains(TermMode::MOUSE_MOTION) {
                self.report(35, cell, event.modifiers, false);
            }
            return;
        }
        if self.pressed == Some(MouseButton::Left) {
            let mut term = self.term.lock();
            if event.position.y < self.bounds.top() {
                term.scroll_display(Scroll::Delta(1));
            } else if event.position.y > self.bounds.bottom() {
                term.scroll_display(Scroll::Delta(-1));
            }
            if let Some(selection) = &mut term.selection {
                selection.update(cell, side);
            }
            drop(term);
            cx.notify();
        }
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.armed)
            && event.button == MouseButton::Left
            && self.picked().is_none()
            && self.bounds.contains(&event.position)
        {
            let found = self
                .find_link(self.at(event.position).0)
                .filter(|(.., link)| link.contains("://"));
            if let Some((.., link)) = found {
                self.pressed = None;
                return self.open_link(link, window, cx);
            }
        }
        if self.pressed.take().is_some() && self.reports(event.modifiers) {
            let code = if event.button == MouseButton::Left {
                0
            } else {
                2
            };
            self.report(code, self.at(event.position).0, event.modifiers, true);
        } else if event.button == MouseButton::Left && settings::flag("terminal_copy_on_select", cx)
        {
            self.copy(cx);
        }
    }

    fn wheel(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let height = self.grid.cell.height;
        if matches!(event.touch_phase, TouchPhase::Started) {
            self.wheel = 0.;
        }
        self.wheel += event.delta.pixel_delta(height * 3.).y / height;
        let lines = self.wheel.trunc() as i32;
        self.wheel -= lines as f32;
        if lines == 0 {
            return;
        }
        let mode = *self.term.lock().mode();
        if self.reports(event.modifiers) {
            let cell = self.at(event.position).0;
            for _ in 0..lines.abs() {
                self.report(
                    if lines > 0 { 64 } else { 65 },
                    cell,
                    event.modifiers,
                    false,
                );
            }
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL)
            && !event.modifiers.shift
        {
            let key = match (lines > 0, mode.contains(TermMode::APP_CURSOR)) {
                (true, true) => "\x1bOA",
                (false, true) => "\x1bOB",
                (true, false) => "\x1b[A",
                (false, false) => "\x1b[B",
            };
            self.write(key.repeat(lines.unsigned_abs() as usize).into_bytes());
        } else {
            self.term.lock().scroll_display(Scroll::Delta(lines));
            cx.notify();
        }
    }

    fn prepare(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Painted {
        let theme = cx.theme().clone();
        let family = settings::text("terminal_font", cx);
        let mono = font(if family.is_empty() {
            theme.fonts.mono.clone()
        } else {
            family.into()
        });
        let text_size = theme.fonts.mono_size;
        let id = window.text_system().resolve_font(&mono);
        let width = window
            .text_system()
            .em_advance(id, text_size)
            .unwrap_or(text_size * 0.6);
        let height = (text_size * 1.35).round();
        let fits = |length: Pixels, unit: Pixels| ((length / unit).floor() as usize).clamp(2, 1000);
        let grid = Grid {
            columns: fits(bounds.size.width - INSET * 2., width),
            lines: fits(bounds.size.height - px(8.), height),
            cell: size(width, height),
        };
        self.bounds = bounds;
        let mut term = self.term.lock();
        if grid != self.grid {
            self.grid = grid;
            term.resize(grid);
            let _ = self.sender.send(Msg::Resize(grid.window()));
        }
        let origin = bounds.origin + point(INSET, px(4.));
        let content = term.renderable_content();
        let (offset, selection, mode) = (content.display_offset, content.selection, content.mode);
        let cursor = content.cursor;
        let mut painted = Painted {
            quads: Vec::new(),
            rows: Vec::new(),
            cursor: None,
            marks: Vec::new(),
            thumb: None,
            mouse: mode.intersects(TermMode::MOUSE_MODE),
        };
        let mut lines: Vec<(String, Vec<TextRun>)> =
            (0..grid.lines).map(|_| Default::default()).collect();
        for item in content.display_iter {
            let row = (item.point.line.0 + offset as i32) as usize;
            if row >= grid.lines {
                continue;
            }
            let cell = item.cell;
            let place = Bounds::new(
                origin + point(width * item.point.column.0 as f32, height * row as f32),
                size(width, height),
            );
            let mut front = tone(cell.fg, cell.flags.contains(Flags::BOLD), cx);
            let mut back = tone(cell.bg, false, cx);
            let mut plain = cell.bg == Ansi::Named(NamedColor::Background);
            if cell.flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut front, &mut back);
                plain = false;
            }
            if cell.flags.contains(Flags::DIM) {
                front = front.opacity(0.65);
            }
            if !plain {
                match painted.quads.last_mut() {
                    Some((last, color))
                        if *color == back
                            && last.top() == place.top()
                            && (last.right() - place.left()).abs() < px(0.5) =>
                    {
                        last.size.width = place.right() - last.left();
                    }
                    _ => painted.quads.push((place, back)),
                }
            }
            if selection.is_some_and(|range| range.contains(item.point)) {
                painted.quads.push((place, theme.colors.selection));
            }
            let mut shown = if cell.c < ' '
                || cell
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::HIDDEN)
            {
                ' '
            } else {
                cell.c
            };
            if let Some(parts) = drawn(shown, place) {
                painted
                    .marks
                    .extend(parts.into_iter().map(|part| (part, front)));
                shown = ' ';
            }
            let linked = self.link.as_ref().is_some_and(|(top, range, _)| {
                row as i32 >= *top
                    && range.contains(
                        &((row as i32 - top) as usize * grid.columns + item.point.column.0),
                    )
            });
            let (text, runs) = &mut lines[row];
            text.push(shown);
            let mut face = mono.clone();
            if cell.flags.contains(Flags::BOLD) {
                face.weight = FontWeight::BOLD;
            }
            if cell.flags.contains(Flags::ITALIC) {
                face.style = FontStyle::Italic;
            }
            let underline = (linked || cell.flags.intersects(Flags::ALL_UNDERLINES)).then_some(
                UnderlineStyle {
                    thickness: px(1.),
                    color: Some(front),
                    wavy: cell.flags.contains(Flags::UNDERCURL),
                },
            );
            let strikethrough =
                cell.flags
                    .contains(Flags::STRIKEOUT)
                    .then_some(gpui::StrikethroughStyle {
                        thickness: px(1.),
                        color: Some(front),
                    });
            match runs.last_mut() {
                Some(run)
                    if run.color == front
                        && run.font == face
                        && run.underline == underline
                        && run.strikethrough == strikethrough =>
                {
                    run.len += shown.len_utf8()
                }
                _ => runs.push(TextRun {
                    len: shown.len_utf8(),
                    font: face,
                    color: front,
                    background_color: None,
                    underline,
                    strikethrough,
                }),
            }
        }
        if cursor.shape != CursorShape::Hidden && self.exited.is_none() {
            let row = cursor.point.line.0 + offset as i32;
            if row >= 0 && (row as usize) < grid.lines {
                let place = Bounds::new(
                    origin + point(width * cursor.point.column.0 as f32, height * row as f32),
                    size(width, height),
                );
                painted.cursor = Some((place, cursor.shape));
            }
        }
        let history = term.grid().history_size();
        if history > 0 && !mode.contains(TermMode::ALT_SCREEN) {
            let total = (history + grid.lines) as f32;
            let length = (bounds.size.height * (grid.lines as f32 / total)).max(px(24.));
            let top = (bounds.size.height - length) * ((history - offset) as f32 / history as f32);
            painted.thumb = Some(Bounds::new(
                point(bounds.right() - px(8.), bounds.top() + top),
                size(px(6.), length),
            ));
        }
        drop(term);
        for (row, (text, runs)) in lines.into_iter().enumerate() {
            if text.trim_end().is_empty() && runs.iter().all(|run| run.underline.is_none()) {
                continue;
            }
            let shaped =
                window
                    .text_system()
                    .shape_line(text.into(), text_size, &runs, Some(width));
            painted
                .rows
                .push((origin + point(px(0.), height * row as f32), shaped));
        }
        painted
    }

    fn render_screen(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (view, painter) = (cx.entity(), cx.entity());
        canvas(
            move |bounds, window, cx| {
                let painted = view.update(cx, |this, cx| this.prepare(bounds, window, cx));
                (
                    painted,
                    window.insert_hitbox(bounds, HitboxBehavior::Normal),
                )
            },
            move |bounds, (painted, hitbox), window, cx| {
                let colors = cx.theme().colors;
                let (focused, height, linked) = {
                    let this = painter.read(cx);
                    (
                        this.focus.is_focused(window),
                        this.grid.cell.height,
                        this.link.is_some(),
                    )
                };
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    for (place, color) in painted.quads {
                        window.paint_quad(fill(place, color));
                    }
                    for (place, color) in painted.marks {
                        window.paint_quad(fill(place, color));
                    }
                    if let Some((place, shape)) = painted.cursor {
                        let color = colors.editor_cursor;
                        let quad = match shape {
                            _ if !focused => fill(place, gpui::transparent_black())
                                .border_widths(px(1.))
                                .border_color(color),
                            CursorShape::Beam => fill(
                                Bounds::new(place.origin, size(px(2.), place.size.height)),
                                color,
                            ),
                            CursorShape::Underline => fill(
                                Bounds::new(
                                    place.origin + point(px(0.), place.size.height - px(2.)),
                                    size(place.size.width, px(2.)),
                                ),
                                color,
                            ),
                            _ => fill(place, color.opacity(0.55)),
                        };
                        window.paint_quad(quad);
                    }
                    for (origin, row) in painted.rows {
                        let _ = row.paint(origin, height, window, cx);
                    }
                    if let Some(thumb) = painted.thumb {
                        window.paint_quad(
                            fill(thumb, colors.text.opacity(0.14)).corner_radii(px(3.)),
                        );
                    }
                });
                window.set_cursor_style(
                    if linked {
                        CursorStyle::PointingHand
                    } else if painted.mouse {
                        CursorStyle::Arrow
                    } else {
                        CursorStyle::IBeam
                    },
                    &hitbox,
                );
                let (view, area) = (painter.clone(), hitbox.clone());
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && area.is_hovered(window) {
                        view.update(cx, |this, cx| this.mouse_down(event, window, cx));
                    }
                });
                let view = painter.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble
                        && (hitbox.is_hovered(window) || view.read(cx).pressed.is_some())
                    {
                        view.update(cx, |this, cx| this.mouse_move(event, cx));
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble {
                        painter.update(cx, |this, cx| this.mouse_up(event, window, cx));
                    }
                });
            },
        )
        .size_full()
    }
}

impl Render for TerminalView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let mouse = self.term.lock().mode().intersects(TermMode::MOUSE_MODE);
        let view = cx.entity().downgrade();
        let screen = div()
            .id("terminal-screen")
            .key_context("Terminal")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .bg(colors.editor)
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if this.typed(&event.keystroke, cx) {
                    cx.stop_propagation();
                }
            }))
            .on_scroll_wheel(cx.listener(|this, event, _, cx| this.wheel(event, cx)))
            .on_action(cx.listener(|this, _: &CopyText, _, cx| this.copy(cx)))
            .on_action(cx.listener(|this, _: &PasteText, _, cx| {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    this.paste(&text);
                }
            }))
            .on_action(cx.listener(|this, _: &ClearTerminal, _, cx| {
                this.term.lock().grid_mut().clear_history();
                this.write(vec![12]);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &SelectAllText, _, cx| {
                let mut term = this.term.lock();
                let (top, bottom) = (term.topmost_line(), term.bottommost_line());
                let mut selection =
                    Selection::new(SelectionType::Lines, Cell::new(top, Column(0)), Side::Left);
                selection.update(Cell::new(bottom, term.last_column()), Side::Right);
                term.selection = Some(selection);
                drop(term);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ScrollPageUp, _, cx| {
                this.term.lock().scroll_display(Scroll::PageUp);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ScrollPageDown, _, cx| {
                this.term.lock().scroll_display(Scroll::PageDown);
                cx.notify();
            }))
            .child(self.render_screen(cx))
            .children(self.exited.map(|code| {
                div()
                    .absolute()
                    .bottom_1()
                    .right_3()
                    .px_2()
                    .py_0p5()
                    .rounded_md()
                    .bg(colors.elevated)
                    .child(
                        Label::new(format!(
                            "Finished with code {code}. Press any key to close."
                        ))
                        .size(LabelSize::XSmall)
                        .color(if code == 0 {
                            Color::Muted
                        } else {
                            Color::Danger
                        }),
                    )
            }));
        let screen = screen.when_some(
            self.link
                .as_ref()
                .filter(|(.., link)| !link.contains("://")),
            |this, _| this.cursor_pointer(),
        );
        if mouse {
            return screen;
        }
        screen.context_menu(move |menu, _, cx| {
            let ask = view.clone();
            let picked = ask
                .read_with(cx, |this, _| {
                    this.term
                        .lock()
                        .selection_to_string()
                        .is_some_and(|text| !text.trim().is_empty())
                })
                .unwrap_or(false);
            let found = ask
                .read_with(cx, |this, _| {
                    this.link.as_ref().map(|(.., link)| link.clone())
                })
                .ok()
                .flatten();
            let menu = match found {
                Some(link) => {
                    let (copied, opened) = (link.clone(), ask.clone());
                    menu.entry(
                        "Open link",
                        Some(IconName::ExternalLink),
                        move |window, cx| {
                            opened
                                .update(cx, |this, cx| this.open_link(link.clone(), window, cx))
                                .ok();
                        },
                    )
                    .entry("Copy link", Some(IconName::Link), move |_, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))
                    })
                    .separator()
                }
                None => menu,
            };
            let menu = if picked {
                menu.action("Copy", Some(IconName::Copy), Box::new(CopyText))
            } else {
                menu
            };
            let menu = menu
                .action("Paste", None, Box::new(PasteText))
                .action("Select all", None, Box::new(SelectAllText))
                .separator();
            let menu = if picked && settings::flag("ai", cx) {
                menu.entry(
                    "Ask agent",
                    Some(IconName::Sparkles),
                    move |window, cx: &mut App| {
                        let text = ask
                            .read_with(cx, |this, _| this.term.lock().selection_to_string())
                            .ok()
                            .flatten()
                            .unwrap_or_default();
                        if !text.trim().is_empty() {
                            act(window, cx, move |workspace, window, cx| {
                                workspace.draft_for_agent(
                                    format!("From my terminal:\n```\n{}\n```\n", text.trim()),
                                    window,
                                    cx,
                                )
                            });
                        }
                    },
                )
            } else {
                menu
            };
            menu.action(
                "Split right",
                Some(IconName::Columns2),
                Box::new(crate::terminal::panel::SplitRight),
            )
            .action(
                "Split down",
                Some(IconName::PanelBottom),
                Box::new(crate::terminal::panel::SplitDown),
            )
            .separator()
            .action("Clear", Some(IconName::Trash), Box::new(ClearTerminal))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        let send = |text: &str, mode: TermMode| {
            control(&Keystroke::parse(text).unwrap(), mode)
                .map(|bytes| String::from_utf8(bytes).unwrap())
        };
        assert_eq!(send("ctrl-c", TermMode::NONE).unwrap(), "\x03");
        assert_eq!(send("up", TermMode::NONE).unwrap(), "\x1b[A");
        assert_eq!(send("up", TermMode::APP_CURSOR).unwrap(), "\x1bOA");
        assert_eq!(
            send("ctrl-right", TermMode::APP_CURSOR).unwrap(),
            "\x1b[1;5C"
        );
        assert_eq!(send("shift-tab", TermMode::NONE).unwrap(), "\x1b[Z");
        assert_eq!(send("alt-b", TermMode::NONE).unwrap(), "\x1bb");
        assert_eq!(send("f5", TermMode::NONE).unwrap(), "\x1b[15~");
    }

    #[test]
    fn finds_links() {
        let found = |text: &str| {
            links()
                .find(text)
                .map(|found| found.as_str().to_string())
                .unwrap_or_default()
        };
        assert_eq!(
            found("see https://example.com/a?b=1."),
            "https://example.com/a?b=1"
        );
        assert_eq!(
            found("at app/Models/User.php:12:4 in"),
            "app/Models/User.php:12:4"
        );
        assert_eq!(found("error main.rs:7"), "main.rs:7");
    }
}
