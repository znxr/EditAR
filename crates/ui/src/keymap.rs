use crate::menu::{Cancel, Confirm, SelectFirst, SelectLast, SelectNext, SelectPrevious};
use gpui::{App, KeyBinding};

use crate::input_actions::*;
use crate::{CloseSubmenu, OpenSubmenu, Press};

const CONTEXT_MENU: Option<&str> = Some("ContextMenu");
const TEXT_INPUT: Option<&str> = Some("TextInput");

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("up", SelectPrevious, CONTEXT_MENU),
        KeyBinding::new("down", SelectNext, CONTEXT_MENU),
        KeyBinding::new("tab", SelectNext, CONTEXT_MENU),
        KeyBinding::new("shift-tab", SelectPrevious, CONTEXT_MENU),
        KeyBinding::new("home", SelectFirst, CONTEXT_MENU),
        KeyBinding::new("end", SelectLast, CONTEXT_MENU),
        KeyBinding::new("pageup", SelectFirst, CONTEXT_MENU),
        KeyBinding::new("pagedown", SelectLast, CONTEXT_MENU),
        KeyBinding::new("enter", Confirm, CONTEXT_MENU),
        KeyBinding::new("escape", Cancel, CONTEXT_MENU),
        KeyBinding::new("right", OpenSubmenu, CONTEXT_MENU),
        KeyBinding::new("left", CloseSubmenu, CONTEXT_MENU),
        KeyBinding::new("enter", Press, Some("Button")),
        KeyBinding::new("space", Press, Some("Button")),
    ]);

    cx.bind_keys([
        KeyBinding::new("left", MoveLeft, TEXT_INPUT),
        KeyBinding::new("right", MoveRight, TEXT_INPUT),
        KeyBinding::new("up", MoveUp, TEXT_INPUT),
        KeyBinding::new("down", MoveDown, TEXT_INPUT),
        KeyBinding::new("home", MoveToLineStart, TEXT_INPUT),
        KeyBinding::new("end", MoveToLineEnd, TEXT_INPUT),
        KeyBinding::new("shift-left", SelectLeft, TEXT_INPUT),
        KeyBinding::new("shift-right", SelectRight, TEXT_INPUT),
        KeyBinding::new("shift-up", SelectUp, TEXT_INPUT),
        KeyBinding::new("shift-down", SelectDown, TEXT_INPUT),
        KeyBinding::new("shift-home", SelectToLineStart, TEXT_INPUT),
        KeyBinding::new("shift-end", SelectToLineEnd, TEXT_INPUT),
        KeyBinding::new("backspace", Backspace, TEXT_INPUT),
        KeyBinding::new("shift-backspace", Backspace, TEXT_INPUT),
        KeyBinding::new("delete", Delete, TEXT_INPUT),
        KeyBinding::new("alt-backspace", DeleteWordLeft, TEXT_INPUT),
        KeyBinding::new("secondary-a", SelectAll, TEXT_INPUT),
        KeyBinding::new("secondary-c", Copy, TEXT_INPUT),
        KeyBinding::new("secondary-x", Cut, TEXT_INPUT),
        KeyBinding::new("secondary-v", Paste, TEXT_INPUT),
    ]);

    if cfg!(target_os = "macos") {
        cx.bind_keys([
            KeyBinding::new("alt-left", MoveWordLeft, TEXT_INPUT),
            KeyBinding::new("alt-right", MoveWordRight, TEXT_INPUT),
            KeyBinding::new("alt-shift-left", SelectWordLeft, TEXT_INPUT),
            KeyBinding::new("alt-shift-right", SelectWordRight, TEXT_INPUT),
            KeyBinding::new("cmd-left", MoveToLineStart, TEXT_INPUT),
            KeyBinding::new("cmd-right", MoveToLineEnd, TEXT_INPUT),
            KeyBinding::new("cmd-shift-left", SelectToLineStart, TEXT_INPUT),
            KeyBinding::new("cmd-shift-right", SelectToLineEnd, TEXT_INPUT),
            KeyBinding::new("cmd-up", MoveToStart, TEXT_INPUT),
            KeyBinding::new("cmd-down", MoveToEnd, TEXT_INPUT),
            KeyBinding::new("cmd-shift-up", SelectToStart, TEXT_INPUT),
            KeyBinding::new("cmd-shift-down", SelectToEnd, TEXT_INPUT),
            KeyBinding::new("alt-delete", DeleteWordRight, TEXT_INPUT),
            KeyBinding::new("cmd-backspace", DeleteToLineStart, TEXT_INPUT),
            KeyBinding::new("ctrl-a", MoveToLineStart, TEXT_INPUT),
            KeyBinding::new("ctrl-e", MoveToLineEnd, TEXT_INPUT),
        ]);
    } else {
        cx.bind_keys([
            KeyBinding::new("ctrl-left", MoveWordLeft, TEXT_INPUT),
            KeyBinding::new("ctrl-right", MoveWordRight, TEXT_INPUT),
            KeyBinding::new("ctrl-shift-left", SelectWordLeft, TEXT_INPUT),
            KeyBinding::new("ctrl-shift-right", SelectWordRight, TEXT_INPUT),
            KeyBinding::new("ctrl-home", MoveToStart, TEXT_INPUT),
            KeyBinding::new("ctrl-end", MoveToEnd, TEXT_INPUT),
            KeyBinding::new("ctrl-shift-home", SelectToStart, TEXT_INPUT),
            KeyBinding::new("ctrl-shift-end", SelectToEnd, TEXT_INPUT),
            KeyBinding::new("ctrl-backspace", DeleteWordLeft, TEXT_INPUT),
            KeyBinding::new("ctrl-delete", DeleteWordRight, TEXT_INPUT),
            KeyBinding::new("ctrl-u", DeleteToLineStart, TEXT_INPUT),
            KeyBinding::new("shift-delete", Cut, TEXT_INPUT),
            KeyBinding::new("ctrl-insert", Copy, TEXT_INPUT),
            KeyBinding::new("shift-insert", Paste, TEXT_INPUT),
        ]);
    }
}
