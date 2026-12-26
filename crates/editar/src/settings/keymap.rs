use std::rc::Rc;

use gpui::{Action, App, DummyKeyboardMapper, KeyBinding, KeyBindingContextPredicate};
use serde_json::{Value, json};
use ui::menu;

use crate::{
    api, editor::*, explorer, git::conflicts, git::panel::CommitChanges, git::pulls, settings,
    settings::keymaps, terminal, terminal::panel as terminal_panel, viewer::forms, vim,
    workspace::*,
};

macro_rules! bind {
    ($all:ident, $context:expr, $($keys:literal => $action:expr),* $(,)?) => {
        $all.extend([$(($keys, Box::new($action) as Box<dyn Action>, $context)),*])
    };
}

fn defaults(mac: bool) -> Vec<KeyBinding> {
    let mut all: Vec<(&str, Box<dyn Action>, Option<&str>)> = Vec::new();
    for context in ["Workspace", "Dialog", "Onboarding"] {
        bind!(all, Some(context), "tab" => ui::FocusNext, "shift-tab" => ui::FocusPrevious, "f6" => ui::FocusNext, "shift-f6" => ui::FocusPrevious);
    }
    bind!(all, Some("Terminal"), "tab" => gpui::NoAction, "shift-tab" => gpui::NoAction, "f6" => gpui::NoAction, "shift-f6" => gpui::NoAction, "shift-f10" => gpui::NoAction);
    bind!(all, Some("Workspace"),
        "secondary-p" => OpenFiles,
        "secondary-shift-p" => OpenPalette,
        "f1" => OpenPalette,
        "ctrl-g" => GoToLine,
        "secondary-shift-o" => GoToSymbol,
        "secondary-t" => GoToProjectSymbol,
        "secondary-o" => OpenFile,
        "secondary-k secondary-o" => OpenFolder,
        "secondary-r" => OpenRecent,
        "secondary-k secondary-a" => AddFolder,
        "secondary-k secondary-e" => SwitchFolder,
        "shift-f10" => OpenMenu,
        "menu" => OpenMenu,
        "secondary-k r" => SwitchRepository,
        "secondary-k g" => NextRepository,
        "secondary-k b" => SwitchBranch,
        "secondary-k e" => RevealActive,
        "secondary-k shift-enter" => PinTab,
        "secondary-\\" => SplitEditorRight,
        "secondary-k secondary-\\" => SplitEditorDown,
        "secondary-k secondary-right" => NextGroup,
        "secondary-k secondary-left" => PreviousGroup,
        "secondary-k shift-right" => MoveToNextGroup,
        "secondary-k secondary-shift-j" => JoinGroups,
        "ctrl-shift-pageup" => MoveTabLeft,
        "ctrl-shift-pagedown" => MoveTabRight,
        "secondary-n" => NewFile,
        "secondary-s" => Save,
        "secondary-shift-s" => SaveAs,
        "secondary-k s" => SaveAll,
        "secondary-k secondary-s" => OpenKeymap,
        "secondary-shift-n" => NewWindow,
        "secondary-w" => CloseTab,
        "secondary-k secondary-w" => CloseAll,
        "secondary-shift-t" => ReopenTab,
        "ctrl-tab" => NextTab,
        "ctrl-shift-tab" => PreviousTab,
        "ctrl-pagedown" => NextTab,
        "ctrl-pageup" => PreviousTab,
        "secondary-b" => ToggleSidebar,
        "secondary-alt-b" => ToggleAgent,
        "secondary-shift-a" => ZoomAgent,
        "secondary-i" => AskAgent,
        "secondary-shift-e" => ShowExplorer,
        "secondary-shift-f" => ShowSearch,
        "secondary-k secondary-f" => EditResults,
        "ctrl-shift-g" => ShowGit,
        "secondary-alt-g" => OpenGraph,
        "secondary-alt-r" => ShowApi,
        "ctrl-alt-v" => ToggleVim,
        "ctrl-f5" => RunProject,
        "secondary-shift-b" => BuildProject,
        "f5" => DebugProject,
        "shift-f5" => StopDebugger,
        "ctrl-shift-f5" => RestartDebugger,
        "f9" => ToggleBreakpoint,
        "shift-f9" => EditBreakpoint,
        "f10" => StepOver,
        "secondary-f10" => RunToCursor,
        "shift-f11" => StepOut,
        "secondary-shift-d" => ShowDebugger,
        "secondary-; t" => ShowTests,
        "secondary-; a" => RunAllTests,
        "secondary-; c" => RunNearestTest,
        "secondary-; f" => RunFileTests,
        "secondary-; e" => RunFailedTests,
        "secondary-; l" => RepeatTests,
        "secondary-; v" => CoverTests,
        "secondary-; d" => DebugNearestTest,
        "secondary-; s" => StopTests,
        "secondary-shift-v" => ToggleView,
        "secondary-e" => OpenRecentFile,
        "ctrl-`" => ToggleTerminal,
        "secondary-j" => ToggleTerminal,
        "ctrl-shift-`" => terminal_panel::NewTerminal,
        "ctrl-~" => terminal_panel::NewTerminal,
        "secondary-shift-u" => ShowCompare,
        "secondary-shift-r" => ShowPulls,
        "secondary-k i" => ShowTickets,
        "secondary-k p" => StartParallel,
        "secondary-k n" => NextTask,
        "secondary-shift-y" => ShowDocker,
        "secondary-k secondary-u" => OpenToolbox,
        "secondary-shift-m" => ShowProblems,
        "f4" => NextResult,
        "shift-f4" => PreviousResult,
        "secondary-," => OpenSettings,
        "secondary-k secondary-t" => SelectTheme,
        "secondary-k m" => SelectLanguage,
        "secondary-k z" => ToggleFocusMode,
        "secondary-k f" => CloseProject,
        "secondary-=" => ZoomIn,
        "secondary-+" => ZoomIn,
        "secondary--" => ZoomOut,
        "secondary-0" => ZoomReset,
        "secondary-q" => Quit,
    );
    if mac {
        bind!(all, Some("Workspace"), "ctrl--" => GoBack, "ctrl-shift--" => GoForward, "ctrl-cmd-f" => ToggleFullScreen, "cmd-shift-]" => NextTab, "cmd-shift-[" => PreviousTab);
        bind!(all, Some("Editor"), "alt-cmd-[" => Fold, "alt-cmd-]" => Unfold);
        bind!(all, Some("EditorPane"), "alt-cmd-f" => Replace, "cmd-g" => FindNext, "cmd-shift-g" => FindPrevious);
    } else {
        bind!(all, Some("Workspace"), "ctrl-alt--" => GoBack, "ctrl-shift--" => GoForward, "f11" => ToggleFullScreen);
        bind!(all, Some("Editor"), "ctrl-shift-[" => Fold, "ctrl-shift-]" => Unfold, "shift-alt-right" => ExpandSelection, "shift-alt-left" => ShrinkSelection);
        bind!(all, Some("EditorPane"), "ctrl-h" => Replace);
    }
    bind!(all, Some("Debugging"), "f11" => StepInto);
    bind!(all, Some("DebugPanel"),
        "up" => menu::SelectPrevious,
        "down" => menu::SelectNext,
        "enter" => menu::Confirm,
        "right" => explorer::Expand,
        "left" => explorer::Collapse,
        "delete" => explorer::DeletePath,
        "space" => crate::debug::view::ToggleItem,
        "a" => crate::debug::view::AddWatch,
    );
    bind!(all, Some("Debugger"), "escape" => menu::Cancel);
    bind!(all, Some("Tests"), "escape" => menu::Cancel);
    bind!(all, Some("TestList"),
        "up" => menu::SelectPrevious,
        "down" => menu::SelectNext,
        "enter" => menu::Confirm,
        "right" => explorer::Expand,
        "left" => explorer::Collapse,
        "r" => crate::tests::view::RunSelected,
    );
    bind!(all, Some("EditorPane"),
        "escape" => Escape,
        "secondary-f" => Find,
        "f3" => FindNext,
        "shift-f3" => FindPrevious,
    );
    for context in [
        "LogView",
        "GitGraph",
        "PullsPanel",
        "ComparePanel",
        "TicketsPanel",
        "ApiPanel",
        "Settings",
    ] {
        bind!(all, Some(context), "secondary-f" => Find);
    }
    if mac {
        bind!(all, Some("Editor"),
            "alt-left" => MoveWordLeft,
            "alt-right" => MoveWordRight,
            "alt-shift-left" => SelectWordLeft,
            "alt-shift-right" => SelectWordRight,
            "ctrl-shift-cmd-right" => ExpandSelection,
            "ctrl-shift-cmd-left" => ShrinkSelection,
            "cmd-left" => MoveHome,
            "cmd-right" => MoveEnd,
            "cmd-shift-left" => SelectHome,
            "cmd-shift-right" => SelectEnd,
            "cmd-up" => MoveStart,
            "cmd-down" => MoveFinish,
            "cmd-shift-up" => SelectStart,
            "cmd-shift-down" => SelectFinish,
            "cmd-alt-up" => CursorAbove,
            "cmd-alt-down" => CursorBelow,
            "alt-backspace" => DeleteWordLeft,
            "alt-delete" => DeleteWordRight,
        );
    } else {
        bind!(all, Some("Editor"),
            "ctrl-left" => MoveWordLeft,
            "ctrl-right" => MoveWordRight,
            "ctrl-shift-left" => SelectWordLeft,
            "ctrl-shift-right" => SelectWordRight,
            "ctrl-home" => MoveStart,
            "ctrl-end" => MoveFinish,
            "ctrl-shift-home" => SelectStart,
            "ctrl-shift-end" => SelectFinish,
            "ctrl-alt-up" => CursorAbove,
            "ctrl-alt-down" => CursorBelow,
            "ctrl-shift-up" => CursorAbove,
            "ctrl-shift-down" => CursorBelow,
            "ctrl-backspace" => DeleteWordLeft,
            "ctrl-delete" => DeleteWordRight,
            "ctrl-y" => Redo,
            "ctrl-insert" => Copy,
            "shift-insert" => Paste,
            "shift-delete" => Cut,
        );
    }
    bind!(all, Some("Editor"),
        "left" => MoveLeft,
        "right" => MoveRight,
        "up" => MoveUp,
        "down" => MoveDown,
        "home" => MoveHome,
        "end" => MoveEnd,
        "pageup" => PageUp,
        "pagedown" => PageDown,
        "shift-left" => SelectLeft,
        "shift-right" => SelectRight,
        "shift-up" => SelectUp,
        "shift-down" => SelectDown,
        "shift-home" => SelectHome,
        "shift-end" => SelectEnd,
        "shift-pageup" => SelectPageUp,
        "shift-pagedown" => SelectPageDown,
        "secondary-a" => SelectAll,
        "secondary-l" => SelectLine,
        "secondary-d" => SelectNext,
        "secondary-shift-l" => SelectAllMatches,
        "backspace" => Backspace,
        "shift-backspace" => Backspace,
        "delete" => Delete,
        "enter" => Newline,
        "shift-enter" => Newline,
        "secondary-enter" => NewlineBelow,
        "secondary-shift-enter" => NewlineAbove,
        "tab" => Indent,
        "shift-tab" => Outdent,
        "alt-\\" => SuggestCode,
        "secondary-]" => Indent,
        "secondary-[" => Outdent,
        "alt-up" => MoveLineUp,
        "alt-down" => MoveLineDown,
        "shift-alt-up" => DuplicateUp,
        "shift-alt-down" => DuplicateDown,
        "secondary-shift-k" => DeleteLine,
        "secondary-/" => ToggleComment,
        "secondary-z" => Undo,
        "secondary-shift-z" => Redo,
        "secondary-x" => Cut,
        "secondary-c" => Copy,
        "secondary-v" => Paste,
        "ctrl-space" => Complete,
        "ctrl-shift-space" => SignatureHelp,
        "secondary-k secondary-i" => Hover,
        "f12" => GoToDefinition,
        "alt-f12" => PeekDefinition,
        "shift-alt-f12" => PeekReferences,
        "ctrl-f12" => GoToImplementation,
        "secondary-shift-j" => JoinLines,
        "shift-alt-i" => CursorsAtLineEnds,
        "shift-f12" => FindReferences,
        "shift-alt-h" => ShowCallers,
        "f2" => Rename,
        "secondary-." => CodeActions,
        "shift-alt-f" => Format,
        "secondary-shift-\\" => GoToBracket,
        "secondary-k secondary-l" => ToggleFold,
        "secondary-k secondary-[" => FoldRecursively,
        "secondary-k secondary-]" => UnfoldRecursively,
        "secondary-k secondary-0" => FoldAll,
        "secondary-k secondary-j" => UnfoldAll,
        "secondary-k secondary-1" => FoldLevel1,
        "secondary-k secondary-2" => FoldLevel2,
        "secondary-k secondary-3" => FoldLevel3,
        "secondary-k secondary-4" => FoldLevel4,
        "secondary-k secondary-5" => FoldLevel5,
        "secondary-k secondary-6" => FoldLevel6,
        "secondary-k secondary-7" => FoldLevel7,
        "f8" => NextProblem,
        "shift-f8" => PreviousProblem,
        "alt-f3" => NextChange,
        "secondary-k secondary-alt-s" => StageChange,
        "shift-alt-f3" => PreviousChange,
    );
    bind!(all, Some("Terminal"),
        "ctrl-shift-c" => terminal::CopyText,
        "ctrl-shift-v" => terminal::PasteText,
        "ctrl-shift-k" => terminal::ClearTerminal,
        "shift-pageup" => terminal::ScrollPageUp,
        "shift-pagedown" => terminal::ScrollPageDown,
        "ctrl-shift-w" => terminal_panel::CloseTerminal,
        "ctrl-shift-d" => terminal_panel::SplitRight,
        "ctrl-shift-enter" => terminal_panel::SplitDown,
        "ctrl-shift-n" => terminal_panel::NextPane,
        "ctrl-pagedown" => terminal_panel::NextTerminal,
        "ctrl-pageup" => terminal_panel::PreviousTerminal,
        "ctrl-tab" => terminal_panel::NextTerminal,
        "ctrl-shift-tab" => terminal_panel::PreviousTerminal,
    );
    if mac {
        bind!(all, Some("Terminal"), "cmd-c" => terminal::CopyText, "cmd-v" => terminal::PasteText, "cmd-k" => terminal::ClearTerminal);
    }
    bind!(all, Some("ComparePanel"),
        "up" => menu::SelectPrevious,
        "down" => menu::SelectNext,
        "enter" => menu::Confirm,
    );
    bind!(all, Some("TicketText > TextInput"), "secondary-enter" => menu::Confirm);
    bind!(all, Some("MentionChoices > TextInput"),
        "up" => menu::SelectPrevious,
        "down" => menu::SelectNext,
        "enter" => menu::Confirm,
        "tab" => menu::Confirm,
        "escape" => menu::Cancel,
    );
    bind!(all, Some("TicketsPanel"),
        "up" => menu::SelectPrevious,
        "down" => menu::SelectNext,
        "enter" => menu::Confirm,
        "escape" => menu::Cancel,
    );
    bind!(all, Some("PullsPanel"),
        "up" => menu::SelectPrevious,
        "down" => menu::SelectNext,
        "enter" => menu::Confirm,
    );
    for context in ["PullView && !TextInput", "Review"] {
        bind!(all, Some(context),
            "up" => menu::SelectPrevious,
            "down" => menu::SelectNext,
            "k" => menu::SelectPrevious,
            "j" => menu::SelectNext,
            "enter" => menu::Confirm,
            "n" => pulls::NextFile,
            "p" => pulls::PreviousFile,
            "v" => pulls::MarkViewed,
            "shift-enter" => pulls::CommentOnOld,
        );
    }
    bind!(all, Some("Explorer"),
        "up" => menu::SelectPrevious,
        "down" => menu::SelectNext,
        "enter" => menu::Confirm,
        "right" => explorer::Expand,
        "left" => explorer::Collapse,
        "delete" => explorer::DeletePath,
        "shift-delete" => explorer::DeleteForever,
        "f2" => explorer::RenamePath,
    );
    bind!(all, Some("RepoList"),
        "up" => menu::SelectPrevious,
        "down" => menu::SelectNext,
        "enter" => menu::Confirm,
    );
    bind!(all, Some("Problems"),
        "up" => menu::SelectPrevious,
        "down" => menu::SelectNext,
        "enter" => menu::Confirm,
        "escape" => menu::Cancel,
    );
    for context in ["GitGraph", "LogView"] {
        bind!(all, Some(context),
            "up" => menu::SelectPrevious,
            "down" => menu::SelectNext,
            "escape" => menu::Cancel,
        );
    }
    bind!(all, Some("Conflicts"),
        "1" => conflicts::KeepCurrent,
        "2" => conflicts::KeepIncoming,
        "3" => conflicts::KeepBoth,
        "4" => conflicts::KeepOriginal,
        "down" => conflicts::NextConflict,
        "up" => conflicts::PreviousConflict,
        "j" => conflicts::NextConflict,
        "k" => conflicts::PreviousConflict,
        "s" => conflicts::SuggestMerge,
        "shift-s" => conflicts::SuggestAllMerges,
        "e" => conflicts::ShowConflictText,
        "enter" => conflicts::AcceptMerge,
        "secondary-z" => conflicts::UndoMerge,
        "secondary-shift-z" => conflicts::RedoMerge,
    );
    bind!(all, Some("Form"),
        "secondary-z" => forms::UndoField,
        "secondary-shift-z" => forms::RedoField,
        "ctrl-y" => forms::RedoField,
        "tab" => forms::NextField,
        "shift-tab" => forms::PreviousField,
        "escape" => menu::Cancel,
    );
    bind!(all, Some("ApiPanel"),
        "up" => menu::SelectPrevious,
        "down" => menu::SelectNext,
        "enter" => menu::Confirm,
        "right" => explorer::Expand,
        "left" => explorer::Collapse,
        "delete" => api::DeleteRequests,
        "f2" => api::RenameRequest,
        "secondary-a" => api::SelectRequests,
        "secondary-z" => api::UndoDelete,
        "escape" => menu::Cancel,
    );
    bind!(all, Some("PairRow"), "secondary-/" => api::ToggleField, "secondary-shift-k" => api::RemoveField);
    bind!(all, Some("ApiRequest"), "secondary-enter" => api::SendRequest);
    bind!(all, Some("ApiRequest > EditorPane > Editor"), "secondary-enter" => api::SendRequest);
    bind!(all, Some("VimLine"),
        "up" => menu::SelectPrevious,
        "down" => menu::SelectNext,
        "tab" => vim::view::Complete,
        "escape" => menu::Cancel,
        "ctrl-c" => menu::Cancel,
        "ctrl-[" => menu::Cancel,
    );
    bind!(all, Some("CommitMessage > TextInput"), "secondary-enter" => CommitChanges);
    bind!(all, Some("Onboarding"), "enter" => menu::Confirm, "escape" => menu::Cancel);
    bind!(all, Some("Dialog"), "enter" => menu::Confirm, "escape" => menu::Cancel);
    bind!(all, Some("AgentChoices > TextInput"),
        "up" => menu::SelectPrevious,
        "down" => menu::SelectNext,
        "enter" => menu::Confirm,
        "tab" => menu::Confirm,
        "escape" => menu::Cancel,
    );
    bind!(all, Some("Palette > TextInput"),
        "secondary-enter" => crate::palette::OpenBeside,
        "up" => menu::SelectPrevious,
        "down" => menu::SelectNext,
        "enter" => menu::Confirm,
        "escape" => menu::Cancel,
    );
    let main = if mac { "cmd" } else { "ctrl" };
    all.into_iter()
        .filter_map(|(keys, action, context)| {
            binding(&keys.replace("secondary", main), action, context)
        })
        .collect()
}

fn binding(keys: &str, action: Box<dyn Action>, context: Option<&str>) -> Option<KeyBinding> {
    let predicate = match context {
        Some(context) => Some(Rc::new(KeyBindingContextPredicate::parse(context).ok()?)),
        None => None,
    };
    KeyBinding::load(
        &keymaps::canonical(keys)?,
        action,
        predicate,
        false,
        None,
        &DummyKeyboardMapper,
    )
    .ok()
}

pub fn keys_of(binding: &KeyBinding) -> String {
    binding
        .keystrokes()
        .iter()
        .map(|key| key.inner().unparse())
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_main(binding: &KeyBinding) -> bool {
    binding.predicate().is_some_and(|context| {
        ["Workspace", "Editor", "EditorPane"].contains(&context.to_string().as_str())
    })
}

fn kept(base: &str, mac: bool) -> Vec<KeyBinding> {
    let mut all = defaults(mac);
    let official: Vec<_> = keymaps::official_for(base, mac)
        .into_iter()
        .filter_map(|(action, keys)| Some((action, keymaps::canonical(keys)?)))
        .collect();
    all.retain(|binding| {
        let keys = keys_of(binding);
        let first = keys.split(' ').next().unwrap_or_default();
        let replaced = official
            .iter()
            .any(|(action, _)| *action == binding.action().name())
            && !keymaps::is_plain(&keys);
        let taken = is_main(binding)
            && official.iter().any(|(action, own)| {
                (*own == keys || *own == first) && keymaps::context(action) != "Terminal"
            });
        !replaced && !taken
    });
    all
}

fn based_on(base: &str, cx: &App) -> Vec<KeyBinding> {
    let mut all = kept(base, cfg!(target_os = "macos"));
    for (action, keys) in keymaps::official(base) {
        if let Ok(built) = cx.build_action(action, None) {
            all.extend(binding(keys, built, Some(keymaps::context(action))));
        }
    }
    all
}

pub fn init(cx: &mut App) {
    let mut all = based_on(&settings::text("keymap_base", cx), cx);
    let saved = settings::get("keymap", cx);
    let saved: Vec<_> = saved.as_array().into_iter().flatten().collect();
    for entry in &saved {
        if let Some(gone) = entry["default"].as_str().and_then(keymaps::canonical) {
            all.retain(|binding| {
                !(entry["action"] == binding.action().name()
                    && keys_of(binding) == gone
                    && entry["context"]
                        == json!(binding.predicate().map(|context| context.to_string())))
            });
        }
    }
    for entry in &saved {
        if let (Some(keys), Ok(action)) = (
            entry["keys"].as_str(),
            cx.build_action(entry["action"].as_str().unwrap_or_default(), None),
        ) {
            all.extend(binding(keys, action, entry["context"].as_str()));
        }
    }
    for custom in crate::commands::every(cx) {
        for context in ["Workspace", "EditorPane", "Editor"] {
            all.extend(binding(
                &custom.key,
                Box::new(crate::commands::RunCustom {
                    name: custom.name.clone(),
                }),
                Some(context),
            ));
        }
    }
    cx.bind_keys(all);
}

pub fn keys_text(keys: &str) -> Option<gpui::SharedString> {
    binding(keys, Box::new(gpui::NoAction), None)
        .as_ref()
        .map(ui::key_binding_text)
}

pub fn uses(keys: &str, cx: &App) -> Option<String> {
    let keys = keymaps::canonical(keys)?;
    let all = cx.key_bindings();
    let all = all.borrow();
    let found = all.bindings().find(|one| {
        is_main(one) && keys_of(one) == keys && one.action().name() != "workspace::RunCustom"
    })?;
    Some(
        found
            .action()
            .name()
            .rsplit("::")
            .next()
            .unwrap_or_default()
            .to_string(),
    )
}

fn shown(all: &[KeyBinding], actions: &[&str]) -> Vec<Option<gpui::SharedString>> {
    actions
        .iter()
        .map(|action| {
            all.iter()
                .rev()
                .find(|one| one.action().name() == *action)
                .map(ui::key_binding_text)
        })
        .collect()
}

pub fn samples(base: &str, actions: &[&str], cx: &App) -> Vec<Option<gpui::SharedString>> {
    shown(&based_on(base, cx), actions)
}

pub fn current(actions: &[&str], cx: &App) -> Vec<Option<gpui::SharedString>> {
    let all: Vec<_> = cx.key_bindings().borrow().bindings().cloned().collect();
    shown(&all, actions)
}

pub fn refresh(cx: &mut App) {
    cx.clear_key_bindings();
    ui::init(cx);
    init(cx);
    cx.refresh_windows();
}

pub fn import(base: &str, found: &keymaps::Found, cx: &mut App) -> usize {
    let entries = keymaps::entries(found, base);
    let count = entries.len();
    settings::set("keymap_base", json!(base), cx);
    reload(entries, cx);
    count
}

const ONCE: [&str; 22] = [
    "workspace::RunCustom",
    "workspace::ToggleFocusMode",
    "workspace::ToggleTerminal",
    "workspace::ShowProblems",
    "workspace::ToggleSidebar",
    "workspace::ToggleAgent",
    "workspace::ZoomAgent",
    "workspace::ShowExplorer",
    "workspace::ShowSearch",
    "workspace::ShowGit",
    "workspace::ShowApi",
    "workspace::ShowCompare",
    "workspace::ShowPulls",
    "workspace::ShowTickets",
    "workspace::ShowDocker",
    "workspace::ToggleView",
    "workspace::ToggleFullScreen",
    "workspace::NewWindow",
    "workspace::NewFile",
    "terminal::NewTerminal",
    "terminal::SplitRight",
    "terminal::SplitDown",
];

pub fn runs_once(key: &gpui::Keystroke, cx: &App) -> bool {
    let keys = key.unparse();
    cx.key_bindings().borrow().bindings().any(|one| {
        ONCE.contains(&one.action().name()) && keys_of(one).rsplit(' ').next() == Some(&keys)
    })
}

pub fn set_base(base: &str, cx: &mut App) {
    settings::set("keymap_base", json!(base), cx);
    refresh(cx);
}

fn reload(entries: Vec<Value>, cx: &mut App) {
    settings::set("keymap", json!(entries), cx);
    refresh(cx);
}

fn same(entry: &Value, action: &str, context: &Option<String>, keys: &str) -> bool {
    entry["action"] == action
        && entry["context"] == json!(context)
        && entry["keys"]
            .as_str()
            .and_then(keymaps::canonical)
            .as_deref()
            == Some(keys)
}

pub fn is_custom(action: &str, context: &Option<String>, keys: &str, cx: &App) -> bool {
    let saved = settings::get("keymap", cx);
    saved
        .as_array()
        .into_iter()
        .flatten()
        .any(|entry| same(entry, action, context, keys))
}

pub fn rebind(
    action: &str,
    context: &Option<String>,
    current: &str,
    keys: Option<&str>,
    cx: &mut App,
) -> bool {
    if keys.is_some_and(|keys| keymaps::canonical(keys).is_none()) {
        return false;
    }
    let mut entries = settings::get("keymap", cx)
        .as_array()
        .cloned()
        .unwrap_or_default();
    match entries.iter_mut().find(|entry| same(entry, action, context, current)) {
        Some(entry) => entry["keys"] = json!(keys),
        None => entries.push(json!({ "action": action, "context": context, "default": (!current.is_empty()).then_some(current), "keys": keys })),
    }
    entries.retain(|entry| !(entry["keys"].is_null() && entry["default"].is_null()));
    reload(entries, cx);
    true
}

pub fn reset(action: &str, context: &Option<String>, keys: &str, cx: &mut App) {
    let mut entries = settings::get("keymap", cx)
        .as_array()
        .cloned()
        .unwrap_or_default();
    entries.retain(|entry| !same(entry, action, context, keys));
    reload(entries, cx);
}

pub fn reset_all(cx: &mut App) {
    reload(Vec::new(), cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn whole(base: &str, mac: bool) -> Vec<(String, String, String)> {
        let own = kept(base, mac).into_iter().map(|one| {
            (
                one.predicate()
                    .map(|context| context.to_string())
                    .unwrap_or_default(),
                keys_of(&one),
                one.action().name().to_string(),
            )
        });
        let official = keymaps::official_for(base, mac)
            .into_iter()
            .map(|(action, keys)| {
                (
                    keymaps::context(action).to_string(),
                    keymaps::canonical(keys)
                        .unwrap()
                        .replace("cmd-", "super-")
                        .replace("win-", "super-"),
                    action.to_string(),
                )
            });
        own.chain(official)
            .map(|(context, keys, action)| {
                let keys = keys.replace("cmd-", "super-").replace("win-", "super-");
                (context, keys, action)
            })
            .collect()
    }

    #[test]
    fn bases_replace_shortcuts() {
        let known: Vec<_> = gpui::generate_list_of_all_registered_actions()
            .map(|one| one.name)
            .collect();
        assert!(ONCE.iter().all(|name| known.contains(name)));
        for mac in [false, true] {
            let main = if mac { "super" } else { "ctrl" };
            let has = |base: &str, keys: &str, action: &str| {
                assert!(
                    whole(base, mac)
                        .iter()
                        .any(|one| one.1 == keys && one.2 == action),
                    "{base} mac={mac} {keys} {action}"
                )
            };
            has("EditAR", &format!("{main}-d"), "editor::SelectNext");
            has("JetBrains", &format!("{main}-d"), "editor::DuplicateDown");
            assert!(
                defaults(mac).len() > 150
                    && !whole("JetBrains", mac)
                        .iter()
                        .any(|one| one.1 == format!("{main}-d") && one.2 == "editor::SelectNext")
            );
            for (base, _) in keymaps::BASES {
                for (keys, action) in [
                    ("enter", "editor::Newline"),
                    ("backspace", "editor::Backspace"),
                    ("shift-left", "editor::SelectLeft"),
                    ("tab", "editor::Indent"),
                    ("escape", "editor::Escape"),
                ] {
                    has(base, keys, action);
                }
                for action in [
                    "workspace::ToggleTerminal",
                    "workspace::OpenPalette",
                    "workspace::OpenFiles",
                    "editor::Find",
                    "editor::Copy",
                    "editor::Paste",
                    "editor::Undo",
                ] {
                    assert!(
                        whole(base, mac).iter().any(|one| one.2 == action),
                        "{base} mac={mac} has no {action}"
                    );
                }
                assert!(
                    keymaps::official_for(base, mac)
                        .iter()
                        .all(|(action, _)| known.contains(action))
                );
            }
        }
    }

    #[test]
    fn shortcuts_do_not_clash() {
        let mut issues = Vec::new();
        for mac in [false, true] {
            let taken: &[&str] = if mac {
                &[
                    "super-h",
                    "alt-super-h",
                    "super-tab",
                    "super-space",
                    "super-m",
                    "super-`",
                    "alt-super-escape",
                    "ctrl-super-q",
                    "super-shift-3",
                    "super-#",
                    "super-$",
                    "super-%",
                ]
            } else {
                &[
                    "alt-f4",
                    "alt-tab",
                    "ctrl-alt-delete",
                    "ctrl-alt-t",
                    "ctrl-alt-l",
                ]
            };
            for (base, _) in keymaps::BASES {
                let all = whole(base, mac);
                let mains: Vec<_> = all
                    .iter()
                    .filter(|one| ["Workspace", "Editor", "EditorPane"].contains(&one.0.as_str()))
                    .collect();
                for (ix, one) in all.iter().enumerate() {
                    for other in all[ix + 1..]
                        .iter()
                        .filter(|other| other.0 == one.0 && other.1 == one.1 && other.2 != one.2)
                    {
                        issues.push(format!(
                            "{base} mac={mac} {} in {}: {} and {}",
                            one.1, one.0, one.2, other.2
                        ));
                    }
                }
                for one in &mains {
                    for other in mains
                        .iter()
                        .filter(|other| other.1.starts_with(&format!("{} ", one.1)))
                    {
                        issues.push(format!(
                            "{base} mac={mac} {} ({}) delays {} ({})",
                            one.1, one.2, other.1, other.2
                        ));
                    }
                    for other in mains.iter().filter(|other| {
                        one.0 == "Workspace" && other.0 != "Workspace" && other.1 == one.1
                    }) {
                        issues.push(format!(
                            "{base} mac={mac} {}: {} hides {}",
                            one.1, other.2, one.2
                        ));
                    }
                    if taken.contains(&one.1.as_str()) {
                        issues.push(format!(
                            "{base} mac={mac} {} belongs to the system ({})",
                            one.1, one.2
                        ));
                    }
                }
            }
        }
        println!("{}", issues.join("\n"));
        issues.retain(|one| !ALLOWED.iter().any(|known| one.contains(known)));
        assert!(issues.is_empty());
    }

    const ALLOWED: [&str; 7] = [
        "tab: editor::Indent hides focus::FocusNext",
        "shift-tab: editor::Outdent hides focus::FocusPrevious",
        "JetBrains mac=false ctrl-alt-l belongs",
        "Zed mac=false ctrl-alt-t belongs",
        "JetBrains mac=true ctrl-alt--: editor::FoldRecursively hides workspace::ZoomOut",
        "JetBrains mac=true ctrl-alt-=: editor::UnfoldRecursively hides workspace::ZoomIn",
        "Zed mac=true super-f: editor::Find hides workspace::ShowSearch",
    ];
}
