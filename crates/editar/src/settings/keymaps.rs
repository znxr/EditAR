use std::path::Path;

use gpui::{Keystroke, Modifiers};
use regex::Regex;
use serde_json::{Value, json};

use crate::settings;

pub const BASES: [(&str, &str); 4] = [
    ("EditAR", ""),
    ("VS Code", "vscode"),
    ("JetBrains", "jetbrains"),
    ("Zed", "zed"),
];

const OFFICIAL: &str = include_str!("keymaps.txt");

const COMMANDS: &str = "
workspace::OpenPalette | workbench.action.showCommands | command_palette::Toggle | GotoAction
workspace::OpenFiles | workbench.action.quickOpen | file_finder::Toggle | GotoFile GotoClass SearchEverywhere
workspace::GoToLine | workbench.action.gotoLine | go_to_line::Toggle | GotoLine
workspace::GoToSymbol | workbench.action.gotoSymbol | outline::Toggle | FileStructurePopup
workspace::OpenFile | workbench.action.files.openFile | workspace::OpenFiles | OpenFile
workspace::OpenFolder | workbench.action.files.openFolder | workspace::Open |
workspace::OpenRecent | workbench.action.openRecent | projects::OpenRecent | ManageRecentProjects
workspace::CloseProject | workbench.action.closeFolder | | CloseProject
workspace::OpenRecentFile | | | RecentFiles
workspace::NewFile | workbench.action.files.newUntitledFile | workspace::NewFile | NewScratchFile
workspace::Save | workbench.action.files.save | workspace::Save |
workspace::SaveAs | workbench.action.files.saveAs | workspace::SaveAs | SaveAs
workspace::SaveAll | workbench.action.files.saveAll saveAll | workspace::SaveAll | SaveAll
workspace::SaveWithoutFormatting | workbench.action.files.saveWithoutFormatting | workspace::SaveWithoutFormat |
workspace::CloseTab | workbench.action.closeActiveEditor | pane::CloseActiveItem | CloseContent CloseActiveTab
workspace::CloseOthers | workbench.action.closeOtherEditors | pane::CloseOtherItems | CloseAllEditorsButActive
workspace::CloseAll | workbench.action.closeAllEditors workbench.action.closeEditorsInGroup | workspace::CloseAllItemsAndPanes pane::CloseAllItems | CloseAllEditors
workspace::ReopenTab | workbench.action.reopenClosedEditor | pane::ReopenClosedItem | ReopenClosedTab
workspace::NextTab | workbench.action.nextEditor workbench.action.quickOpenPreviousRecentlyUsedEditorInGroup | pane::ActivateNextItem tab_switcher::Toggle | NextTab NextEditorTab Switcher
workspace::PreviousTab | workbench.action.previousEditor workbench.action.quickOpenLeastRecentlyUsedEditorInGroup | pane::ActivatePreviousItem tab_switcher::ToggleLast | PreviousTab PreviousEditorTab
workspace::GoBack | workbench.action.navigateBack | pane::GoBack | Back
workspace::GoForward | workbench.action.navigateForward | pane::GoForward | Forward
workspace::ToggleSidebar | workbench.action.toggleSidebarVisibility | workspace::ToggleLeftDock | HideSideWindows
workspace::ToggleAgent | workbench.action.toggleAuxiliaryBar | workspace::ToggleRightDock |
workspace::AskAgent | workbench.panel.chat workbench.action.chat.open | agent::ToggleFocus |
workspace::ShowExplorer | workbench.view.explorer | project_panel::ToggleFocus | ActivateProjectToolWindow
workspace::ShowSearch | workbench.view.search workbench.action.findInFiles workbench.action.replaceInFiles | project_search::ToggleFocus pane::DeploySearch | FindInPath ReplaceInPath ActivateFindToolWindow
workspace::ShowGit | workbench.view.scm | git_panel::ToggleFocus | CheckinProject ActivateCommitToolWindow
workspace::OpenGraph | git-graph.view | git_graph::Open | ActivateVersionControlToolWindow
workspace::SwitchBranch | git.checkout | branches::OpenRecent git::Branch | Git.Branches
workspace::ToggleBlame | git.blame.toggleEditorDecoration gitlens.toggleLineBlame | editor::ToggleGitBlameInline | Annotate
workspace::ToggleTerminal | workbench.action.terminal.toggleTerminal workbench.action.togglePanel | terminal_panel::Toggle workspace::ToggleBottomDock | ActivateTerminalToolWindow
workspace::ShowProblems | workbench.actions.view.problems | diagnostics::Deploy | ActivateProblemsViewToolWindow
workspace::OpenSettings | workbench.action.openSettings | zed::OpenSettings | ShowSettings
workspace::OpenSettingsFile | workbench.action.openSettingsJson | zed::OpenSettingsFile |
workspace::OpenKeymap | workbench.action.openGlobalKeybindings | zed::OpenKeymap |
workspace::SelectTheme | workbench.action.selectTheme | theme_selector::Toggle | QuickChangeScheme
workspace::SelectLanguage | workbench.action.editor.changeLanguageMode | language_selector::Toggle |
workspace::ZoomIn | workbench.action.zoomIn | zed::IncreaseBufferFontSize zed::IncreaseUiFontSize | ZoomInIdeAction EditorIncreaseFontSizeGlobal
workspace::ZoomOut | workbench.action.zoomOut | zed::DecreaseBufferFontSize zed::DecreaseUiFontSize | ZoomOutIdeAction EditorDecreaseFontSizeGlobal
workspace::ZoomReset | workbench.action.zoomReset | zed::ResetBufferFontSize zed::ResetUiFontSize | ResetIdeScaleAction
workspace::NewWindow | workbench.action.newWindow | workspace::NewWindow |
workspace::ToggleFullScreen | workbench.action.toggleFullScreen | zed::ToggleFullScreen | ToggleFullScreen
workspace::ToggleFocusMode | workbench.action.toggleZenMode | | ToggleDistractionFreeMode ToggleZenMode
workspace::CopyPath | copyFilePath workbench.action.files.copyPathOfActiveFile | workspace::CopyPath editor::CopyPath | CopyPaths
workspace::ToggleView | markdown.togglePreview markdown.showPreview | markdown::OpenPreview |
workspace::ToggleMinimap | editor.action.toggleMinimap | editor::ToggleMinimap |
workspace::FileHistory | git.viewFileHistory | git::FileHistory | Vcs.ShowTabbedFileHistory
workspace::DiffWithHead | git.openChange | git::Diff |
workspace::Quit | workbench.action.quit | zed::Quit | Exit
terminal::NewTerminal | workbench.action.terminal.new | workspace::NewTerminal | Terminal.NewTab
terminal::CopyText | workbench.action.terminal.copySelection | terminal::Copy |
terminal::PasteText | workbench.action.terminal.paste | terminal::Paste |
terminal::ClearTerminal | workbench.action.terminal.clear | terminal::Clear | Terminal.ClearBuffer
terminal::SplitRight | workbench.action.terminal.split | |
explorer::RenamePath | renameFile | project_panel::Rename |
explorer::DeletePath | moveFileToTrash | project_panel::Trash |
explorer::DeleteForever | deleteFile | project_panel::Delete |
editor::Find | actions.find | buffer_search::Deploy | Find
editor::Replace | editor.action.startFindReplaceAction | buffer_search::DeployReplace | Replace
editor::FindNext | editor.action.nextMatchFindAction | search::SelectNextMatch | FindNext
editor::FindPrevious | editor.action.previousMatchFindAction | search::SelectPreviousMatch | FindPrevious
editor::MoveWordLeft | cursorWordLeft cursorWordStartLeft | editor::MoveToPreviousWordStart | EditorPreviousWord
editor::MoveWordRight | cursorWordEndRight cursorWordRight | editor::MoveToNextWordEnd | EditorNextWord
editor::SelectWordLeft | cursorWordLeftSelect cursorWordStartLeftSelect | editor::SelectToPreviousWordStart | EditorPreviousWordWithSelection
editor::SelectWordRight | cursorWordEndRightSelect cursorWordRightSelect | editor::SelectToNextWordEnd | EditorNextWordWithSelection
editor::MoveStart | cursorTop | editor::MoveToBeginning | EditorTextStart
editor::MoveFinish | cursorBottom | editor::MoveToEnd | EditorTextEnd
editor::SelectStart | cursorTopSelect | editor::SelectToBeginning | EditorTextStartWithSelection
editor::SelectFinish | cursorBottomSelect | editor::SelectToEnd | EditorTextEndWithSelection
editor::SelectAll | editor.action.selectAll | editor::SelectAll | $SelectAll
editor::SelectLine | expandLineSelection | editor::SelectLine | EditorSelectLine
editor::SelectNext | editor.action.addSelectionToNextFindMatch | editor::SelectNext | SelectNextOccurrence
editor::SelectAllMatches | editor.action.selectHighlights editor.action.changeAll | editor::SelectAllMatches | SelectAllOccurrences
editor::ExpandSelection | editor.action.smartSelect.expand | editor::SelectLargerSyntaxNode | EditorSelectWord
editor::ShrinkSelection | editor.action.smartSelect.shrink | editor::SelectSmallerSyntaxNode | EditorUnSelectWord
editor::CursorAbove | editor.action.insertCursorAbove | editor::AddSelectionAbove | EditorCloneCaretAbove
editor::CursorBelow | editor.action.insertCursorBelow | editor::AddSelectionBelow | EditorCloneCaretBelow
editor::CursorsAtLineEnds | editor.action.insertCursorAtEndOfEachLineSelected | editor::SplitSelectionIntoLines | EditorAddCaretPerSelectedLine
editor::DeleteWordLeft | deleteWordLeft | editor::DeleteToPreviousWordStart | EditorDeleteToWordStart
editor::DeleteWordRight | deleteWordRight | editor::DeleteToNextWordEnd | EditorDeleteToWordEnd
editor::DeleteLine | editor.action.deleteLines | editor::DeleteLine | EditorDeleteLine
editor::DeleteToLineEnd | deleteAllRight | editor::DeleteToEndOfLine editor::CutToEndOfLine | EditorDeleteToLineEnd
editor::NewlineBelow | editor.action.insertLineAfter | editor::NewlineBelow | EditorStartNewLine
editor::NewlineAbove | editor.action.insertLineBefore | editor::NewlineAbove | EditorStartNewLineBefore
editor::JoinLines | editor.action.joinLines | editor::JoinLines | EditorJoinLines
editor::Indent | editor.action.indentLines | editor::Indent |
editor::Outdent | editor.action.outdentLines | editor::Outdent |
editor::MoveLineUp | editor.action.moveLinesUpAction | editor::MoveLineUp | MoveLineUp MoveStatementUp
editor::MoveLineDown | editor.action.moveLinesDownAction | editor::MoveLineDown | MoveLineDown MoveStatementDown
editor::DuplicateUp | editor.action.copyLinesUpAction | editor::DuplicateLineUp |
editor::DuplicateDown | editor.action.copyLinesDownAction | editor::DuplicateLineDown | EditorDuplicate
editor::ToggleComment | editor.action.commentLine | editor::ToggleComments | CommentByLineComment
editor::ToggleCase | | editor::ToggleCase editor::ConvertToOppositeCase | EditorToggleCase
editor::UpperCase | editor.action.transformToUppercase | editor::ConvertToUpperCase |
editor::LowerCase | editor.action.transformToLowercase | editor::ConvertToLowerCase |
editor::ScrollLineUp | scrollLineUp | editor::LineUp | EditorScrollUp
editor::ScrollLineDown | scrollLineDown | editor::LineDown | EditorScrollDown
editor::Undo | undo | editor::Undo | $Undo
editor::Redo | redo | editor::Redo | $Redo
editor::Cut | editor.action.clipboardCutAction | editor::Cut | $Cut
editor::Copy | editor.action.clipboardCopyAction | editor::Copy | $Copy
editor::Paste | editor.action.clipboardPasteAction | editor::Paste | $Paste
editor::Complete | editor.action.triggerSuggest | editor::ShowCompletions | CodeCompletion SmartTypeCompletion
editor::SignatureHelp | editor.action.triggerParameterHints | editor::ShowSignatureHelp | ParameterInfo
editor::Hover | editor.action.showHover | editor::Hover | QuickJavaDoc ShowErrorDescription
editor::GoToDefinition | editor.action.revealDefinition | editor::GoToDefinition | GotoDeclaration
editor::GoToTypeDefinition | editor.action.goToTypeDefinition | editor::GoToTypeDefinition | GotoTypeDeclaration
editor::GoToImplementation | editor.action.goToImplementation | editor::GoToImplementation | GotoImplementation
editor::FindReferences | editor.action.goToReferences references-view.findReferences | editor::FindAllReferences | FindUsages ShowUsages
editor::Rename | editor.action.rename | editor::Rename | RenameElement
editor::CodeActions | editor.action.quickFix | editor::ToggleCodeActions | ShowIntentionActions
editor::Format | editor.action.formatDocument editor.action.formatDocument.none | editor::Format | ReformatCode
editor::FormatWith | editor.action.formatDocument.multiple | |
editor::FormatSelection | editor.action.formatSelection | editor::FormatSelections |
editor::GoToBracket | editor.action.jumpToBracket | editor::MoveToEnclosingBracket | EditorMatchBrace
editor::NextChange | editor.action.dirtydiff.next workbench.action.editor.nextChange | editor::GoToHunk | VcsShowNextChangeMarker
editor::PreviousChange | editor.action.dirtydiff.previous workbench.action.editor.previousChange | editor::GoToPreviousHunk | VcsShowPrevChangeMarker
editor::StageChange | git.stageSelectedRanges | git::StageAndNext |
editor::RevertChange | git.revertSelectedRanges | git::Restore | Vcs.RollbackChangedLines
editor::NextProblem | editor.action.marker.next editor.action.marker.nextInFiles | editor::GoToDiagnostic | GotoNextError
editor::PreviousProblem | editor.action.marker.prev editor.action.marker.prevInFiles | editor::GoToPreviousDiagnostic | GotoPreviousError
editor::Fold | editor.fold | editor::Fold | CollapseRegion
editor::Unfold | editor.unfold | editor::UnfoldLines | ExpandRegion
editor::ToggleFold | editor.toggleFold | editor::ToggleFold |
editor::FoldRecursively | editor.foldRecursively | editor::FoldRecursive | CollapseRegionRecursively
editor::UnfoldRecursively | editor.unfoldRecursively | editor::UnfoldRecursive | ExpandRegionRecursively
editor::FoldAll | editor.foldAll | editor::FoldAll | CollapseAllRegions
editor::UnfoldAll | editor.unfoldAll | editor::UnfoldAll | ExpandAllRegions
editor::FoldLevel1 | editor.foldLevel1 | editor::FoldAtLevel_1 |
editor::FoldLevel2 | editor.foldLevel2 | editor::FoldAtLevel_2 |
editor::FoldLevel3 | editor.foldLevel3 | editor::FoldAtLevel_3 |
editor::FoldLevel4 | editor.foldLevel4 | editor::FoldAtLevel_4 |
editor::FoldLevel5 | editor.foldLevel5 | editor::FoldAtLevel_5 |
editor::FoldLevel6 | editor.foldLevel6 | editor::FoldAtLevel_6 |
editor::FoldLevel7 | editor.foldLevel7 | editor::FoldAtLevel_7 |
";

const ELSEWHERE: &str = "findinput replaceinput widget suggest notebook inlinechat chat webview browser quickinput quickopen debug list breakpoint accessib hover session merge searchview multidiff interactive extensioneditor repl comment terminalfocus markdown.editor pdf snippet parameterhints composer agent modal voice testing grid tree settings keybinding composite isweb !openfoldersupport !explorerresourcemoveabletotrash";

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Source {
    Code,
    Zed,
    JetBrains,
}

#[derive(Default, Debug, PartialEq)]
pub struct Found {
    pub add: Vec<(String, String)>,
    pub remove: Vec<(String, String)>,
    pub unknown: Vec<String>,
}

pub fn ours(source: Source, command: &str) -> Option<&'static str> {
    let column = match source {
        Source::Code => 1,
        Source::Zed => 2,
        Source::JetBrains => 3,
    };
    COMMANDS.lines().find_map(|line| {
        let mut columns = line.split('|');
        let action = columns.next()?.trim();
        columns
            .nth(column - 1)?
            .split_whitespace()
            .any(|one| one == command)
            .then_some(action)
    })
}

pub fn context(action: &str) -> &'static str {
    match action {
        "editor::Find" | "editor::Replace" | "editor::FindNext" | "editor::FindPrevious" => {
            "EditorPane"
        }
        "terminal::NewTerminal" => "Workspace",
        _ => match action.split("::").next().unwrap_or_default() {
            "editor" => "Editor",
            "terminal" => "Terminal",
            "explorer" => "Explorer",
            _ => "Workspace",
        },
    }
}

pub fn canonical(keys: &str) -> Option<String> {
    let strokes = keys.split_whitespace().map(|stroke| {
        let mut key = Keystroke::parse(stroke).ok()?;
        if key.modifiers.shift {
            const PLAIN: &str = "`1234567890-=[]\\;',./";
            const SHIFTED: &str = "~!@#$%^&*()_+{}|:\"<>?";
            if let Some(at) = PLAIN.find(&key.key) {
                key.key = SHIFTED[at..at + 1].into();
                key.modifiers.shift = false;
            } else if SHIFTED.contains(&key.key) {
                key.modifiers.shift = false;
            }
        }
        Some(key.unparse())
    });
    strokes
        .collect::<Option<Vec<_>>>()
        .filter(|all| !all.is_empty())
        .map(|all| all.join(" "))
}

pub fn is_plain(keys: &str) -> bool {
    !keys.contains(' ')
        && Keystroke::parse(keys).is_ok_and(|key| {
            let function =
                key.key.len() > 1 && key.key.starts_with('f') && key.key[1..].parse::<u8>().is_ok();
            let modifiers = Modifiers {
                shift: false,
                ..key.modifiers
            };
            !function
                && modifiers == Modifiers::default()
                && (!key.modifiers.shift
                    || [
                        "left",
                        "right",
                        "up",
                        "down",
                        "home",
                        "end",
                        "pageup",
                        "pagedown",
                        "tab",
                        "backspace",
                        "enter",
                    ]
                    .contains(&key.key.as_str()))
        })
}

fn from_code(keys: &str) -> Option<String> {
    let strokes = keys.split_whitespace().map(|stroke| {
        let (held, key) = match stroke.rfind('+') {
            Some(at) if at + 1 < stroke.len() => stroke.split_at(at + 1),
            Some(at) if at > 0 => stroke.split_at(at),
            _ => ("", stroke),
        };
        let mut out = String::new();
        for part in held.split('+').filter(|part| !part.is_empty()) {
            out.push_str(match part {
                "ctrl" => "ctrl-",
                "shift" => "shift-",
                "alt" => "alt-",
                "meta" | "cmd" | "win" => "cmd-",
                _ => return None,
            });
        }
        if key.starts_with("numpad")
            || key.starts_with('[') && key.len() > 1
            || key.starts_with("browser")
            || key.starts_with("oem")
        {
            return None;
        }
        Some(out + key)
    });
    strokes
        .collect::<Option<Vec<_>>>()
        .and_then(|all| canonical(&all.join(" ")))
}

fn from_java(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut key = None;
    for part in text.split_whitespace() {
        match part.to_lowercase().as_str() {
            "control" | "ctrl" => out.push_str("ctrl-"),
            "shift" => out.push_str("shift-"),
            "alt" => out.push_str("alt-"),
            "meta" => out.push_str("cmd-"),
            "pressed" => {}
            name => {
                key = Some(
                    match name {
                        "slash" => "/",
                        "back_slash" => "\\",
                        "open_bracket" => "[",
                        "close_bracket" => "]",
                        "period" => ".",
                        "comma" => ",",
                        "minus" => "-",
                        "equals" => "=",
                        "semicolon" => ";",
                        "quote" => "'",
                        "back_quote" => "`",
                        "back_space" => "backspace",
                        "page_up" => "pageup",
                        "page_down" => "pagedown",
                        "enter" | "escape" | "tab" | "space" | "insert" | "delete" | "home"
                        | "end" | "up" | "down" | "left" | "right" => name,
                        _ if name.len() == 1
                            || name.starts_with('f') && name[1..].parse::<u8>().is_ok() =>
                        {
                            name
                        }
                        _ => return None,
                    }
                    .to_string(),
                );
            }
        }
    }
    canonical(&(out + &key?))
}

fn read_code(text: &str) -> Option<Found> {
    let value = settings::parse(text).ok()?;
    let mut found = Found::default();
    for entry in value.as_array()? {
        let (Some(keys), Some(command)) = (entry["key"].as_str(), entry["command"].as_str()) else {
            continue;
        };
        let when = entry["when"].as_str().unwrap_or_default().to_lowercase();
        let away = when.split("||").all(|choice| {
            choice
                .split("&&")
                .map(str::trim)
                .filter(|one| {
                    !one.starts_with('!')
                        || ["!openfoldersupport", "!explorerresourcemoveabletotrash"].contains(one)
                })
                .any(|one| ELSEWHERE.split(' ').any(|word| one.contains(word)))
        });
        let (removes, name) = command
            .strip_prefix('-')
            .map_or((false, command), |name| (true, name));
        let action = ours(Source::Code, name);
        let inside = action.is_some_and(|action| action.starts_with("terminal::"))
            && when.contains("terminal");
        if away && !when.is_empty() && !inside {
            continue;
        }
        match (action, from_code(keys)) {
            (Some(action), Some(keys)) if removes => found.remove.push((action.into(), keys)),
            (Some(action), Some(keys)) => found.add.push((action.into(), keys)),
            _ if !removes && !name.is_empty() => found.unknown.push(format!("{keys}  {name}")),
            _ => {}
        }
    }
    Some(found)
}

fn read_zed(text: &str) -> Option<Found> {
    let value = settings::parse(text).ok()?;
    let mut found = Found::default();
    for block in value.as_array()? {
        let place = block["context"].as_str().unwrap_or_default();
        let known = [
            "Editor",
            "Editor && mode == full",
            "Workspace",
            "Pane",
            "ProjectPanel",
            "Terminal",
            "",
            "Global",
        ]
        .contains(&place);
        for (keys, target) in block["bindings"].as_object().into_iter().flatten() {
            let name = target.as_str().or(target[0].as_str()).unwrap_or_default();
            let args = &target[1];
            let name = if name == "tab_switcher::Toggle" && args["select_last"] == true {
                "tab_switcher::ToggleLast"
            } else {
                name
            };
            if !known || args["replace_newest"] == true || keys.starts_with("alt-g ") {
                if !known && !name.is_empty() {
                    found.unknown.push(format!("{keys}  {name}"));
                }
                continue;
            }
            if place == "Terminal"
                && ours(Source::Zed, name).is_some_and(|action| action.starts_with("editor::"))
            {
                continue;
            }
            match (ours(Source::Zed, name), canonical(keys)) {
                (Some(action), Some(keys)) => found.add.push((action.into(), keys)),
                (None, Some(keys)) if target.is_null() => found.remove.push((String::new(), keys)),
                _ => found.unknown.push(format!("{keys}  {name}")),
            }
        }
    }
    Some(found)
}

fn read_java(text: &str) -> Option<Found> {
    let action = Regex::new(r#"(?s)<action id="([^"]+)"\s*(?:/>|>(.*?)</action>)"#).ok()?;
    let shortcut = Regex::new(r"<keyboard-shortcut\s([^>]*)/?>").ok()?;
    let stroke = Regex::new(r#"(first|second)-keystroke="([^"]+)""#).ok()?;
    if !text.contains("<keymap") {
        return None;
    }
    let mut found = Found::default();
    for one in action.captures_iter(text) {
        let Some(name) = ours(Source::JetBrains, &one[1]) else {
            found.unknown.extend(
                one.get(2)
                    .filter(|body| body.as_str().contains("keyboard-shortcut"))
                    .map(|_| one[1].to_string()),
            );
            continue;
        };
        found.remove.push((name.into(), String::new()));
        for keys in shortcut.captures_iter(one.get(2).map_or("", |body| body.as_str())) {
            let strokes: Option<Vec<_>> = stroke
                .captures_iter(&keys[1])
                .map(|part| from_java(&part[2]))
                .collect();
            found.add.extend(
                strokes
                    .filter(|all| !all.is_empty())
                    .map(|all| (name.to_string(), all.join(" "))),
            );
        }
    }
    Some(found)
}

pub fn read(source: Source, text: &str) -> Option<Found> {
    match source {
        Source::Code => read_code(text),
        Source::Zed => read_zed(text),
        Source::JetBrains => read_java(text),
    }
}

pub fn read_file(path: &Path) -> Option<(Source, Found)> {
    let text = std::fs::read_to_string(path).ok()?;
    if text.contains("<keymap") {
        return Some((Source::JetBrains, read_java(&text)?));
    }
    let source = if settings::parse(&text)
        .ok()?
        .as_array()?
        .iter()
        .any(|one| one.get("bindings").is_some())
    {
        Source::Zed
    } else {
        Source::Code
    };
    Some((source, read(source, &text)?))
}

pub fn official(base: &str) -> Vec<(&'static str, &'static str)> {
    official_for(base, cfg!(target_os = "macos"))
}

pub fn official_for(base: &str, mac: bool) -> Vec<(&'static str, &'static str)> {
    let Some((_, id)) = BASES
        .iter()
        .find(|(name, id)| *name == base && !id.is_empty())
    else {
        return Vec::new();
    };
    let wanted = format!("{id} {} ", if mac { "mac" } else { "linux" });
    OFFICIAL
        .lines()
        .filter_map(|line| line.strip_prefix(&wanted)?.split_once(' '))
        .collect()
}

pub fn entries(found: &Found, base: &str) -> Vec<Value> {
    let standard = official(base);
    let mut out = Vec::new();
    for (action, keys) in &found.remove {
        let gone = standard.iter().filter(|(name, own)| {
            if action.is_empty() {
                own == keys
            } else {
                name == action && (keys.is_empty() || own == keys)
            }
        });
        for (name, keys) in gone.filter(|(name, own)| {
            !found
                .add
                .iter()
                .any(|(action, keys)| action == name && keys == own)
        }) {
            out.push(
                json!({ "action": name, "context": context(name), "default": keys, "keys": null }),
            );
        }
    }
    for (action, keys) in &found.add {
        if !standard
            .iter()
            .any(|(name, own)| name == action && own == keys)
        {
            out.push(json!({ "action": action, "context": context(action), "default": null, "keys": keys }));
        }
    }
    let mut seen = Vec::new();
    out.retain(|one| {
        !seen.contains(one) && {
            seen.push(one.clone());
            true
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_keys() {
        assert_eq!(from_code("ctrl+shift+[").as_deref(), Some("ctrl-{"));
        assert_eq!(from_code("ctrl+k ctrl+s").as_deref(), Some("ctrl-k ctrl-s"));
        assert_eq!(from_code("ctrl+-").as_deref(), Some("ctrl--"));
        assert_eq!(from_code("ctrl+numpad_add"), None);
        assert_eq!(from_java("control alt L").as_deref(), Some("ctrl-alt-l"));
        assert_eq!(from_java("shift F6").as_deref(), Some("shift-f6"));
        assert!(
            is_plain("enter")
                && is_plain("shift-left")
                && !is_plain("f2")
                && !is_plain("ctrl-a")
                && !is_plain("shift-delete")
        );
    }

    #[test]
    fn imports_files() {
        let main = if cfg!(target_os = "macos") {
            "cmd"
        } else {
            "ctrl"
        };
        let mine = |text: &str| text.replace("ctrl", main);
        let code = r#"// mine
        [ { "key": "ctrl+shift+s", "command": "-workbench.action.files.saveAs" },
          { "key": "ctrl+shift+s", "command": "workbench.action.files.saveWithoutFormatting" },
          { "key": "f1", "command": "editor.action.revealDefinition", "when": "editorHasDefinitionProvider && editorTextFocus" },
          { "key": "enter", "command": "editor.action.nextMatchFindAction", "when": "editorFocus && findInputFocussed" },
          { "key": "f9", "command": "some.extension" }, ]"#;
        let found = read(Source::Code, &mine(code)).unwrap();
        assert_eq!(
            found.add,
            [
                (
                    "workspace::SaveWithoutFormatting".into(),
                    canonical(&mine("ctrl-shift-s")).unwrap()
                ),
                ("editor::GoToDefinition".to_string(), "f1".to_string())
            ]
        );
        assert_eq!(found.unknown, ["f9  some.extension"]);
        let made = entries(&found, "VS Code");
        assert!(made.contains(&json!({ "action": "workspace::SaveAs", "context": "Workspace", "default": canonical(&mine("ctrl-shift-s")), "keys": null })), "{made:?}");

        let zed = r#"[{ "context": "Editor", "bindings": { "ctrl-j": "editor::JoinLines", "ctrl-d": null } }]"#;
        let found = read(Source::Zed, &mine(zed)).unwrap();
        assert_eq!((found.add.len(), found.remove.len()), (1, 1));
        assert!(
            entries(&found, "Zed")
                .iter()
                .any(|one| one["action"] == "editor::SelectNext" && one["keys"].is_null())
        );

        let java = r#"<keymap version="1" name="Mine" parent="$default"><action id="ReformatCode"><keyboard-shortcut first-keystroke="control alt K"/></action><action id="EditorDuplicate"/></keymap>"#;
        let made = entries(&read(Source::JetBrains, java).unwrap(), "JetBrains");
        assert_eq!(made.len(), 3, "{made:?}");
    }

    #[test]
    fn official_maps() {
        let has = |base: &str, keys: &str, action: &str| {
            assert!(
                official(base).contains(&(action, keys)),
                "{base} {keys} {action}"
            )
        };
        if cfg!(target_os = "linux") {
            has("VS Code", "ctrl-shift-i", "editor::Format");
            has("VS Code", "ctrl-p", "workspace::OpenFiles");
            has("JetBrains", "ctrl-alt-l", "editor::Format");
            has("JetBrains", "shift shift", "workspace::OpenFiles");
            has("JetBrains", "shift-f6", "editor::Rename");
            has("Zed", "alt-shift-f12", "editor::FindReferences");
        }
        let mac: Vec<_> = OFFICIAL
            .lines()
            .filter(|line| line.split(' ').nth(1) == Some("mac"))
            .collect();
        for line in [
            "vscode mac workspace::OpenFiles cmd-p",
            "vscode mac editor::Replace alt-cmd-f",
            "vscode mac workspace::ToggleFullScreen ctrl-cmd-f",
            "jetbrains mac editor::GoToDefinition cmd-b",
            "jetbrains mac workspace::OpenFiles shift shift",
            "zed mac workspace::Save cmd-s",
        ] {
            assert!(mac.contains(&line), "{line}");
        }
        assert!(
            mac.len() > 350
                && mac.iter().all(|line| !line.contains("super-")
                    && canonical(line.splitn(4, ' ').nth(3).unwrap()).is_some())
        );
        assert!(official("EditAR").is_empty());
        assert!(
            OFFICIAL
                .lines()
                .all(|line| line.splitn(4, ' ').count() == 4)
        );
    }
}
