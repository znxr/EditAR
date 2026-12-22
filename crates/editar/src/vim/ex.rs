use std::ops::Range;

use super::{
    Effect, Operator, Search, Shape, View, Vim, compile, find_all, first_text, last_line,
    split_keys,
};
use crate::editor::buffer::{Buffer, Selection};

pub const LIST: [(&str, &str, &str); 56] = [
    ("write", "w", "Save the file"),
    ("quit", "q", "Close this tab"),
    ("quit!", "q!", "Close this tab without saving"),
    ("wq", "wq", "Save and close this tab"),
    ("xit", "x", "Save and close this tab"),
    ("wall", "wa", "Save every file"),
    ("qall", "qa", "Close EditAR"),
    ("wqall", "wqa", "Save everything and close EditAR"),
    ("edit", "e", "Open a file, for example :e src/main.rs"),
    (
        "edit!",
        "e!",
        "Discard your changes and read the file again",
    ),
    ("enew", "ene", "New file"),
    ("saveas", "sav", "Save with another name"),
    ("bnext", "bn", "Next tab"),
    ("bprevious", "bp", "Previous tab"),
    ("bdelete", "bd", "Close this tab"),
    ("buffers", "ls", "Choose among the recent files"),
    ("only", "on", "Close the other tabs"),
    ("split", "sp", "Split the editor below"),
    ("vsplit", "vs", "Split the editor to the right"),
    ("tabnew", "tabnew", "New file in a tab"),
    ("tabnext", "tabn", "Next tab"),
    ("tabprevious", "tabp", "Previous tab"),
    ("tabclose", "tabc", "Close this tab"),
    ("substitute", "s", "Replace, for example :%s/old/new/g"),
    (
        "global",
        "g",
        "Run a command on the lines that match, :g/text/d",
    ),
    (
        "vglobal",
        "v",
        "Run a command on the lines that do not match",
    ),
    ("normal", "norm", "Type keys on each line, :%norm A;"),
    ("delete", "d", "Delete lines"),
    ("yank", "y", "Copy lines"),
    ("put", "pu", "Paste below"),
    ("move", "m", "Move lines, :m 10"),
    ("copy", "co", "Duplicate lines, :t ."),
    ("join", "j", "Join lines"),
    (
        "sort",
        "sor",
        "Sort lines (! reversed, u unique, n by number)",
    ),
    ("nohlsearch", "noh", "Turn off the search highlight"),
    ("registers", "reg", "See what is in each register"),
    ("marks", "marks", "See your marks"),
    ("set", "se", "Change an option, :set relativenumber"),
    ("format", "format", "Format the file"),
    ("terminal", "te", "Open a terminal"),
    ("grep", "gr", "Search in the project"),
    ("Explore", "Ex", "Show the explorer"),
    ("Git", "G", "Show source control"),
    ("make", "mak", "See the problems"),
    ("copen", "cope", "See the problems"),
    ("cnext", "cn", "Next problem"),
    ("cprevious", "cp", "Previous problem"),
    ("diffthis", "diffthis", "Compare with the last commit"),
    ("colorscheme", "colo", "Choose a theme"),
    ("undo", "u", "Undo"),
    ("redo", "red", "Redo"),
    ("retab", "ret", "Turn tabs into spaces"),
    ("version", "ve", "About EditAR"),
    ("help", "h", "See every Vim key EditAR knows"),
    ("stop", "st", "Turn Vim mode off"),
    ("startinsert", "star", "Start typing"),
];

#[derive(Clone, PartialEq, Debug)]
pub enum Order {
    Act(&'static str),
    Open(String),
    Set(String),
    Grep(String),
    Registers,
    Marks,
    Help,
    Normal(Range<usize>, Vec<String>),
    Lines(Vec<usize>, String),
    Palette(String),
}

fn full(name: &str) -> Option<&'static str> {
    LIST.iter()
        .find(|(long, short, _)| *long == name || *short == name)
        .or_else(|| {
            LIST.iter()
                .find(|(long, short, _)| name.len() >= short.len() && long.starts_with(name))
        })
        .map(|(long, ..)| *long)
        .or(match name {
            "t" => Some("copy"),
            "files" => Some("buffers"),
            "exit" => Some("xit"),
            "tabedit" | "tabe" => Some("edit"),
            "update" | "up" => Some("write"),
            "close" | "clo" => Some("quit"),
            "noh" => Some("nohlsearch"),
            "Format" | "fmt" => Some("format"),
            "term" => Some("terminal"),
            "bprev" | "bN" => Some("bprevious"),
            _ => None,
        })
}

pub fn suggest(text: &str) -> Vec<(&'static str, &'static str)> {
    let name = text.trim_start_matches(|c: char| !c.is_alphabetic());
    if name.contains(' ') || name.contains('/') {
        return Vec::new();
    }
    let mut found: Vec<_> = LIST
        .iter()
        .filter(|(long, short, _)| {
            !name.is_empty()
                && (long.to_lowercase().starts_with(&name.to_lowercase())
                    || short.starts_with(name))
        })
        .map(|(long, short, about)| (*short == name, *long, *about))
        .collect();
    found.sort_by_key(|(exact, ..)| !exact);
    found
        .into_iter()
        .map(|(_, long, about)| (long, about))
        .take(8)
        .collect()
}

fn spot<'a>(
    vim: &Vim,
    view: &View,
    text: &'a str,
    here: usize,
) -> Result<Option<(usize, &'a str)>, String> {
    let buffer = &*view.buffer;
    let last = last_line(buffer);
    let mut rest = text.trim_start();
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let mut found = None;
    if digits > 0 {
        found = Some(
            rest[..digits]
                .parse::<usize>()
                .unwrap_or(usize::MAX)
                .saturating_sub(1),
        );
        rest = &rest[digits..];
    } else if let Some(after) = rest.strip_prefix('.') {
        (found, rest) = (Some(here), after);
    } else if let Some(after) = rest.strip_prefix('$') {
        (found, rest) = (Some(last), after);
    } else if let Some(after) = rest.strip_prefix('\'') {
        let mark = after.chars().next().ok_or("A mark is missing after '")?;
        let line = match mark {
            '<' | '>' => {
                let lines = vim
                    .previous
                    .as_ref()
                    .map(|(_, spots)| spots.iter().map(|spot| spot.0).collect::<Vec<_>>())
                    .unwrap_or_default();
                if mark == '<' {
                    lines.into_iter().min()
                } else {
                    lines.into_iter().max()
                }
            }
            mark => buffer.marked(mark).map(|at| buffer.line_of(at)),
        };
        (found, rest) = (
            Some(line.ok_or(format!("Mark {mark} is not set"))?),
            &after[mark.len_utf8()..],
        );
    } else if rest.starts_with(['/', '?']) {
        let forward = rest.starts_with('/');
        let body = &rest[1..];
        let end = body.find(&rest[..1]).unwrap_or(body.len());
        let pattern = compile(&body[..end], view.smartcase)?;
        let lines: Vec<usize> = find_all(buffer, &pattern, usize::MAX)
            .into_iter()
            .map(|range| buffer.line_of(range.start))
            .collect();
        let line = if forward {
            lines.iter().find(|line| **line > here).or(lines.first())
        } else {
            lines
                .iter()
                .rev()
                .find(|line| **line < here)
                .or(lines.last())
        };
        (found, rest) = (
            Some(*line.ok_or(format!("Not found: {}", &body[..end]))?),
            body.get(end + 1..).unwrap_or(""),
        );
    }
    while rest.starts_with(['+', '-']) {
        let digits = rest[1..].len()
            - rest[1..]
                .trim_start_matches(|c: char| c.is_ascii_digit())
                .len();
        let by = rest[1..1 + digits].parse::<usize>().unwrap_or(1);
        let from = found.unwrap_or(here);
        found = Some(if rest.starts_with('+') {
            from + by
        } else {
            from.saturating_sub(by)
        });
        rest = &rest[1 + digits..];
    }
    Ok(found.map(|line| (line.min(last), rest)))
}

fn split_pattern(text: &str) -> Option<(String, String, String)> {
    let mark = text
        .chars()
        .next()
        .filter(|c| !c.is_alphanumeric() && !c.is_whitespace() && *c != '"' && *c != '|')?;
    let mut parts = vec![String::new()];
    let mut chars = text[mark.len_utf8()..].chars();
    while let Some(c) = chars.next() {
        let count = parts.len();
        let last = parts.last_mut()?;
        match c {
            '\\' => match chars.next() {
                Some(next) if next == mark => last.push(mark),
                next => {
                    last.push('\\');
                    last.extend(next);
                }
            },
            c if c == mark && count < 3 => parts.push(String::new()),
            c => last.push(c),
        }
    }
    parts.resize(3, String::new());
    let mut parts = parts.into_iter();
    Some((parts.next()?, parts.next()?, parts.next()?))
}

fn expand(with: &str, found: &regex::Captures) -> String {
    let mut out = String::new();
    let mut chars = with.chars();
    let (mut once, mut all): (Option<bool>, Option<bool>) = (None, None);
    let mut push = |text: &str, once: &mut Option<bool>, all: &Option<bool>| {
        for c in text.chars() {
            match once.take().or(*all) {
                Some(true) => out.extend(c.to_uppercase()),
                Some(false) => out.extend(c.to_lowercase()),
                None => out.push(c),
            }
        }
    };
    while let Some(c) = chars.next() {
        match c {
            '&' => push(&found[0], &mut once, &all),
            '\\' => match chars.next() {
                Some(digit) if digit.is_ascii_digit() => push(
                    found
                        .get(digit as usize - '0' as usize)
                        .map_or("", |group| group.as_str()),
                    &mut once,
                    &all,
                ),
                Some('r' | 'n') => push("\n", &mut once, &all),
                Some('t') => push("\t", &mut once, &all),
                Some('u') => once = Some(true),
                Some('l') => once = Some(false),
                Some('U') => all = Some(true),
                Some('L') => all = Some(false),
                Some('E' | 'e') => all = None,
                Some(c) => push(&c.to_string(), &mut once, &all),
                None => push("\\", &mut once, &all),
            },
            c => push(&c.to_string(), &mut once, &all),
        }
    }
    out
}

pub fn preview(vim: &Vim, view: &View, text: &str) -> Option<(Vec<Range<usize>>, String)> {
    let here = view.buffer.line_of(view.buffer.selections.last()?.head);
    let (lines, rest) = range(vim, view, text, here).ok()?;
    let body = rest
        .trim_start()
        .strip_prefix("substitute")
        .or(rest.trim_start().strip_prefix('s'))?;
    let (from, with, flags) = split_pattern(body)?;
    if from.is_empty() {
        return None;
    }
    let pattern = compile(&from, view.smartcase).ok()?;
    let lines = lines.unwrap_or(here..here + 1);
    let area = view.buffer.line_start(lines.start)..view.buffer.line_end(lines.end - 1);
    let mut seen = usize::MAX;
    let found = find_all(view.buffer, &pattern, 20_000)
        .into_iter()
        .filter(|range| range.start >= area.start && range.end <= area.end && !range.is_empty())
        .filter(|range| {
            let line = view.buffer.line_of(range.start);
            let first = line != seen;
            seen = line;
            first || flags.contains('g')
        });
    Some((found.collect(), with))
}

type Lines = Option<Range<usize>>;

fn range<'a>(
    vim: &Vim,
    view: &View,
    text: &'a str,
    here: usize,
) -> Result<(Lines, &'a str), String> {
    let text = text.trim_start().trim_start_matches(':').trim_start();
    let last = last_line(view.buffer);
    if let Some(rest) = text.strip_prefix('%') {
        return Ok((Some(0..last + 1), rest));
    }
    let Some((first, rest)) = spot(vim, view, text, here)? else {
        return Ok(match text.strip_prefix(',') {
            Some(rest) => {
                let (end, rest) = spot(vim, view, rest, here)?.unwrap_or((here, rest));
                (Some(here.min(end)..here.max(end) + 1), rest)
            }
            None => (None, text),
        });
    };
    let rest = rest.trim_start();
    if !rest.starts_with([',', ';']) {
        return Ok((Some(first..first + 1), rest));
    }
    let from = if rest.starts_with(';') { first } else { here };
    let (end, rest) = spot(vim, view, &rest[1..], from)?.unwrap_or((here, &rest[1..]));
    Ok((Some(first.min(end)..first.max(end) + 1), rest))
}

pub fn run(
    vim: &mut Vim,
    view: &mut View,
    text: &str,
) -> Result<(Vec<Effect>, Vec<Order>), String> {
    let from = view.buffer.history();
    let version = view.buffer.version;
    let done = execute(vim, view, text, 0);
    if view.buffer.version != version {
        view.buffer.group(from, None);
    }
    done
}

fn execute(
    vim: &mut Vim,
    view: &mut View,
    text: &str,
    depth: usize,
) -> Result<(Vec<Effect>, Vec<Order>), String> {
    let mut out = Vec::new();
    let mut orders = Vec::new();
    let here = view.buffer.line_of(
        view.buffer
            .selections
            .last()
            .map_or(0, |selection| selection.head),
    );
    let (lines, rest) = range(vim, view, text, here)?;
    let rest = rest.trim();
    let last = last_line(view.buffer);
    if rest.is_empty() {
        if let Some(lines) = lines {
            let head = view.buffer.selections[0].head;
            view.buffer.mark('\'', head);
            out.push(Effect::Jumped);
            let at = first_text(view.buffer, (lines.end - 1).min(last));
            vim.carets(view, [at]);
        }
        return Ok((out, orders));
    }
    let size = rest
        .find(|c: char| !c.is_alphabetic())
        .unwrap_or(rest.len());
    let mut word = &rest[..size];
    let mut args = &rest[size..];
    if size == 0 {
        let mark = rest.chars().next().unwrap_or(' ');
        let count = rest.chars().take_while(|c| *c == mark).count();
        match mark {
            '>' | '<' => {
                let lines = lines.unwrap_or(here..here + 1);
                let area = super::Area {
                    range: view.buffer.line_start(lines.start)..view.buffer.line_end(lines.end - 1),
                    lines: true,
                };
                vim.operate(
                    if mark == '>' {
                        Operator::Right
                    } else {
                        Operator::Left
                    },
                    vec![area],
                    Shape::Chars,
                    None,
                    count,
                    None,
                    &[],
                    Vec::new(),
                    view,
                    &mut out,
                );
                return Ok((out, orders));
            }
            '&' => (word, args) = ("s", ""),
            '=' => {
                out.push(Effect::Say(
                    (lines.map_or(last + 1, |lines| lines.end)).to_string(),
                    false,
                ));
                return Ok((out, orders));
            }
            '@' => return Ok((vec![], vec![])),
            '!' => {
                return Err("EditAR does not run shell commands from here. Use :terminal".into());
            }
            _ => return Err(format!("Not a command: {rest}")),
        }
    }
    if word.len() > 1
        && word.starts_with('s')
        && args.starts_with(|c: char| !c.is_alphanumeric())
        && full(word).is_none()
        && word.chars().skip(1).all(|c| "giIce&".contains(c))
    {
        args = &rest[1..];
        word = "s";
    }
    if word.starts_with(['d', 'y', 'm', 't']) && word.len() == 2 && full(word).is_none() {
        (word, args) = rest.split_at(1);
    }
    let bang = args.starts_with('!');
    let args = args.trim_start_matches('!');
    let args = if ["normal"].contains(&full(word).unwrap_or_default()) {
        args.strip_prefix(' ').unwrap_or(args)
    } else {
        args.trim()
    };
    let Some(name) = full(word) else {
        return Err(format!(
            "Not a command: {word}. Press Tab to see what is available, or :help"
        ));
    };
    let edits = [
        "substitute",
        "global",
        "vglobal",
        "normal",
        "delete",
        "put",
        "move",
        "copy",
        "join",
        "sort",
        "retab",
    ]
    .contains(&name);
    if edits && view.readonly {
        return Err("This file is read only".into());
    }
    let own = lines.clone().unwrap_or(here..here + 1);
    let whole = |buffer: &Buffer, lines: &Range<usize>| {
        buffer.line_start(lines.start)..if lines.end < buffer.line_count() {
            buffer.line_start(lines.end)
        } else {
            buffer.len()
        }
    };
    let act = |name: &'static str| Ok((Vec::new(), vec![Order::Act(name)]));
    match name {
        "write" if !args.is_empty() => return act("workspace::SaveAs"),
        "write" => return act("workspace::Save"),
        "quit!" => return act("vim::CloseWithoutSaving"),
        "quit" | "bdelete" | "tabclose" => {
            return act(if bang {
                "vim::CloseWithoutSaving"
            } else {
                "workspace::CloseTab"
            });
        }
        "wq" | "xit" => return act("vim::SaveAndClose"),
        "wall" => return act("workspace::SaveAll"),
        "qall" => return act("workspace::Quit"),
        "wqall" => orders.extend([
            Order::Act("workspace::SaveAll"),
            Order::Act("workspace::Quit"),
        ]),
        "edit" | "edit!" if args.is_empty() => {
            return act(if bang || name == "edit!" {
                "vim::Reload"
            } else {
                "workspace::OpenFiles"
            });
        }
        "edit" | "edit!" => orders.push(Order::Open(args.into())),
        "enew" | "tabnew" if args.is_empty() => return act("workspace::NewFile"),
        "tabnew" => orders.push(Order::Open(args.into())),
        "saveas" => return act("workspace::SaveAs"),
        "bnext" | "tabnext" => return act("workspace::NextTab"),
        "bprevious" | "tabprevious" => return act("workspace::PreviousTab"),
        "buffers" => return act("workspace::OpenRecentFile"),
        "only" => return act("workspace::CloseOthers"),
        "split" => return act("workspace::SplitEditorDown"),
        "vsplit" => return act("workspace::SplitEditorRight"),
        "format" => return act("editor::Format"),
        "terminal" => return act("workspace::ToggleTerminal"),
        "Explore" => return act("workspace::ShowExplorer"),
        "Git" => return act("workspace::ShowGit"),
        "make" | "copen" => return act("workspace::ShowProblems"),
        "cnext" => return act("editor::NextProblem"),
        "cprevious" => return act("editor::PreviousProblem"),
        "diffthis" => return act("workspace::DiffWithHead"),
        "colorscheme" => return act("workspace::SelectTheme"),
        "version" => orders.push(Order::Palette("about".into())),
        "help" => orders.push(Order::Help),
        "stop" => return act("workspace::ToggleVim"),
        "undo" => out.extend(vim.press("u", view)),
        "redo" => out.extend(vim.press("<C-r>", view)),
        "startinsert" => out.extend(vim.press(if bang { "A" } else { "i" }, view)),
        "registers" => orders.push(Order::Registers),
        "marks" => orders.push(Order::Marks),
        "grep" => orders.push(Order::Grep(args.into())),
        "set" => orders.push(Order::Set(args.into())),
        "nohlsearch" => view.shared.highlight = false,
        "delete" | "yank" => {
            let mut words = args.split_whitespace();
            let first = words.next().unwrap_or_default();
            let register = first.chars().next().filter(|c| !c.is_ascii_digit());
            let count = args
                .split_whitespace()
                .find_map(|word| word.parse::<usize>().ok());
            let own = count.map_or(own.clone(), |count| {
                own.end - 1..(own.end - 1 + count).min(last + 1)
            });
            let area = super::Area {
                range: view.buffer.line_start(own.start)..view.buffer.line_end(own.end - 1),
                lines: true,
            };
            let head = [view.buffer.selections[0].head];
            vim.operate(
                if name == "delete" {
                    Operator::Delete
                } else {
                    Operator::Yank
                },
                vec![area],
                Shape::Chars,
                register,
                1,
                None,
                &head,
                Vec::new(),
                view,
                &mut out,
            );
        }
        "put" => {
            let at = view.buffer.line_start(own.end - 1);
            vim.carets(view, [at]);
            let register = args.chars().next();
            if let Some(mut found) = vim.read(register, view) {
                let mut text = found.text();
                if !text.ends_with('\n') {
                    text.push('\n');
                }
                found = super::Register {
                    parts: vec![text],
                    shape: Shape::Lines,
                };
                let old = view.shared.registers.insert('\u{1}', found);
                vim.put(Some('\u{1}'), 1, if bang { "P" } else { "p" }, view);
                view.shared.registers.remove(&'\u{1}');
                let _ = old;
            }
        }
        "move" | "copy" => {
            let to = if args == "0" {
                None
            } else {
                Some(
                    spot(vim, view, args, here)?
                        .ok_or("Say where, for example :m 10")?
                        .0,
                )
            };
            let buffer = &mut *view.buffer;
            let text: String = own.clone().map(|line| buffer.line(line) + "\n").collect();
            let inside = to.is_some_and(|to| own.start <= to && to < own.end);
            if name == "move" && inside {
                return if to == Some(own.end - 1) {
                    Ok((out, orders))
                } else {
                    Err("Lines cannot be moved into themselves".into())
                };
            }
            let (at, inserted) = match to {
                None => (0, text.clone()),
                Some(to) => (
                    buffer.line_end(to),
                    format!("\n{}", text.strip_suffix('\n').unwrap_or(&text)),
                ),
            };
            let count = own.len();
            let mut edits = vec![(at..at, inserted)];
            let landed = to.map_or(count - 1, |to| to + count);
            let landed = if name == "move" {
                let gone = if own.end <= last {
                    whole(buffer, &own)
                } else {
                    buffer.line_start(own.start).saturating_sub(1)..buffer.line_end(own.end - 1)
                };
                edits.push((gone, String::new()));
                if to.is_some_and(|to| to >= own.end) {
                    landed - count
                } else {
                    landed
                }
            } else {
                landed
            };
            buffer.edit(edits, None, false);
            let at = first_text(buffer, landed.min(last_line(buffer)));
            vim.carets(view, [at]);
        }
        "join" => {
            let count = if own.len() > 1 { own.len() - 1 } else { 1 };
            vim.join(vec![(own.start, count)], !bang, view);
        }
        "sort" => {
            let lines = lines.unwrap_or(0..last + 1);
            let buffer = &mut *view.buffer;
            let mut all: Vec<String> = lines.clone().map(|line| buffer.line(line)).collect();
            let digits = |text: &str| {
                text.split(|c: char| !c.is_ascii_digit())
                    .find(|part| !part.is_empty())
                    .and_then(|part| part.parse::<u64>().ok())
            };
            if args.contains('n') {
                all.sort_by_key(|text| digits(text).map_or((0, 0), |value| (1, value)));
            } else if args.contains('i') {
                all.sort_by_key(|text| text.to_lowercase());
            } else {
                all.sort();
            }
            if bang {
                all.reverse();
            }
            if args.contains('u') {
                all.dedup();
            }
            let area = buffer.line_start(lines.start)..buffer.line_end(lines.end - 1);
            buffer.edit(vec![(area, all.join("\n"))], None, false);
            let at = first_text(buffer, lines.start);
            vim.carets(view, [at]);
        }
        "retab" => {
            let buffer = &mut *view.buffer;
            let lines = lines.unwrap_or(0..last + 1);
            let wide = " ".repeat(if buffer.indent.starts_with('\t') {
                4
            } else {
                buffer.indent.len()
            });
            let edits = lines
                .filter(|line| buffer.line(*line).contains('\t'))
                .map(|line| {
                    (
                        buffer.line_start(line)..buffer.line_end(line),
                        buffer.line(line).replace('\t', &wide),
                    )
                })
                .collect();
            buffer.edit(edits, None, false);
        }
        "normal" => orders.push(Order::Normal(
            lines.unwrap_or(here..here + 1),
            split_keys(args),
        )),
        "global" | "vglobal" => {
            let (from, command, extra) =
                split_pattern(args).ok_or("It needs a pattern, for example :g/text/d")?;
            let command = if extra.is_empty() {
                command
            } else {
                format!("{command}{}{extra}", args.chars().next().unwrap_or('/'))
            };
            let invert = name == "vglobal" || bang;
            let source = if from.is_empty() {
                view.shared
                    .search
                    .as_ref()
                    .map(|search| search.source.clone())
                    .unwrap_or_default()
            } else {
                from
            };
            let pattern = compile(&source, view.smartcase)?;
            view.shared.search = Some(Search {
                source,
                forward: true,
                offset: String::new(),
            });
            let lines = lines.unwrap_or(0..last + 1);
            let wanted: Vec<usize> = lines
                .filter(|line| pattern.is_match(&view.buffer.line(*line)) != invert)
                .collect();
            if wanted.is_empty() {
                return Err("No line matches".into());
            }
            if depth > 0 {
                return Err(":global cannot run inside another one".into());
            }
            let body = command.trim();
            if body.starts_with("norm") {
                return Ok((out, vec![Order::Lines(wanted, body.to_string())]));
            }
            let command = if body.is_empty() { "print" } else { body };
            if command.starts_with('p') && !command.starts_with("pu") {
                out.push(Effect::Say(format!("{} lines match", wanted.len()), false));
                return Ok((out, orders));
            }
            let ids: Vec<usize> = wanted
                .iter()
                .map(|line| view.buffer.line_start(*line))
                .collect();
            let kept = std::mem::take(&mut view.buffer.tracked);
            view.buffer.tracked = ids.into_iter().map(Some).collect();
            let mut failed = None;
            for ix in 0..wanted.len() {
                let Some(at) = view.buffer.tracked[ix] else {
                    continue;
                };
                vim.carets(view, [at]);
                match execute(vim, view, command, depth + 1) {
                    Ok((_, more)) => orders.extend(more),
                    Err(error) if failed.is_none() => failed = Some(error),
                    Err(_) => {}
                }
            }
            view.buffer.tracked = kept;
            if let Some(error) = failed.filter(|_| !command.starts_with('s')) {
                return Err(error);
            }
        }
        "substitute" => {
            let (from, with, flags) = match split_pattern(args) {
                Some(parts) => parts,
                None => {
                    let (from, with, _) = view
                        .shared
                        .substitution
                        .clone()
                        .ok_or("Nothing was replaced yet")?;
                    (from, with, args.to_string())
                }
            };
            let keeps = flags.starts_with('&');
            let known = view.shared.substitution.clone();
            let source = if from.is_empty() {
                view.shared
                    .search
                    .as_ref()
                    .map(|search| search.source.clone())
                    .ok_or("Nothing searched yet")?
            } else {
                from
            };
            let with = if with == "~" {
                known
                    .as_ref()
                    .map(|known| known.1.clone())
                    .unwrap_or_default()
            } else {
                with
            };
            let flags = if keeps {
                known.map(|known| known.2).unwrap_or_default() + &flags[1..]
            } else {
                flags
            };
            let source_cased = if flags.contains('I') {
                format!("\\C{source}")
            } else if flags.contains('i') {
                format!("\\c{source}")
            } else {
                source.clone()
            };
            let pattern = compile(&source_cased, view.smartcase)?;
            let count = flags
                .trim_start_matches(|c: char| !c.is_ascii_digit())
                .trim()
                .parse::<usize>()
                .ok();
            let own = count.map_or(own.clone(), |count| {
                own.end - 1..(own.end - 1 + count).min(last + 1)
            });
            let buffer = &mut *view.buffer;
            let mut edits = Vec::new();
            let mut total = 0;
            let mut final_line = own.start;
            let area = buffer.line_start(own.start)..buffer.line_end(own.end - 1);
            let text = buffer.rope.to_string();
            let mut seen = usize::MAX;
            for found in pattern.captures_iter(&text) {
                let Some(whole) = found.get(0) else {
                    continue;
                };
                if whole.start() < area.start
                    || whole.start() > area.end
                    || whole.start() == area.end
                        && whole.is_empty()
                        && area.end > area.start
                        && !source.contains('$')
                {
                    continue;
                }
                let line = buffer.line_of(whole.start());
                if line == seen && !flags.contains('g') {
                    continue;
                }
                seen = line;
                total += 1;
                final_line = line;
                edits.push((whole.range(), expand(&with, &found)));
            }
            view.shared.search = Some(Search {
                source: source.clone(),
                forward: true,
                offset: String::new(),
            });
            if total == 0 {
                view.shared.substitution = Some((source.clone(), with, flags.clone()));
                return if flags.contains('e') {
                    Ok((out, orders))
                } else {
                    Err(format!("Not found: {source}"))
                };
            }
            view.shared.substitution = Some((source, with, flags.clone()));
            if flags.contains('n') {
                out.push(Effect::Say(format!("{total} matches"), false));
                return Ok((out, orders));
            }
            let grown: usize = edits
                .iter()
                .map(|(range, text)| {
                    text.matches('\n').count() as isize
                        - buffer
                            .slice(range.clone())
                            .chars()
                            .filter(|c| *c == '\n')
                            .count() as isize
                })
                .sum::<isize>()
                .max(0) as usize;
            let rows = edits
                .iter()
                .map(|(range, _)| buffer.line_of(range.start))
                .collect::<std::collections::BTreeSet<_>>()
                .len();
            buffer.edit(edits, Some(vec![Selection::caret(0)]), false);
            let at = buffer.line_start((final_line + grown).min(last_line(buffer)));
            view.shared.highlight = false;
            if total > 2 && depth == 0 {
                out.push(Effect::Say(
                    format!("{total} replaced on {rows} lines"),
                    false,
                ));
            }
            vim.carets(view, [at]);
        }
        _ => return Err(format!("Not a command: {word}")),
    }
    Ok((out, orders))
}
