use std::{
    ops::Range,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    App, AppContext, ClipboardItem, Context, Entity, Global, KeyContext, Keystroke, Subscription,
    Task, WeakEntity, Window,
};
use serde_json::{Value, json};
use ui::{Kbd, menu, prelude::*};

use super::{
    Clipboard, Effect, Mode, Scroll, Shared, View, Vim, compile, ex, find_all, number, split_keys,
};
use crate::{
    editor::buffer::Selection,
    editor::{Editor, EditorEvent},
    settings,
};

gpui::actions!(
    vim,
    [
        Alternate,
        SaveAndClose,
        CloseWithoutSaving,
        History,
        Clear,
        Reload,
        Complete,
        PanelLeft,
        PanelRight,
        PanelUp,
        PanelDown,
        PanelNext,
        Help
    ]
);

const TIMEOUT: Duration = Duration::from_millis(1000);
const HINT_DELAY: Duration = Duration::from_millis(450);
const FLASH: Duration = Duration::from_millis(180);

#[derive(Clone, Debug, PartialEq)]
pub struct Map {
    modes: String,
    keys: Vec<String>,
    to: String,
    about: String,
}

#[derive(Default)]
pub struct Vims {
    pub shared: Shared,
    editors: Vec<WeakEntity<Editor>>,
    maps: Rc<Vec<Map>>,
    source: Value,
    pending: Vec<String>,
    typed: Vec<(String, Instant)>,
    tape: Vec<String>,
    tape_from: Option<usize>,
    timer: Option<Task<()>>,
    hint: Option<Task<()>>,
    pub hinting: bool,
    pub sources: Rc<Vec<super::import::Found>>,
}

impl Global for Vims {}

pub struct Line {
    kind: char,
    pub input: Entity<TextInput>,
    at: Option<usize>,
    chosen: Option<usize>,
    typed: String,
    before: (Vec<Selection>, gpui::Point<Pixels>),
    _subscription: Subscription,
}

const MENU: &[(&str, &str, &str)] = &[
    ("<Space>", "workspace::OpenFiles", "Go to file"),
    ("/", "workspace::ShowSearch", "Search in the project"),
    ("e", "workspace::ShowExplorer", "Explorer"),
    (",", "workspace::OpenRecentFile", "Recent files"),
    (":", "workspace::OpenPalette", "Every command"),
    ("w", "workspace::Save", "Save"),
    ("q", "workspace::CloseTab", "Close this tab"),
    ("t", "workspace::ToggleTerminal", "Terminal"),
    ("x", "workspace::ShowProblems", "Problems"),
    ("a", "workspace::AskAgent", "Ask the agent"),
    ("?", "vim::Help", "Every Vim key"),
    ("m", "workspace::OpenMenu", "Menu of what is selected"),
    ("bd", "workspace::CloseTab", "Close this tab"),
    ("bo", "workspace::CloseOthers", "Close the others"),
    ("bn", "workspace::NextTab", "Next"),
    ("bp", "workspace::PreviousTab", "Previous"),
    ("bb", "vim::Alternate", "Go back to the last one"),
    ("ca", "editor::CodeActions", "Quick fixes"),
    ("cr", "editor::Rename", "Rename symbol"),
    ("cf", "editor::Format", "Format"),
    ("cd", "editor::Hover", "What is this"),
    ("cs", "workspace::GoToSymbol", "Symbols of the file"),
    ("fr", "workspace::OpenRecentFile", "Recent"),
    ("ff", "workspace::OpenFiles", "Find"),
    ("fn", "workspace::NewFile", "New"),
    ("fp", "workspace::OpenRecent", "Open another project"),
    ("fy", "workspace::CopyPath", "Copy its path"),
    ("fc", "workspace::CreateFile", "New one next to this"),
    ("fR", "workspace::RenameFile", "Rename"),
    ("fD", "workspace::TrashFile", "Move to the trash"),
    ("gg", "workspace::ShowGit", "Changes"),
    ("gl", "workspace::OpenGraph", "Graph"),
    ("gb", "workspace::SwitchBranch", "Switch branch"),
    ("gs", "workspace::SwitchRepository", "Switch repository"),
    (
        "gn",
        "workspace::NextRepository",
        "Next repository with changes",
    ),
    ("gh", "workspace::FileHistory", "History of this file"),
    (
        "gd",
        "workspace::DiffWithHead",
        "Compare with the last commit",
    ),
    ("gc", "workspace::Commit", "Commit"),
    ("gm", "workspace::WriteCommit", "Write the message with AI"),
    ("gp", "workspace::Push", "Push"),
    ("gP", "workspace::Pull", "Pull"),
    ("gf", "workspace::Fetch", "Fetch"),
    ("gA", "workspace::StageAll", "Stage everything"),
    ("gU", "workspace::UnstageAll", "Unstage everything"),
    ("ga", "editor::StageChange", "Stage this change"),
    ("gr", "editor::RevertChange", "Undo this change"),
    ("uz", "workspace::ToggleFocusMode", "Focus mode"),
    ("um", "workspace::ToggleMinimap", "Minimap"),
    ("ub", "workspace::ToggleBlame", "Who wrote each line"),
    ("ut", "workspace::SelectTheme", "Theme"),
    ("us", "workspace::OpenSettings", "Settings"),
];

const GROUPS: &[(&str, &str)] = &[
    ("b", "Tabs"),
    ("c", "Code"),
    ("f", "Files"),
    ("g", "Git"),
    ("u", "Look"),
    ("s", "Search"),
    ("w", "Panels"),
    ("d", "Debug"),
];

const PANELS: &[(&str, &str, &str)] = &[
    ("h", "vim::PanelLeft", "Panel on the left"),
    ("l", "vim::PanelRight", "Panel on the right"),
    ("j", "vim::PanelDown", "Panel below"),
    ("k", "vim::PanelUp", "Panel above"),
    ("w", "vim::PanelNext", "Next panel"),
    ("v", "workspace::SplitEditorRight", "Split to the right"),
    ("s", "workspace::SplitEditorDown", "Split below"),
    ("c", "workspace::CloseTab", "Close this tab"),
    ("q", "workspace::CloseTab", "Close this tab"),
    ("o", "workspace::CloseOthers", "Close the other tabs"),
    ("z", "workspace::ToggleFocusMode", "Focus mode"),
];

pub const KEYS: &[(&str, &str)] = &[
    ("h", "Left"),
    ("j", "Down"),
    ("k", "Up"),
    ("l", "Right"),
    ("w", "Next word"),
    ("b", "Previous word"),
    ("e", "End of the word"),
    ("0", "Start of the line"),
    ("^", "First letter of the line"),
    ("$", "End of the line"),
    ("f", "To a letter, f followed by it"),
    ("t", "Just before a letter"),
    (";", "Repeat f or t"),
    ("{", "Previous paragraph"),
    ("}", "Next paragraph"),
    ("%", "Matching bracket"),
    ("G", "End of the file"),
    ("H", "Top of the screen"),
    ("M", "Middle of the screen"),
    ("L", "Bottom of the screen"),
    ("i", "Type before the cursor"),
    ("a", "Type after the cursor"),
    ("I", "Type at the start of the line"),
    ("A", "Type at the end of the line"),
    ("o", "New line below"),
    ("O", "New line above"),
    ("v", "Select"),
    ("V", "Select lines"),
    ("<C-v>", "Select a block"),
    ("x", "Delete a letter"),
    ("dd", "Delete the line"),
    ("D", "Delete to the end of the line"),
    ("cc", "Rewrite the line"),
    ("C", "Rewrite to the end of the line"),
    ("yy", "Copy the line"),
    ("p", "Paste after"),
    ("P", "Paste before"),
    ("u", "Undo"),
    ("<C-r>", "Redo"),
    (".", "Repeat the last change"),
    ("r", "Replace a letter"),
    ("R", "Type over"),
    ("~", "Switch upper and lower case"),
    ("J", "Join with the next line"),
    (">>", "Indent"),
    ("<<", "Unindent"),
    ("<C-a>", "Add one to the number, or switch true and false"),
    ("<C-x>", "Subtract one"),
    ("/", "Search"),
    ("?", "Search backwards"),
    ("n", "Next match"),
    ("N", "Previous match"),
    ("*", "Search the word under the cursor"),
    ("ma", "Set mark a"),
    ("`a", "Go to mark a"),
    ("qa", "Record a macro in a, q to stop"),
    ("@a", "Play macro a"),
    ("@@", "Play the last macro"),
    ("<C-d>", "Half a page down"),
    ("<C-u>", "Half a page up"),
    ("<C-f>", "A page down"),
    ("<C-b>", "A page up"),
    ("<C-o>", "Go back"),
    ("<C-i>", "Go forward"),
    ("<C-^>", "The last file you were in"),
    ("K", "What is this"),
    (":", "Run a command"),
    ("gg", "Top of the file"),
    ("gd", "Go to definition"),
    ("gD", "Go to implementation"),
    ("gy", "Go to its type"),
    ("gA", "Every use"),
    ("grr", "Every use"),
    ("grn", "Rename"),
    ("gra", "Quick fixes"),
    ("gri", "Go to implementation"),
    ("gh", "What is this"),
    ("g.", "Quick fixes"),
    ("gO", "Symbols of the file"),
    ("gx", "Open the link"),
    ("gf", "Open the file under the cursor"),
    ("gt", "Next tab"),
    ("gT", "Previous tab"),
    ("gv", "Select the same again"),
    ("gi", "Type where you last did"),
    ("gb", "Add a cursor at the next match"),
    ("gL", "A cursor on every match"),
    ("gcc", "Comment the line"),
    ("gJ", "Join without a space"),
    ("g_", "Last letter of the line"),
    ("ge", "End of the previous word"),
    ("gp", "Paste and stay after it"),
    ("gu", "Lower case, then a motion"),
    ("gU", "Upper case, then a motion"),
    ("g~", "Switch case, then a motion"),
    ("gq", "Wrap at 80 columns"),
    ("gn", "Select the next match"),
    ("zz", "Center this line"),
    ("zt", "This line at the top"),
    ("zb", "This line at the bottom"),
    ("za", "Fold or unfold"),
    ("zc", "Fold"),
    ("zo", "Unfold"),
    ("zM", "Fold everything"),
    ("zR", "Unfold everything"),
    ("ZZ", "Save and close"),
    ("ZQ", "Close without saving"),
    ("]d", "Next problem"),
    ("[d", "Previous problem"),
    ("]c", "Next change"),
    ("[c", "Previous change"),
    ("]m", "Next function"),
    ("[m", "Previous function"),
    ("]b", "Next tab"),
    ("[b", "Previous tab"),
    ("]p", "Paste with this indentation"),
    ("]<Space>", "Empty line below"),
    ("[<Space>", "Empty line above"),
    ("[(", "Enclosing ("),
    ("[{", "Enclosing {"),
    ("])", "Closing )"),
    ("]}", "Closing }"),
    ("ds", "Remove what surrounds, ds\""),
    ("cs", "Change what surrounds, cs\"'"),
    ("ysiw", "Surround the word, ysiw\""),
    ("yss", "Surround the line"),
    ("cd", "Rename symbol"),
];

const TARGETS: &[(&str, &str)] = &[
    ("w", "To the next word"),
    ("e", "To the end of the word"),
    ("b", "To the previous word"),
    ("$", "To the end of the line"),
    ("0", "To the start of the line"),
    ("j", "This line and the next"),
    ("k", "This line and the one above"),
    ("G", "To the end of the file"),
    ("gg", "To the top of the file"),
    ("}", "To the end of the paragraph"),
    ("%", "To the matching bracket"),
    ("f", "Through a letter"),
    ("t", "Up to a letter"),
    ("/", "Up to a match"),
    ("i", "Inside…"),
    ("a", "Around…"),
];

const OBJECTS: &[(&str, &str)] = &[
    ("w", "Word"),
    ("W", "Word with its symbols"),
    ("s", "Sentence"),
    ("p", "Paragraph"),
    ("\"", "\" quotes"),
    ("'", "' quotes"),
    ("`", "` quotes"),
    ("q", "Nearest quotes"),
    ("(", "( )"),
    ("[", "[ ]"),
    ("{", "{ }"),
    ("<", "< >"),
    ("t", "Tag"),
    ("f", "Function"),
    ("c", "Class"),
    ("a", "Argument"),
    ("i", "Indentation"),
    ("g", "Git change"),
    ("e", "Whole file"),
];

pub fn init(cx: &mut App) {
    cx.set_global(Vims::default());
    load_maps(cx);
    cx.spawn(async move |cx| {
        let found = cx.background_spawn(async { super::import::detect() }).await;
        cx.update(|cx| cx.global_mut::<Vims>().sources = Rc::new(found))
            .ok();
    })
    .detach();
    cx.observe_global::<settings::Settings>(load_maps).detach();
    cx.intercept_keystrokes(|event, window, cx| {
        if !settings::flag("vim", cx) || window.has_pending_keystrokes() {
            return;
        }
        let Some(key) = key_of(&event.keystroke) else {
            return;
        };
        let editors = cx.global::<Vims>().editors.clone();
        let focused = editors
            .iter()
            .filter_map(WeakEntity::upgrade)
            .find(|editor| editor.read(cx).focus.is_focused(window));
        let taken = match focused {
            Some(editor) => editor.update(cx, |editor, cx| editor.vim_key(&key, window, cx)),
            None => elsewhere(&event.context_stack, &key, window, cx),
        };
        if taken {
            cx.stop_propagation();
        }
    })
    .detach();
}

pub fn register(editor: WeakEntity<Editor>, cx: &mut App) {
    if cx.has_global::<Vims>() {
        let editors = &mut cx.global_mut::<Vims>().editors;
        editors.retain(|known| known.upgrade().is_some());
        editors.push(editor);
    }
}

fn load_maps(cx: &mut App) {
    let source = json!([
        settings::get("vim_keys", cx),
        settings::get("vim_leader", cx),
        settings::get("vim_menu", cx)
    ]);
    if cx.global::<Vims>().source == source {
        return;
    }
    let leader = match source[1].as_str().unwrap_or_default() {
        "" => "<Space>".to_string(),
        " " | "space" | "Space" | "<space>" => "<Space>".into(),
        key => split_keys(key)
            .into_iter()
            .next()
            .unwrap_or("<Space>".into()),
    };
    let mut maps: Vec<Map> = source[0]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|one| {
            let keys = split_keys(one["keys"].as_str()?)
                .into_iter()
                .map(|key| {
                    if key == "<Leader>" {
                        leader.clone()
                    } else {
                        key
                    }
                })
                .collect();
            let to = one["to"].as_str()?.to_string();
            let about = one["about"]
                .as_str()
                .map_or_else(|| to.clone(), str::to_string);
            Some(Map {
                modes: one["mode"].as_str().unwrap_or("n").into(),
                keys,
                to,
                about,
            })
        })
        .filter(|map: &Map| !map.keys.is_empty())
        .collect();
    let own = |prefix: &str, list: &[(&str, &str, &str)]| -> Vec<Map> {
        list.iter()
            .map(|(keys, to, about)| Map {
                modes: "nv".into(),
                keys: std::iter::once(prefix.to_string())
                    .chain(split_keys(keys))
                    .collect(),
                to: to.to_string(),
                about: about.to_string(),
            })
            .collect()
    };
    let mut standard = own("<C-w>", PANELS);
    if source[2] != json!(false) {
        standard.extend(own(&leader, MENU));
    }
    standard.retain(|map| {
        !maps.iter().any(|mine| {
            mine.modes.contains('n')
                && (mine.keys == map.keys
                    || mine.keys.len() < map.keys.len() && map.keys.starts_with(&mine.keys)
                    || mine.keys.starts_with(&map.keys))
        })
    });
    maps.extend(standard);
    let state = cx.global_mut::<Vims>();
    state.maps = Rc::new(maps);
    state.source = source;
}

pub fn key_of(stroke: &Keystroke) -> Option<String> {
    let held = stroke.modifiers;
    let special = match stroke.key.as_str() {
        "escape" => "Esc",
        "enter" => "CR",
        "tab" => "Tab",
        "space" => "Space",
        "backspace" => "BS",
        "delete" => "Del",
        "left" => "Left",
        "right" => "Right",
        "up" => "Up",
        "down" => "Down",
        "home" => "Home",
        "end" => "End",
        "pageup" => "PageUp",
        "pagedown" => "PageDown",
        "insert" => "Insert",
        _ => "",
    };
    if held.platform {
        return None;
    }
    let typed = stroke
        .key_char
        .as_ref()
        .filter(|text| text.chars().count() == 1 && !text.chars().any(char::is_control))
        .cloned();
    if !special.is_empty() {
        return match (held.control, held.alt, held.shift) {
            (false, false, false) => Some(format!("<{special}>")),
            (false, false, true) if special == "Space" => Some("<Space>".into()),
            (true, false, false) => Some(format!("<C-{special}>")),
            _ => None,
        };
    }
    if stroke.key.len() > 1 && stroke.key.starts_with('f') && stroke.key[1..].parse::<u8>().is_ok()
    {
        return (!held.control && !held.alt && !held.shift)
            .then(|| format!("<{}>", stroke.key.to_uppercase()));
    }
    if held.control && !held.alt {
        return (stroke.key.chars().count() == 1
            && (!held.shift || ["6", "^"].contains(&stroke.key.as_str())))
        .then(|| format!("<C-{}>", stroke.key.to_lowercase()));
    }
    if held.alt
        && !held.control
        && typed
            .as_ref()
            .is_none_or(|text| text.eq_ignore_ascii_case(&stroke.key))
    {
        return Some(format!("<A-{}>", stroke.key));
    }
    if let Some(text) = typed {
        return Some(if text == " " { "<Space>".into() } else { text });
    }
    (stroke.key.chars().count() == 1 && !held.control).then(|| {
        if held.shift {
            stroke.key.to_uppercase()
        } else {
            stroke.key.clone()
        }
    })
}

fn action(name: &str, window: &mut Window, cx: &mut App) -> bool {
    match cx.build_action(name, None) {
        Ok(action) => {
            window.dispatch_action(action, cx);
            true
        }
        Err(_) => false,
    }
}

fn arrow(name: &'static str, window: &mut Window, cx: &mut App) {
    window.defer(cx, move |window, cx| {
        if let Ok(stroke) = Keystroke::parse(name) {
            window.dispatch_keystroke(stroke, cx);
        }
    });
}

enum Step {
    Wait,
    Run(Map),
    Rest(Vec<String>),
}

fn step(mode: char, key: &str, cx: &mut App) -> Step {
    let state = cx.global_mut::<Vims>();
    state.timer = None;
    let mut keys = std::mem::take(&mut state.pending);
    keys.push(key.into());
    let maps = state.maps.clone();
    let fits: Vec<&Map> = maps
        .iter()
        .filter(|map| map.modes.contains(mode) && map.keys.starts_with(&keys))
        .collect();
    match fits[..] {
        [] => Step::Rest(keys),
        [one] if one.keys.len() == keys.len() => Step::Run(one.clone()),
        _ => {
            state.pending = keys;
            Step::Wait
        }
    }
}

fn exact(mode: char, cx: &App) -> Option<Map> {
    let state = cx.global::<Vims>();
    state
        .maps
        .iter()
        .find(|map| map.modes.contains(mode) && map.keys == state.pending)
        .cloned()
}

pub fn pending(cx: &App) -> String {
    cx.try_global::<Vims>()
        .map(|state| {
            state
                .pending
                .iter()
                .map(|key| if key == "<Space>" { "Space " } else { key })
                .collect()
        })
        .unwrap_or_default()
}

fn stop_hints(cx: &mut App) {
    let state = cx.global_mut::<Vims>();
    state.hint = None;
    state.hinting = false;
}

fn later_hints(editor: Option<WeakEntity<Editor>>, window: &Window, cx: &mut App) {
    if !settings::flag("vim_hints", cx) || cx.global::<Vims>().hinting {
        return;
    }
    let handle = window.window_handle();
    let task = cx.spawn(async move |cx| {
        cx.background_executor().timer(HINT_DELAY).await;
        cx.update(|cx| cx.global_mut::<Vims>().hinting = true).ok();
        if let Some(editor) = editor {
            editor.update(cx, |_, cx| cx.notify()).ok();
        }
        handle.update(cx, |_, window, _| window.refresh()).ok();
    });
    cx.global_mut::<Vims>().hint = Some(task);
}

fn elsewhere(stack: &[KeyContext], key: &str, window: &mut Window, cx: &mut App) -> bool {
    let within = |name: &str| stack.iter().any(|context| context.contains(name));
    if within("Palette") || within("AgentChoices") {
        let next: Option<Box<dyn gpui::Action>> = match key {
            "<C-n>" | "<C-j>" => Some(Box::new(menu::SelectNext)),
            "<C-p>" | "<C-k>" => Some(Box::new(menu::SelectPrevious)),
            _ => None,
        };
        return next.map(|next| window.dispatch_action(next, cx)).is_some();
    }
    let waiting = !cx.global::<Vims>().pending.is_empty();
    let writing = within("TextInput");
    if writing && key == "<Esc>" && !waiting && within("CommitMessage") {
        arrow("tab", window, cx);
        return true;
    }
    if writing && key != "<C-w>" && !waiting
        || within("Terminal")
        || within("VimLine")
        || within("KeyRecorder")
        || within("Dialog") && !["h", "l", "j", "k"].contains(&key)
        || within("Onboarding")
    {
        return false;
    }
    if waiting && key == "<Esc>" {
        cx.global_mut::<Vims>().pending.clear();
        stop_hints(cx);
        window.refresh();
        return true;
    }
    if within("ContextMenu") {
        match key {
            "j" => arrow("down", window, cx),
            "k" => arrow("up", window, cx),
            "l" => arrow("right", window, cx),
            "h" => arrow("left", window, cx),
            _ => return false,
        }
        return true;
    }
    if !waiting && !writing {
        let listed = window.is_action_available(&menu::SelectNext, cx) && !within("Button");
        let step = match key {
            "j" | "k" if listed => Some(if key == "j" { "down" } else { "up" }),
            "j" => Some("tab"),
            "k" => Some("shift-tab"),
            "h" => Some("left"),
            "l" => Some("right"),
            "o" if within("Explorer") => Some("enter"),
            "r" if within("Explorer") || within("ApiPanel") => Some("f2"),
            "d" if within("Explorer") || within("ApiPanel") => Some("delete"),
            _ => None,
        };
        if let Some(step) = step {
            arrow(step, window, cx);
            return true;
        }
        match key {
            ":" => return action("workspace::OpenPalette", window, cx),
            "m" => return action("workspace::OpenMenu", window, cx),
            "i" | "/" if within("ApiPanel") || within("GitGraph") || within("Explorer") => {
                arrow("tab", window, cx);
                return true;
            }
            "<Esc>" if !within("Dialog") && !within("Explorer") => return false,
            _ => {}
        }
    }
    match step('n', key, cx) {
        Step::Wait => {
            later_hints(None, window, cx);
            window.refresh();
            true
        }
        Step::Run(map) => {
            stop_hints(cx);
            window.refresh();
            if map.to.contains("::") {
                action(&map.to, window, cx);
            }
            true
        }
        Step::Rest(keys) => {
            stop_hints(cx);
            keys.len() > 1
        }
    }
}

impl Editor {
    pub fn vim_sync(&mut self, cx: &mut Context<Self>) {
        let on = settings::flag("vim", cx) && cx.has_global::<Vims>();
        if on == self.vim.is_some() {
            return;
        }
        self.vim = on.then(Vim::default);
        self.vim_line = None;
        self.vim_note = None;
        self.found.clear();
        if let Some(vim) = &mut self.vim {
            vim.settle(&mut self.buffer);
        }
    }

    pub fn vim_mode(&self) -> Option<Mode> {
        self.vim.as_ref().map(|vim| vim.mode)
    }

    fn vim_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.vim_sync(cx);
        let Some(mode) = self.vim_mode() else {
            return false;
        };
        let held = settings::flag("vim_ctrl_keys", cx);
        if mode.is_insert() {
            return self.vim_insert_key(key, mode, held, window, cx);
        }
        self.vim_note = None;
        let busy = self.vim.as_ref().is_some_and(|vim| vim.is_pending());
        let waiting = !cx.global::<Vims>().pending.is_empty();
        if waiting && ["<Esc>", "<C-c>", "<C-[>"].contains(&key) {
            cx.global_mut::<Vims>().pending.clear();
            stop_hints(cx);
            cx.notify();
            return true;
        }
        let letter = if mode.is_visual() { 'v' } else { 'n' };
        if !busy {
            match step(letter, key, cx) {
                Step::Wait => {
                    if exact(letter, cx).is_some() {
                        self.vim_timeout(letter, window, cx);
                    }
                    later_hints(Some(cx.weak_entity()), window, cx);
                    cx.notify();
                    return true;
                }
                Step::Run(map) => {
                    stop_hints(cx);
                    self.vim_run(&map, window, cx);
                    return true;
                }
                Step::Rest(keys) => {
                    if keys.len() > 1 {
                        stop_hints(cx);
                        for key in keys {
                            self.vim_feed(&key, window, cx);
                        }
                        return true;
                    }
                }
            }
            const CONTROL: [&str; 21] = [
                "<C-d>",
                "<C-u>",
                "<C-f>",
                "<C-b>",
                "<C-e>",
                "<C-y>",
                "<C-o>",
                "<C-i>",
                "<C-r>",
                "<C-v>",
                "<C-a>",
                "<C-x>",
                "<C-]>",
                "<C-[>",
                "<C-c>",
                "<C-^>",
                "<C-6>",
                "<C-Left>",
                "<C-Right>",
                "<C-Home>",
                "<C-End>",
            ];
            let outside = key.starts_with("<A-")
                || key.starts_with("<F")
                || key.starts_with("<C-")
                    && (!CONTROL.contains(&key)
                        || !held && !["<C-[>", "<C-^>", "<C-6>"].contains(&key));
            if outside {
                return false;
            }
        }
        self.vim_feed(key, window, cx);
        if self.vim.as_ref().is_some_and(|vim| vim.is_pending()) {
            later_hints(Some(cx.weak_entity()), window, cx);
        } else {
            stop_hints(cx);
        }
        true
    }

    fn vim_timeout(&mut self, mode: char, window: &mut Window, cx: &mut Context<Self>) {
        let task = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(TIMEOUT).await;
            this.update_in(cx, |this, window, cx| {
                if let Some(map) = exact(mode, cx) {
                    cx.global_mut::<Vims>().pending.clear();
                    stop_hints(cx);
                    this.vim_run(&map, window, cx);
                }
            })
            .ok();
        });
        cx.global_mut::<Vims>().timer = Some(task);
    }

    fn vim_run(&mut self, map: &Map, window: &mut Window, cx: &mut Context<Self>) {
        if map.to.contains("::") && !map.to.contains(['<', ' ']) {
            let name = map.to.clone();
            window.defer(cx, move |window, cx| {
                action(&name, window, cx);
            });
            return cx.notify();
        }
        if map.to != "<Nop>" {
            let keys = split_keys(&map.to.replace("<Cmd>", ":").replace("<cmd>", ":"));
            self.vim_with(true, window, cx, move |vim, view| vim.play(&keys, view));
        }
    }

    fn vim_insert_key(
        &mut self,
        key: &str,
        mode: Mode,
        held: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if cx.global::<Vims>().pending == ["<C-r>"] {
            cx.global_mut::<Vims>().pending.clear();
            if super::single(key).is_some() {
                self.vim_feed(&format!("<C-r>{key}"), window, cx);
            }
            return true;
        }
        let now = Instant::now();
        let state = cx.global_mut::<Vims>();
        state.typed.retain(|(_, time)| now - *time < TIMEOUT);
        state.typed.push((key.into(), now));
        let recent: Vec<String> = state.typed.iter().map(|(key, _)| key.clone()).collect();
        let maps = state.maps.clone();
        if let Some(map) = maps
            .iter()
            .find(|map| map.modes.contains('i') && recent.ends_with(&map.keys))
        {
            state.typed.clear();
            let extra = map.keys[..map.keys.len() - 1]
                .iter()
                .filter(|key| super::single(key).is_some())
                .count();
            if extra > 0 {
                let edits = self
                    .buffer
                    .selections
                    .iter()
                    .map(|selection| {
                        (
                            (0..extra).fold(selection.head, |at, _| self.buffer.previous(at))
                                ..selection.head,
                            String::new(),
                        )
                    })
                    .collect();
                self.change(edits, None, true, cx);
            }
            self.completion = None;
            self.vim_run(&map.clone(), window, cx);
            return true;
        }
        let own = match key {
            "<Esc>" | "<C-[>" => true,
            "<BS>" => mode == Mode::Replace,
            "<C-c>" | "<C-o>" | "<C-u>" | "<C-w>" => held,
            "<C-r>" if held => {
                cx.global_mut::<Vims>().pending = vec!["<C-r>".into()];
                return true;
            }
            "<C-n>" | "<C-p>" if held && self.completion.is_some() => {
                let motion = if key == "<C-n>" {
                    crate::editor::Motion::Down(1)
                } else {
                    crate::editor::Motion::Up(1)
                };
                self.motion(motion, false, cx);
                return true;
            }
            "<C-n>" if held => {
                self.complete(None, cx);
                return true;
            }
            "<C-y>" if held && self.completion.is_some() => return self.accept_completion(cx),
            _ => false,
        };
        if !own {
            return false;
        }
        cx.global_mut::<Vims>().typed.clear();
        self.completion = None;
        self.popup = None;
        self.vim_feed(key, window, cx);
        true
    }

    pub fn vim_feed(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let state = cx.global_mut::<Vims>();
        if let Some(vim) = &mut self.vim
            && vim.recording.is_some()
            && !vim.mode.is_insert()
        {
            if key == "q" && vim.keys.is_empty() {
                let tape = std::mem::take(&mut state.tape);
                state.tape_from = None;
                vim.finish_recording(tape, &mut state.shared);
                self.vim_note = Some(("Macro saved. Play it with @ and its letter".into(), false));
                return cx.notify();
            }
            state.tape.push(key.into());
        }
        let idle = |vim: &Vim| vim.mode == Mode::Normal && vim.keys.is_empty();
        if key == "<Esc>"
            && (self.peek.is_some() || self.results.is_some())
            && self.vim.as_ref().is_some_and(idle)
        {
            window.dispatch_action(Box::new(crate::editor::Escape), cx);
        }
        let text = key.to_string();
        let paste = self
            .vim
            .as_ref()
            .is_some_and(|vim| vim.wants_clipboard(&text));
        self.vim_with(paste, window, cx, move |vim, view| vim.press(&text, view));
    }

    fn vim_view<R>(
        &mut self,
        paste: bool,
        cx: &mut Context<Self>,
        run: impl FnOnce(&mut Vim, &mut View) -> R,
    ) -> Option<R> {
        let mut vim = self.vim.take()?;
        let clip = paste
            .then(|| cx.read_from_clipboard())
            .flatten()
            .and_then(|item| item.text())
            .map(|text| text.replace("\r\n", "\n"));
        let clipboard = match settings::text("vim_clipboard", cx).as_str() {
            "Always" => Clipboard::Always,
            "Never" => Clipboard::Never,
            _ => Clipboard::Yank,
        };
        let smartcase = settings::flag("vim_smartcase", cx);
        let hunks: Vec<Range<usize>> = self.hunks.iter().map(|hunk| hunk.lines.clone()).collect();
        let (first, page) = self.vim_window();
        let last = (first + page)
            .min(self.buffer.row_count())
            .saturating_sub(1);
        let shown = self
            .buffer
            .hidden
            .line(first.min(self.buffer.row_count() - 1))
            ..self
                .buffer
                .hidden
                .line(last.max(first).min(self.buffer.row_count() - 1));
        let mut shared = std::mem::take(&mut cx.global_mut::<Vims>().shared);
        let mut view = View {
            buffer: &mut self.buffer,
            shared: &mut shared,
            shown,
            page,
            hunks: &hunks,
            clip,
            clipboard,
            readonly: self.readonly,
            smartcase,
            path: self.path.clone(),
        };
        let out = run(&mut vim, &mut view);
        cx.global_mut::<Vims>().shared = shared;
        self.vim = Some(vim);
        Some(out)
    }

    fn vim_window(&self) -> (usize, usize) {
        let height = self
            .layout
            .as_ref()
            .map_or(px(20.), |layout| layout.line_height);
        let first = (self.scroll.y / height).ceil().max(0.) as usize;
        (first, self.page() + 1)
    }

    pub fn vim_with(
        &mut self,
        paste: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        run: impl FnOnce(&mut Vim, &mut View) -> Vec<Effect>,
    ) {
        let (version, before, head, old) = (
            self.buffer.version,
            self.buffer.selections.clone(),
            self.head(),
            self.vim_mode().unwrap_or_default(),
        );
        let spot = self.position();
        let Some(effects) = self.vim_view(paste, cx, run) else {
            return;
        };
        let mode = self.vim_mode().unwrap_or_default();
        self.vim_tape(old, mode, cx);
        if self.buffer.version != version {
            self.completion = None;
            self.edited(cx);
        } else if self.buffer.selections != before || self.head() != head || mode != old {
            self.completion = None;
            self.moved(cx);
        }
        self.vim_effects(effects, spot, window, cx);
        self.vim_highlight(cx);
        cx.notify();
    }

    fn vim_tape(&mut self, old: Mode, new: Mode, cx: &mut Context<Self>) {
        if self.vim.as_ref().is_none_or(|vim| vim.recording.is_none()) {
            return;
        }
        let state = cx.global_mut::<Vims>();
        if !old.is_insert() && new.is_insert() {
            state.tape_from = Some(state.tape.len());
        } else if old.is_insert()
            && !new.is_insert()
            && let Some(from) = state.tape_from.take()
        {
            state.tape.truncate(from);
            let typed = state.shared.last_typed.clone();
            state.tape.extend(split_keys(&typed.replace('<', "<lt>")));
            state.tape.push("<Esc>".into());
        }
    }

    fn vim_effects(
        &mut self,
        effects: Vec<Effect>,
        spot: (usize, usize),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for effect in effects {
            match effect {
                Effect::Clip(text, true) => cx.write_to_clipboard(
                    ClipboardItem::new_string_with_metadata(text, "line".into()),
                ),
                Effect::Clip(text, false) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
                Effect::Act("vim::Clear") => {
                    self.popup = None;
                    self.find = None;
                }
                Effect::Act("vim::History") => self.vim_open(':', "", window, cx),
                Effect::Act(name) => {
                    window.defer(cx, move |window, cx| {
                        action(name, window, cx);
                    });
                }
                Effect::Scroll(scroll) => self.vim_scroll(scroll, cx),
                Effect::Line('\n', text) => self.vim_with(true, window, cx, move |vim, view| {
                    vim.run_line(&text, view, 0)
                }),
                Effect::Line(kind, text) => self.vim_open(kind, &text, window, cx),
                Effect::Comment(lines) => {
                    let kept = self.buffer.selections.clone();
                    let last = self.buffer.line_count() - 1;
                    self.buffer.selections = vec![Selection {
                        anchor: self.buffer.line_start(lines.start),
                        head: self.buffer.line_end((lines.end - 1).min(last)),
                    }];
                    self.toggle_comment(cx);
                    self.buffer.selections = kept;
                    if let Some(vim) = &mut self.vim {
                        vim.mode = Mode::Normal;
                        vim.settle(&mut self.buffer);
                    }
                }
                Effect::Say(text, error) => self.vim_note = Some((text.into(), error)),
                Effect::Flash(ranges) => {
                    if let Some(vim) = &mut self.vim {
                        vim.flash = Some((ranges, Instant::now()));
                    }
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(FLASH).await;
                        this.update(cx, |this, cx| {
                            if let Some(vim) = &mut this.vim
                                && vim
                                    .flash
                                    .as_ref()
                                    .is_some_and(|(_, time)| time.elapsed() >= FLASH)
                            {
                                vim.flash = None;
                                cx.notify();
                            }
                        })
                        .ok();
                    })
                    .detach();
                }
                Effect::Replay(keys) => {
                    self.vim_with(true, window, cx, move |vim, view| vim.play(&keys, view))
                }
                Effect::Jumped => cx.emit(EditorEvent::Jumped(spot)),
                Effect::Record(_) => {
                    let state = cx.global_mut::<Vims>();
                    state.tape.clear();
                    state.tape_from = None;
                }
                Effect::GlobalMark(mark) => {
                    match cx.global::<Vims>().shared.marks.get(&mark).cloned() {
                        Some((path, line, column)) => {
                            let at = json!({ "line": line - 1, "character": column - 1 });
                            cx.emit(EditorEvent::Jumped(spot));
                            cx.emit(EditorEvent::Open(
                                path,
                                Some(json!({ "start": at, "end": at })),
                            ));
                        }
                        None => {
                            self.vim_note = Some((format!("Mark {mark} is not set").into(), true))
                        }
                    }
                }
                Effect::Link(url) if url.starts_with("http") => crate::os::browse(&url, cx),
                Effect::Link(_) => {}
                Effect::File(name) => cx.emit(EditorEvent::Order(ex::Order::Open(name))),
                Effect::Order(ex::Order::Act(name)) => {
                    window.defer(cx, move |window, cx| {
                        action(name, window, cx);
                    });
                }
                Effect::Order(ex::Order::Set(text)) => self.vim_set(&text, cx),
                Effect::Order(order) => cx.emit(EditorEvent::Order(order)),
            }
        }
    }

    fn vim_scroll(&mut self, scroll: Scroll, cx: &mut Context<Self>) {
        let Some(layout) = self.layout.clone() else {
            return;
        };
        let (height, bottom) = (
            layout.line_height,
            layout.line_height * (self.buffer.row_count() - 1) as f32,
        );
        let row = self.buffer.hidden.row(self.buffer.line_of(self.head()));
        let page = layout.visible_lines() as f32;
        let from = self.glide.map_or(self.scroll, |(target, _)| target);
        let y = match scroll {
            Scroll::Top => height * (row as f32 - 1.),
            Scroll::Center => height * (row as f32 - (page - 1.) / 2.),
            Scroll::Bottom => height * (row as f32 - page + 2.),
            Scroll::Lines(by) | Scroll::Pages(by) => from.y + height * by as f32,
        };
        let target = gpui::point(from.x, y.clamp(px(0.), bottom.max(px(0.))));
        self.reveal = None;
        if let Scroll::Lines(_) = scroll {
            let (top, end) = (
                (target.y / height).ceil() as usize + 1,
                (target.y / height + page - 2.).max(0.) as usize,
            );
            let held = row
                .clamp(top.min(end), end.max(top))
                .min(self.buffer.row_count() - 1);
            if held != row && self.vim_mode() == Some(Mode::Normal) {
                let at = super::clamp(
                    &self.buffer,
                    self.buffer.line_start(self.buffer.hidden.line(held)),
                );
                self.buffer.selections = vec![Selection::caret(at)];
            }
        }
        if settings::flag("smooth_scroll", cx) {
            self.glide = Some((target, Instant::now()));
        } else {
            self.scroll = target;
        }
        cx.notify();
    }

    fn vim_set(&mut self, text: &str, cx: &mut Context<Self>) {
        let mut done = Vec::new();
        for word in text.split_whitespace() {
            let (name, value) = word.split_once('=').unwrap_or((word, ""));
            let (name, on) = name
                .strip_prefix("no")
                .filter(|rest| !rest.is_empty() && name != "number")
                .map_or((name, true), |rest| (rest, false));
            let (name, flip) = name
                .strip_suffix('!')
                .map_or((name, false), |name| (name, true));
            let mut put = |key: &str, value: Value| {
                let value = if flip && value.is_boolean() {
                    json!(!settings::flag(key, cx))
                } else {
                    value
                };
                settings::set(key, value, cx);
                done.push(key.to_string());
            };
            match name {
                "number" | "nu" => put("line_numbers", json!(if on { "On" } else { "Off" })),
                "relativenumber" | "rnu" => {
                    put("line_numbers", json!(if on { "Relative" } else { "On" }))
                }
                "cursorline" | "cul" => put("active_line", json!(on)),
                "smartcase" | "scs" | "ignorecase" | "ic" => put("vim_smartcase", json!(on)),
                "clipboard" => put(
                    "vim_clipboard",
                    json!(if value.contains("unnamed") {
                        "Always"
                    } else {
                        "Never"
                    }),
                ),
                "hlsearch" | "hls" => cx.global_mut::<Vims>().shared.highlight = on,
                "expandtab" | "et" => {
                    self.buffer.indent = if on { "    ".into() } else { "\t".into() }
                }
                "shiftwidth" | "sw" | "tabstop" | "ts"
                    if value
                        .parse::<usize>()
                        .is_ok_and(|size| (1..=16).contains(&size)) =>
                {
                    self.buffer.indent = " ".repeat(value.parse().unwrap_or(4))
                }
                _ => {
                    self.vim_note =
                        Some((format!("EditAR has no option called {name}").into(), true));
                    return;
                }
            }
        }
        if !done.is_empty() {
            self.vim_note = Some(("Saved in your settings".into(), false));
        }
    }

    fn vim_highlight(&mut self, cx: &mut Context<Self>) {
        let shared = &cx.global::<Vims>().shared;
        let source = shared
            .search
            .as_ref()
            .filter(|_| shared.highlight && self.buffer.len() < 4_000_000)
            .map(|search| search.source.clone());
        self.found = source
            .and_then(|source| compile(&source, settings::flag("vim_smartcase", cx)).ok())
            .map(|pattern| {
                find_all(&self.buffer, &pattern, 20_000)
                    .into_iter()
                    .filter(|range| !range.is_empty())
                    .collect()
            })
            .unwrap_or_default();
    }

    pub fn vim_refresh(&mut self, cx: &mut Context<Self>) {
        if self.vim.is_some() && !self.found.is_empty() {
            self.vim_highlight(cx);
        }
    }

    fn vim_open(&mut self, kind: char, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = text.to_string();
        let input = cx.new(|cx| {
            TextInput::new(cx)
                .borderless()
                .mono()
                .with_text(text.clone())
        });
        let subscription =
            cx.subscribe_in(
                &input,
                window,
                |this, input, event, window, cx| match event {
                    TextInputEvent::Submitted => this.vim_submit(window, cx),
                    TextInputEvent::Changed => {
                        let text = input.read(cx).text().to_string();
                        if let Some(line) = &mut this.vim_line {
                            (line.typed, line.chosen, line.at) = (text, None, None);
                        }
                        this.vim_preview(cx);
                    }
                },
            );
        input.read(cx).focus(window);
        self.vim_line = Some(Line {
            kind,
            input,
            at: None,
            chosen: None,
            typed: text,
            before: (self.buffer.selections.clone(), self.scroll),
            _subscription: subscription,
        });
        cx.notify();
    }

    fn vim_preview(&mut self, cx: &mut Context<Self>) {
        let Some(line) = &self.vim_line else {
            return;
        };
        let (kind, text, scroll) = (line.kind, line.typed.clone(), line.before.1);
        self.found.clear();
        if kind == ':' {
            self.found = self
                .vim_view(false, cx, |vim, view| ex::preview(vim, view, &text))
                .flatten()
                .map(|(found, _)| found)
                .unwrap_or_default();
        } else if !text.is_empty()
            && let Ok(pattern) = compile(&text, settings::flag("vim_smartcase", cx))
        {
            self.found = find_all(&self.buffer, &pattern, 20_000)
                .into_iter()
                .filter(|range| !range.is_empty())
                .collect();
            let head = self.head();
            let next = if kind == '/' {
                self.found
                    .iter()
                    .find(|range| range.start > head)
                    .or(self.found.first())
            } else {
                self.found
                    .iter()
                    .rev()
                    .find(|range| range.start < head)
                    .or(self.found.last())
            };
            match (next, &self.layout) {
                (Some(next), Some(layout)) => {
                    let y = layout.line_height
                        * self.buffer.hidden.row(self.buffer.line_of(next.start)) as f32;
                    let height = layout.line_height * layout.visible_lines() as f32;
                    self.glide = None;
                    self.scroll = if y < scroll.y || y > scroll.y + height - layout.line_height * 3.
                    {
                        gpui::point(scroll.x, (y - height / 2.).max(px(0.)))
                    } else {
                        scroll
                    };
                }
                _ => self.scroll = scroll,
            }
        }
        cx.notify();
    }

    pub fn vim_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(line) = self.vim_line.take() {
            if line.kind != ':' {
                self.vim_with(false, window, cx, |vim, view| vim.finish_search(view, None));
            }
            self.scroll = line.before.1;
            window.focus(&self.focus);
            self.vim_highlight(cx);
            cx.notify();
        }
    }

    fn vim_submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(line) = self.vim_line.take() else {
            return;
        };
        let text = line.input.read(cx).text().to_string();
        window.focus(&self.focus);
        let history = &mut cx.global_mut::<Vims>().shared.history;
        let entry = format!("{}{text}", line.kind);
        if !text.trim().is_empty() {
            history.retain(|known| *known != entry);
            history.push(entry.clone());
            let extra = history.len().saturating_sub(200);
            history.drain(..extra);
        }
        let state = cx.global_mut::<Vims>();
        if self.vim.as_ref().is_some_and(|vim| vim.recording.is_some()) {
            state.tape.extend(split_keys(&text.replace('<', "<lt>")));
            state.tape.push("<CR>".into());
        }
        let kind = line.kind;
        if kind == ':' {
            self.vim_with(true, window, cx, move |vim, view| {
                vim.run_line(&text, view, 0)
            });
        } else {
            self.vim_with(true, window, cx, move |vim, view| {
                vim.finish_search(view, Some((text, kind == '/')))
            });
        }
    }

    pub fn vim_line_step(&mut self, by: isize, complete: bool, cx: &mut Context<Self>) {
        let Some(line) = &mut self.vim_line else {
            return;
        };
        let choices = if line.kind == ':' {
            ex::suggest(&line.typed)
        } else {
            Vec::new()
        };
        let text = if complete {
            if choices.is_empty() {
                return;
            }
            let count = choices.len() as isize;
            let next = line
                .chosen
                .map_or(if by > 0 { 0 } else { count - 1 }, |at| {
                    (at as isize + by).rem_euclid(count)
                });
            line.chosen = Some(next as usize);
            let lead = line.typed.len()
                - line
                    .typed
                    .trim_start_matches(|c: char| !c.is_alphabetic())
                    .len();
            format!("{}{}", &line.typed[..lead], choices[next as usize].0)
        } else {
            let history: Vec<String> = cx
                .global::<Vims>()
                .shared
                .history
                .iter()
                .filter_map(|entry| entry.strip_prefix(line.kind))
                .filter(|entry| entry.starts_with(&line.typed))
                .map(str::to_string)
                .collect();
            let at = line.at.unwrap_or(history.len()) as isize + by;
            let at = at.clamp(0, history.len() as isize) as usize;
            line.at = Some(at);
            history.get(at).cloned().unwrap_or(line.typed.clone())
        };
        line.input.update(cx, |input, cx| input.set_text(text, cx));
        cx.notify();
    }

    pub fn render_vim(&self, focused: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let vim = self.vim.as_ref()?;
        let colors = cx.theme().colors;
        let strip = || {
            h_flex()
                .w_full()
                .flex_none()
                .h(rems_from_px(28.))
                .px_3()
                .gap_2()
                .bg(colors.surface)
                .border_t_1()
                .border_color(colors.border)
        };
        if let Some(line) = &self.vim_line {
            let choices = if line.kind == ':' {
                ex::suggest(&line.typed)
            } else {
                Vec::new()
            };
            let count = (!line.typed.is_empty() && (line.kind != ':' || !self.found.is_empty()))
                .then(|| match self.found.len() {
                    0 => "Nothing found".to_string(),
                    1 => "1 match".into(),
                    20_000.. => "20000+ matches".into(),
                    many => format!("{many} matches"),
                });
            let list = (!choices.is_empty()).then(|| {
                v_flex()
                    .mx_2()
                    .mb_1()
                    .p_1()
                    .max_w(rems_from_px(520.))
                    .elevation_1(cx)
                    .children(choices.iter().enumerate().map(|(ix, (name, about))| {
                        h_flex()
                            .w_full()
                            .px_2()
                            .h(rems_from_px(24.))
                            .gap_3()
                            .rounded_md()
                            .when(line.chosen == Some(ix), |this| {
                                this.bg(colors.element_selected)
                            })
                            .child(
                                div().w(rems_from_px(110.)).flex_none().child(
                                    Label::new(*name)
                                        .size(LabelSize::Small)
                                        .mono()
                                        .color(Color::Accent),
                                ),
                            )
                            .child(
                                Label::new(*about)
                                    .size(LabelSize::Small)
                                    .color(Color::Muted)
                                    .truncate(),
                            )
                    }))
            });
            return Some(
                v_flex()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .occlude()
                    .key_context("VimLine")
                    .on_action(
                        cx.listener(|this, _: &menu::Cancel, window, cx| {
                            this.vim_close(window, cx)
                        }),
                    )
                    .on_action(cx.listener(|this, _: &menu::SelectPrevious, _, cx| {
                        this.vim_line_step(-1, false, cx)
                    }))
                    .on_action(cx.listener(|this, _: &menu::SelectNext, _, cx| {
                        this.vim_line_step(1, false, cx)
                    }))
                    .on_action(
                        cx.listener(|this, _: &Complete, _, cx| this.vim_line_step(1, true, cx)),
                    )
                    .children(list)
                    .child(
                        strip()
                            .child(
                                Label::new(line.kind.to_string())
                                    .mono()
                                    .color(Color::Accent),
                            )
                            .child(div().flex_1().min_w_0().child(line.input.clone()))
                            .children(count.map(|count| {
                                Label::new(count).size(LabelSize::Small).color(Color::Muted)
                            })),
                    )
                    .into_any_element(),
            );
        }
        let hinting = focused && cx.global::<Vims>().hinting;
        let hints = if hinting { hints(vim, cx) } else { Vec::new() };
        if !hints.is_empty() {
            let typed = if vim.is_pending() {
                vim.typed()
            } else {
                pending(cx)
            };
            return Some(
                hint_panel(typed, hints, cx)
                    .absolute()
                    .bottom_2()
                    .left_2()
                    .right(rems_from_px(20.))
                    .into_any_element(),
            );
        }
        let (text, error) = self.vim_note.clone()?;
        Some(
            h_flex()
                .absolute()
                .bottom_2()
                .left_2()
                .max_w(relative(0.8))
                .px_2p5()
                .py_1()
                .elevation_1(cx)
                .child(Label::new(text).size(LabelSize::Small).color(if error {
                    Color::Warning
                } else {
                    Color::Muted
                }))
                .into_any_element(),
        )
    }
}

pub fn hint_panel(typed: String, hints: Vec<(String, String)>, cx: &App) -> Div {
    v_flex()
        .p_2()
        .gap_1p5()
        .max_w(rems_from_px(860.))
        .elevation_3(cx)
        .occlude()
        .child(
            h_flex()
                .px_1()
                .gap_2()
                .child(Label::new(typed).mono().semibold().color(Color::Accent))
                .child(
                    Label::new("then…")
                        .size(LabelSize::Small)
                        .color(Color::Placeholder),
                ),
        )
        .child(
            h_flex()
                .w_full()
                .flex_wrap()
                .items_start()
                .children(hints.into_iter().map(|(key, about)| {
                    h_flex()
                        .w(rems_from_px(205.))
                        .h(rems_from_px(24.))
                        .px_1()
                        .gap_2()
                        .child(div().min_w(rems_from_px(22.)).flex_none().child(Kbd::new(
                            if key == "<Space>" {
                                "Space".to_string()
                            } else {
                                key
                            },
                        )))
                        .child(
                            Label::new(about)
                                .size(LabelSize::Small)
                                .color(Color::Default)
                                .truncate(),
                        )
                })),
        )
}

pub fn floating(cx: &App) -> Option<Div> {
    let state = cx
        .try_global::<Vims>()
        .filter(|state| state.hinting && !state.pending.is_empty())?;
    Some(hint_panel(
        pending(cx),
        map_hints(&state.maps, &state.pending, 'n'),
        cx,
    ))
}

fn map_hints(maps: &[Map], pending: &[String], mode: char) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for map in maps.iter().filter(|map| {
        map.modes.contains(mode) && map.keys.len() > pending.len() && map.keys.starts_with(pending)
    }) {
        let key = map.keys[pending.len()].clone();
        let deep = map.keys.len() > pending.len() + 1;
        if out.iter().any(|(known, _)| *known == key) {
            continue;
        }
        let group = GROUPS
            .iter()
            .find(|(name, _)| *name == key)
            .map_or("More", |(_, name)| name);
        out.push((
            key,
            if deep {
                format!("{group}…")
            } else {
                map.about.clone()
            },
        ));
    }
    out
}

fn hints(vim: &Vim, cx: &App) -> Vec<(String, String)> {
    let state = cx.global::<Vims>();
    let visual = vim.mode.is_visual();
    if !vim.is_pending() {
        return if state.pending.is_empty() {
            Vec::new()
        } else {
            map_hints(&state.maps, &state.pending, if visual { 'v' } else { 'n' })
        };
    }
    let mut keys = &vim.keys[..];
    loop {
        let (_, used) = number(keys);
        keys = &keys[used..];
        if keys.len() > 1 && keys[0] == "\"" {
            keys = &keys[2..];
            continue;
        }
        break;
    }
    let clipped = |text: String| {
        text.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(30)
            .collect::<String>()
    };
    let typed = keys.concat();
    let pairs = |list: &[(&str, &str)]| {
        list.iter()
            .map(|(key, about)| (key.to_string(), about.to_string()))
            .collect::<Vec<_>>()
    };
    if ["\"", "@"].contains(&typed.as_str()) {
        let mut all: Vec<_> = state
            .shared
            .registers
            .iter()
            .filter(|(name, register)| !name.is_control() && !register.text().is_empty())
            .map(|(name, register)| (name.to_string(), clipped(register.text())))
            .collect();
        all.sort();
        if typed == "\"" {
            all.push(("+".into(), "The system clipboard".into()));
            all.push(("_".into(), "Nowhere".into()));
        }
        return all;
    }
    if ["'", "`"].contains(&typed.as_str()) {
        let global = state.shared.marks.iter().map(|(name, (path, line, _))| {
            (
                name.to_string(),
                format!(
                    "{}:{line}",
                    path.file_name().unwrap_or_default().to_string_lossy()
                ),
            )
        });
        let mut all: Vec<_> = global.collect();
        all.extend(
            vim.marks
                .iter()
                .map(|(name, line)| (name.to_string(), format!("Line {line}"))),
        );
        all.sort();
        return all;
    }
    let operators = [
        "d", "c", "y", ">", "<", "=", "gu", "gU", "g~", "gc", "gq", "ys",
    ];
    let mut out: Vec<(String, String)> = Vec::new();
    if !visual
        && let Some(operator) = operators
            .iter()
            .filter(|name| typed.starts_with(**name))
            .max_by_key(|name| name.len())
    {
        let rest = &typed[operator.len()..];
        if ["i", "a"].contains(&rest) {
            return pairs(OBJECTS);
        }
        if rest.is_empty() {
            let doubled = if operator.len() == 1 {
                operator.to_string()
            } else {
                operator[1..].to_string()
            };
            out.push((doubled, "The whole line".into()));
            if ["d", "c", "y"].contains(operator) {
                out.push((
                    "s".into(),
                    match *operator {
                        "d" => "Remove what surrounds",
                        "c" => "Change what surrounds",
                        _ => "Surround",
                    }
                    .into(),
                ));
            }
            out.extend(pairs(TARGETS));
            return out;
        }
    }
    if visual && ["i", "a"].contains(&typed.as_str()) {
        return pairs(OBJECTS);
    }
    for (name, about) in KEYS
        .iter()
        .filter(|(name, _)| name.len() > typed.len() && name.starts_with(&typed))
    {
        let all = split_keys(name);
        let key = all.get(keys.len()).cloned().unwrap_or_default();
        let deep = all.len() > keys.len() + 1;
        if key.is_empty() || out.iter().any(|(known, _)| *known == key) {
            continue;
        }
        out.push((
            key.clone(),
            if deep {
                match key.as_str() {
                    "r" => "Code…".into(),
                    "c" => "Comment…".into(),
                    _ => "More…".into(),
                }
            } else {
                about.to_string()
            },
        ));
    }
    out
}
