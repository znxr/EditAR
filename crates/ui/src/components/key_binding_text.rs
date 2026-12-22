use gpui::{Action, App, KeyBinding, KeybindingKeystroke, SharedString};

pub(crate) const MAC: bool = cfg!(target_os = "macos");
pub const MAIN_KEY: &str = if MAC { "⌘" } else { "Ctrl" };
const CHORD_SEPARATOR: &str = "  ";

pub fn key_binding_text(binding: &KeyBinding) -> SharedString {
    binding
        .keystrokes()
        .iter()
        .map(keystroke_text)
        .collect::<Vec<_>>()
        .join(CHORD_SEPARATOR)
        .into()
}

fn binding_signature(binding: &gpui::KeyBinding) -> (String, Option<String>) {
    let keys = binding
        .keystrokes()
        .iter()
        .map(|keystroke| keystroke.inner().unparse())
        .collect::<Vec<_>>()
        .join(" ");
    (
        keys,
        binding.predicate().map(|predicate| predicate.to_string()),
    )
}

fn same_keys(a: &gpui::KeyBinding, b: &gpui::KeyBinding) -> bool {
    let (a, b) = (a.keystrokes(), b.keystrokes());
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| {
            let (a, b) = (a.inner(), b.inner());
            a.key == b.key && a.modifiers == b.modifiers
        })
}

pub fn is_shadowed(bindings: &[&KeyBinding], ix: usize) -> bool {
    let Some(binding) = bindings.get(ix) else {
        return false;
    };
    let mut later = bindings[ix + 1..]
        .iter()
        .filter(|later| same_keys(later, binding))
        .peekable();
    if later.peek().is_none() {
        return false;
    }
    let signature = binding_signature(binding);
    later.any(|later| binding_signature(later) == signature)
}

pub fn action_key(action: &dyn Action, cx: &App) -> Option<SharedString> {
    let keymap = cx.key_bindings();
    let keymap = keymap.borrow();
    let bindings: Vec<_> = keymap.bindings().collect();
    bindings
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, binding)| binding.action().partial_eq(action))
        .find(|(ix, _)| !is_shadowed(&bindings, *ix))
        .map(|(_, binding)| key_binding_text(binding))
}

pub(crate) fn platform_keys(keys: SharedString) -> SharedString {
    if !MAC {
        return keys;
    }
    keys.split(CHORD_SEPARATOR)
        .map(mac_chord)
        .collect::<Vec<_>>()
        .join(CHORD_SEPARATOR)
        .into()
}

fn mac_chord(chord: &str) -> String {
    let tokens: Vec<&str> = chord.split_whitespace().collect();
    let Some((key, modifiers)) = tokens.split_last() else {
        return String::new();
    };
    let keeps_control = matches!(*key, "`" | "Tab");
    let (mut control, mut alt, mut shift, mut command) = (false, false, false, false);
    let mut rest = String::new();
    for token in modifiers {
        match *token {
            "Ctrl" | "Control" if keeps_control => control = true,
            "Ctrl" | "Control" | "Cmd" | "Command" | "Super" => command = true,
            "Alt" | "Option" => alt = true,
            "Shift" => shift = true,
            other => rest.push_str(other),
        }
    }
    let mut text: String = [(control, '⌃'), (alt, '⌥'), (shift, '⇧'), (command, '⌘')]
        .into_iter()
        .filter_map(|(on, glyph)| on.then_some(glyph))
        .collect();
    text.push_str(&rest);
    text.push_str(key);
    text
}

fn keystroke_text(keystroke: &KeybindingKeystroke) -> String {
    let modifiers = keystroke.modifiers();
    let key = key_text(keystroke.key());
    if MAC {
        let mut text = String::new();
        if modifiers.control {
            text.push('⌃');
        }
        if modifiers.alt {
            text.push('⌥');
        }
        if modifiers.shift {
            text.push('⇧');
        }
        if modifiers.platform {
            text.push('⌘');
        }
        if modifiers.function {
            text.push_str("fn");
        }
        text.push_str(&key);
        return text;
    }
    let mut parts: Vec<&str> = Vec::with_capacity(5);
    if modifiers.control {
        parts.push("Ctrl");
    }
    if modifiers.alt {
        parts.push("Alt");
    }
    if modifiers.shift {
        parts.push("Shift");
    }
    if modifiers.platform {
        parts.push("Super");
    }
    if modifiers.function {
        parts.push("Fn");
    }
    parts.push(&key);
    parts.join(" ")
}

fn key_text(key: &str) -> String {
    let named = match key {
        "shift" if MAC => "⇧",
        "control" if MAC => "⌃",
        "alt" if MAC => "⌥",
        "platform" if MAC => "⌘",
        "control" => "Ctrl",
        "platform" => "Super",
        "insert" => "Ins",
        "enter" => "Enter",
        "escape" => "Esc",
        "backspace" => "Backspace",
        "delete" => "Del",
        "tab" => "Tab",
        "space" => "Space",
        "up" => "↑",
        "down" => "↓",
        "left" => "←",
        "right" => "→",
        "pageup" => "PgUp",
        "pagedown" => "PgDn",
        "home" => "Home",
        "end" => "End",
        _ => "",
    };
    if !named.is_empty() {
        return named.to_string();
    }
    let mut chars = key.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}
