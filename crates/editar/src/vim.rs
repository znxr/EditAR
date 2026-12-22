use std::{collections::HashMap, ops::Range, path::PathBuf};

use regex::{Regex, RegexBuilder};
use tree_sitter::Node;

use crate::editor::buffer::{Buffer, Selection, is_word};

pub mod ex;
pub mod import;
#[cfg(test)]
mod tests;
pub mod view;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Mode {
    #[default]
    Normal,
    Insert,
    Replace,
    Visual,
    Lines,
    Block,
}

impl Mode {
    pub fn is_visual(self) -> bool {
        matches!(self, Mode::Visual | Mode::Lines | Mode::Block)
    }

    pub fn is_insert(self) -> bool {
        matches!(self, Mode::Insert | Mode::Replace)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Shape {
    #[default]
    Chars,
    Lines,
    Block,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Register {
    pub parts: Vec<String>,
    pub shape: Shape,
}

impl Register {
    pub fn text(&self) -> String {
        self.parts
            .join(if self.shape == Shape::Lines { "" } else { "\n" })
    }
}

#[derive(Clone, Debug, Default)]
pub struct Repeat {
    keys: Vec<String>,
    typed: Option<String>,
    extent: Option<(Mode, usize, usize)>,
}

#[derive(Clone, Debug)]
pub struct Search {
    pub source: String,
    pub forward: bool,
    pub offset: String,
}

#[derive(Default)]
pub struct Shared {
    pub registers: HashMap<char, Register>,
    pub marks: HashMap<char, (PathBuf, usize, usize)>,
    pub macros: HashMap<char, Vec<String>>,
    pub search: Option<Search>,
    pub highlight: bool,
    pub substitution: Option<(String, String, String)>,
    pub history: Vec<String>,
    last: Option<Repeat>,
    find: Option<(char, char)>,
    last_macro: Option<char>,
    last_insert: String,
    pub last_typed: String,
    pub last_command: String,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Effect {
    Clip(String, bool),
    Act(&'static str),
    Scroll(Scroll),
    Line(char, String),
    Comment(Range<usize>),
    Say(String, bool),
    Flash(Vec<Range<usize>>),
    Replay(Vec<String>),
    Jumped,
    Record(Option<char>),
    GlobalMark(char),
    Link(String),
    File(String),
    Order(ex::Order),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Scroll {
    Top,
    Center,
    Bottom,
    Lines(isize),
    Pages(isize),
}

pub struct View<'a> {
    pub buffer: &'a mut Buffer,
    pub shared: &'a mut Shared,
    pub shown: Range<usize>,
    pub page: usize,
    pub hunks: &'a [Range<usize>],
    pub clip: Option<String>,
    pub clipboard: Clipboard,
    pub readonly: bool,
    pub smartcase: bool,
    pub path: Option<PathBuf>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Clipboard {
    Yank,
    Always,
    Never,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Span {
    pub anchor: usize,
    pub head: usize,
}

#[derive(Default)]
pub struct Vim {
    pub mode: Mode,
    pub keys: Vec<String>,
    pub spans: Vec<Span>,
    shown: Vec<Selection>,
    goal: Option<usize>,
    to_end: bool,
    session: Option<Session>,
    waiting: Option<(Vec<String>, usize, Option<char>, Operator)>,
    previous: Option<(Mode, Vec<(usize, usize)>)>,
    once: bool,
    pub recording: Option<(char, usize)>,
    pub flash: Option<(Vec<Range<usize>>, std::time::Instant)>,
    repeating: bool,
    origin: Vec<Selection>,
    failed: bool,
    numbered: bool,
    pub marks: Vec<(char, usize)>,
}

struct Session {
    from: usize,
    count: usize,
    keys: Vec<String>,
    extent: Option<(Mode, usize, usize)>,
    opened: bool,
    indented: bool,
    block: bool,
    replaced: Vec<(usize, Option<char>)>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Operator {
    Delete,
    Change,
    Yank,
    Right,
    Left,
    Indent,
    Lower,
    Upper,
    Swap,
    Comment,
    Wrap,
    Surround,
}

const TAB: usize = 4;

const OPERATORS: [(&str, Operator); 13] = [
    ("d", Operator::Delete),
    ("c", Operator::Change),
    ("y", Operator::Yank),
    (">", Operator::Right),
    ("<", Operator::Left),
    ("=", Operator::Indent),
    ("gu", Operator::Lower),
    ("gU", Operator::Upper),
    ("g~", Operator::Swap),
    ("gc", Operator::Comment),
    ("gq", Operator::Wrap),
    ("gw", Operator::Wrap),
    ("ys", Operator::Surround),
];

const MOTIONS: &[&str] = &[
    "h",
    "l",
    "j",
    "k",
    "0",
    "^",
    "$",
    "g_",
    "g0",
    "g^",
    "g$",
    "gj",
    "gk",
    "gm",
    "gM",
    "w",
    "b",
    "e",
    "ge",
    "W",
    "B",
    "E",
    "gE",
    "gg",
    "G",
    "%",
    "{",
    "}",
    "(",
    ")",
    "+",
    "-",
    "_",
    "|",
    "H",
    "M",
    "L",
    "n",
    "N",
    "*",
    "#",
    "g*",
    "g#",
    ";",
    ",",
    "[[",
    "]]",
    "[]",
    "][",
    "[(",
    "])",
    "[{",
    "]}",
    "[c",
    "]c",
    "[m",
    "]m",
    "gn",
    "gN",
    "go",
    "<Left>",
    "<Right>",
    "<Up>",
    "<Down>",
    "<Home>",
    "<End>",
    "<Space>",
    "<BS>",
    "<CR>",
    "<C-h>",
    "<C-j>",
    "<C-n>",
    "<C-p>",
    "<C-m>",
    "<C-Left>",
    "<C-Right>",
    "<C-Home>",
    "<C-End>",
    "<S-Left>",
    "<S-Right>",
];

const WITH_CHAR: [&str; 8] = ["f", "F", "t", "T", "'", "`", "g'", "g`"];

const COMMANDS: &[&str] = &[
    "x",
    "X",
    "D",
    "C",
    "Y",
    "S",
    "s",
    "i",
    "I",
    "a",
    "A",
    "gi",
    "gI",
    "o",
    "O",
    "p",
    "P",
    "gp",
    "gP",
    "]p",
    "[p",
    "]P",
    "[P",
    "J",
    "gJ",
    "~",
    "u",
    "U",
    "<C-r>",
    ".",
    "v",
    "V",
    "<C-v>",
    "<C-q>",
    "gv",
    "R",
    "&",
    "g&",
    "<C-a>",
    "<C-x>",
    "zz",
    "zt",
    "zb",
    "z.",
    "z<CR>",
    "z-",
    "zo",
    "zc",
    "za",
    "zO",
    "zC",
    "zA",
    "zR",
    "zM",
    "zv",
    "zj",
    "zk",
    "<C-e>",
    "<C-y>",
    "<C-d>",
    "<C-u>",
    "<C-f>",
    "<C-b>",
    "<PageDown>",
    "<PageUp>",
    "gd",
    "gD",
    "gy",
    "gI",
    "grr",
    "grn",
    "gra",
    "gri",
    "grt",
    "gA",
    "gh",
    "K",
    "g.",
    "cd",
    "gx",
    "gf",
    "gF",
    "gO",
    "gs",
    "gt",
    "gT",
    "<C-^>",
    "<C-6>",
    "<C-o>",
    "<C-i>",
    "<Tab>",
    "<C-]>",
    "<C-t>",
    "ZZ",
    "ZQ",
    "ga",
    "g8",
    "<C-g>",
    "g<C-g>",
    ":",
    "/",
    "?",
    "<Esc>",
    "<C-c>",
    "<C-[>",
    "<C-l>",
    "[d",
    "]d",
    "[e",
    "]e",
    "[b",
    "]b",
    "[t",
    "]t",
    "[<Space>",
    "]<Space>",
    "gb",
    "gl",
    "gL",
    "<Del>",
    "q:",
    "q/",
    "g-",
    "g+",
    "<Insert>",
    "gcc",
    "gz",
];

const VISUAL: &[&str] = &[
    "d",
    "x",
    "c",
    "s",
    "y",
    "r",
    "p",
    "P",
    "o",
    "O",
    "u",
    "U",
    "~",
    "J",
    "gJ",
    ">",
    "<",
    "=",
    "gu",
    "gU",
    "g~",
    "gc",
    "gq",
    "gw",
    "v",
    "V",
    "<C-v>",
    "<C-q>",
    "I",
    "A",
    "X",
    "D",
    "C",
    "R",
    "Y",
    ":",
    "/",
    "?",
    "gv",
    "<Esc>",
    "<C-c>",
    "<C-[>",
    "<C-a>",
    "<C-x>",
    "g<C-a>",
    "g<C-x>",
    "zz",
    "zt",
    "zb",
    "zo",
    "zc",
    "za",
    "zR",
    "zM",
    "zf",
    "<C-e>",
    "<C-y>",
    "<C-d>",
    "<C-u>",
    "<C-f>",
    "<C-b>",
    "<PageDown>",
    "<PageUp>",
    "gb",
    "g.",
    "gra",
    "gx",
    "gd",
    "K",
    "<Del>",
    "<BS>",
    "ga",
    "g<C-g>",
    "an",
    "in",
    "gt",
    "gT",
    "gl",
    "gL",
    "S",
    "gS",
];

const OBJECTS: &str = "wWspb()B{}[]<>t\"'`afciegq,";

#[derive(Debug, PartialEq)]
enum Parsed {
    More,
    Nothing,
    Motion {
        count: Option<usize>,
        name: String,
        arg: Option<char>,
    },
    Operate {
        count: Option<usize>,
        register: Option<char>,
        operator: Operator,
        target: Target,
        wrap: Option<String>,
    },
    Command {
        count: Option<usize>,
        register: Option<char>,
        name: String,
        arg: Option<String>,
    },
    Object {
        count: usize,
        around: bool,
        object: char,
    },
}

#[derive(Debug, PartialEq, Clone)]
enum Target {
    Lines,
    Motion(String, Option<char>, Option<Shape>),
    Object(bool, char),
    Search(bool),
}

fn single(key: &str) -> Option<char> {
    let mut chars = key.chars();
    match key {
        "<Space>" => Some(' '),
        "<CR>" => Some('\n'),
        "<Tab>" => Some('\t'),
        "<lt>" => Some('<'),
        _ => chars.next().filter(|_| chars.next().is_none()),
    }
}

fn number(keys: &[String]) -> (Option<usize>, usize) {
    let mut value: Option<usize> = None;
    let mut used = 0;
    for key in keys {
        match key.parse::<usize>().ok().filter(|_| key.len() == 1) {
            Some(digit) if digit > 0 || value.is_some() => {
                value = Some((value.unwrap_or(0) * 10 + digit).min(99_999))
            }
            _ => break,
        }
        used += 1;
    }
    (value, used)
}

enum Found<'a> {
    Whole(&'a str, usize),
    Part,
    None,
}

fn lookup<'a>(table: impl Iterator<Item = &'a str> + Clone, keys: &[String]) -> Found<'a> {
    for size in (1..=keys.len().min(3)).rev() {
        let text = keys[..size].concat();
        if let Some(name) = table
            .clone()
            .find(|name| *name == text && steps(name) == size)
        {
            return Found::Whole(name, size);
        }
    }
    let typed = keys.concat();
    if table.clone().any(|name| {
        name.len() > typed.len() && name.starts_with(&typed) && steps(name) > keys.len()
    }) {
        Found::Part
    } else {
        Found::None
    }
}

pub fn steps(name: &str) -> usize {
    split_keys(name).len()
}

pub fn split_keys(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        let end = rest.find('>').filter(|end| {
            first == '<'
                && *end > 1
                && rest[1..*end]
                    .chars()
                    .all(|c| !c.is_whitespace() && c != '<')
                && (rest[1..].starts_with(|c: char| c.is_alphabetic()))
        });
        let size = end
            .filter(|end| known_key(&rest[..end + 1]))
            .map_or(first.len_utf8(), |end| end + 1);
        out.push(match &rest[..size] {
            " " => "<Space>".to_string(),
            "\n" => "<CR>".into(),
            "\t" => "<Tab>".into(),
            key => named(key),
        });
        rest = &rest[size..];
    }
    out
}

fn known_key(key: &str) -> bool {
    let inner = &key[1..key.len() - 1];
    let function = inner
        .to_lowercase()
        .strip_prefix('f')
        .is_some_and(|rest| rest.parse::<u8>().is_ok());
    function
        || named(key) != key
        || inner.contains('-')
        || [
            "Esc", "CR", "Space", "Tab", "S-Tab", "BS", "Del", "lt", "Leader", "Nop", "Cmd", "Up",
            "Down", "Left", "Right", "Home", "End", "PageUp", "PageDown", "Insert", "Plug",
        ]
        .contains(&inner)
}

fn named(key: &str) -> String {
    let Some(inner) = key
        .strip_prefix('<')
        .and_then(|key| key.strip_suffix('>'))
        .filter(|inner| !inner.is_empty())
    else {
        return key.into();
    };
    let lower = inner.to_lowercase();
    let simple = match lower.as_str() {
        "esc" | "escape" => "<Esc>",
        "cr" | "enter" | "return" => "<CR>",
        "space" => "<Space>",
        "tab" => "<Tab>",
        "s-tab" => "<S-Tab>",
        "bs" | "backspace" => "<BS>",
        "del" | "delete" => "<Del>",
        "bar" => "|",
        "bslash" => "\\",
        "lt" => "<lt>",
        "leader" | "localleader" => "<Leader>",
        "nop" => "<Nop>",
        "cmd" => "<Cmd>",
        "up" => "<Up>",
        "down" => "<Down>",
        "left" => "<Left>",
        "right" => "<Right>",
        "home" => "<Home>",
        "end" => "<End>",
        "pageup" => "<PageUp>",
        "pagedown" => "<PageDown>",
        "insert" => "<Insert>",
        _ => "",
    };
    if !simple.is_empty() {
        return simple.into();
    }
    match lower.split_once('-') {
        Some((held @ ("c" | "a" | "m" | "d" | "s" | "c-s" | "c-a"), name)) if !name.is_empty() => {
            let own = named(&format!("<{name}>"));
            let name = if own.starts_with('<') && own != format!("<{name}>") {
                own.trim_matches(['<', '>']).to_string()
            } else {
                name.to_string()
            };
            format!("<{}-{name}>", held.to_uppercase().replace('M', "A"))
        }
        _ => key.into(),
    }
}

fn parse(keys: &[String], visual: bool) -> Parsed {
    let mut at = 0;
    let (mut count, used) = number(keys);
    at += used;
    let mut register = None;
    while keys.get(at).is_some_and(|key| key == "\"") {
        let Some(name) = keys.get(at + 1) else {
            return Parsed::More;
        };
        register = single(name);
        at += 2;
        let (more, used) = number(&keys[at..]);
        at += used;
        count = match (count, more) {
            (Some(a), Some(b)) => Some(a * b),
            (a, b) => a.or(b),
        };
    }
    let rest = &keys[at..];
    if rest.is_empty() {
        return Parsed::More;
    }
    let first = rest[0].as_str();
    if visual && ["i", "a"].contains(&first) {
        return match rest.get(1).and_then(|key| single(key)) {
            None if rest.len() < 2 => Parsed::More,
            Some(object) if OBJECTS.contains(object) => Parsed::Object {
                count: count.unwrap_or(1),
                around: first == "a",
                object,
            },
            _ => Parsed::Nothing,
        };
    }
    let own: &[&str] = if visual { VISUAL } else { COMMANDS };
    let char_after = |size: usize| rest.get(size).map(|key| single(key));
    if WITH_CHAR.contains(&first)
        || rest.len() > 1 && WITH_CHAR.contains(&rest[..2].concat().as_str())
    {
        let size = if WITH_CHAR.contains(&first) { 1 } else { 2 };
        return match char_after(size) {
            None => Parsed::More,
            Some(None) => Parsed::Nothing,
            Some(arg) => Parsed::Motion {
                count,
                name: rest[..size].concat(),
                arg,
            },
        };
    }
    for (name, kind) in [("r", 1), ("m", 1), ("q", 1), ("@", 1)] {
        if first == name {
            return match char_after(kind) {
                None => Parsed::More,
                Some(None) => Parsed::Nothing,
                Some(Some(arg)) if name == "q" && [':', '/'].contains(&arg) => Parsed::Command {
                    count,
                    register,
                    name: format!("q{arg}"),
                    arg: None,
                },
                Some(Some(arg)) => Parsed::Command {
                    count,
                    register,
                    name: name.into(),
                    arg: Some(arg.to_string()),
                },
            };
        }
    }
    if visual && (first == "S" || rest.concat() == "gS") {
        return match wrapping(&rest[1..]) {
            Ok(Some(arg)) => Parsed::Command {
                count,
                register,
                name: "S".into(),
                arg: Some(arg),
            },
            Ok(None) => Parsed::More,
            Err(()) => Parsed::Nothing,
        };
    }
    if !visual && (first == "d" || first == "c") && rest.get(1).is_some_and(|key| key == "s") {
        let Some(old) = char_after(2) else {
            return Parsed::More;
        };
        let Some(old) = old else {
            return Parsed::Nothing;
        };
        if first == "d" {
            return Parsed::Command {
                count,
                register,
                name: "ds".into(),
                arg: Some(old.to_string()),
            };
        }
        return match wrapping(&rest[3..]) {
            Ok(Some(new)) => Parsed::Command {
                count,
                register,
                name: "cs".into(),
                arg: Some(format!("{old}{new}")),
            },
            Ok(None) => Parsed::More,
            Err(()) => Parsed::Nothing,
        };
    }
    if !visual {
        for size in (1..=rest.len().min(2)).rev() {
            let text = rest[..size].concat();
            let Some((name, operator)) = OPERATORS.iter().find(|(name, _)| *name == text) else {
                continue;
            };
            if size == 1
                && rest.len() > 1
                && OPERATORS
                    .iter()
                    .any(|(name, _)| *name == rest[..2].concat())
            {
                continue;
            }
            let mut after = &rest[size..];
            let (more, used) = number(after);
            after = &after[used..];
            let total = match (count, more) {
                (Some(a), Some(b)) => Some(a * b),
                (a, b) => a.or(b),
            };
            let Some(next) = after.first() else {
                return Parsed::More;
            };
            if *name == "c" && next == "d" {
                return Parsed::Command {
                    count,
                    register,
                    name: "cd".into(),
                    arg: None,
                };
            }
            let doubled = match *name {
                "ys" => next == "s",
                name if name.len() == 2 => {
                    *next == name[1..] || after.len() > 1 && after[..2].concat() == *name
                }
                name => next == name,
            };
            let (target, size) = if doubled {
                let size = if name.len() == 2 && name.starts_with('g') && next == "g" {
                    2
                } else {
                    1
                };
                (Target::Lines, size)
            } else if name.len() == 2 && name.starts_with('g') && after.len() == 1 && next == "g" {
                return Parsed::More;
            } else if next == "i" || next == "a" {
                match after.get(1).map(|key| single(key)) {
                    None => return Parsed::More,
                    Some(Some(object)) if OBJECTS.contains(object) => {
                        (Target::Object(next == "a", object), 2)
                    }
                    _ => return Parsed::Nothing,
                }
            } else if next == "/" || next == "?" {
                (Target::Search(next == "/"), 1)
            } else {
                let mut force = None;
                let mut skip = 0;
                if let Some(shape) = match next.as_str() {
                    "v" => Some(Shape::Chars),
                    "V" => Some(Shape::Lines),
                    "<C-v>" => Some(Shape::Block),
                    _ => None,
                } {
                    force = Some(shape);
                    skip = 1;
                    if after.len() == 1 {
                        return Parsed::More;
                    }
                }
                let after = &after[skip..];
                let size = if WITH_CHAR.contains(&after[0].as_str()) {
                    1
                } else if after.len() > 1 && WITH_CHAR.contains(&after[..2].concat().as_str()) {
                    2
                } else {
                    0
                };
                if size > 0 {
                    match after.get(size).map(|key| single(key)) {
                        None => return Parsed::More,
                        Some(None) => return Parsed::Nothing,
                        Some(arg) => (
                            Target::Motion(after[..size].concat(), arg, force),
                            skip + size + 1,
                        ),
                    }
                } else {
                    match lookup(MOTIONS.iter().copied(), after) {
                        Found::Whole(name, size) => {
                            (Target::Motion(name.into(), None, force), skip + size)
                        }
                        Found::Part => return Parsed::More,
                        Found::None => return Parsed::Nothing,
                    }
                }
            };
            let mut wrap = None;
            if *operator == Operator::Surround {
                match wrapping(&after[size..]) {
                    Ok(Some(text)) => wrap = Some(text),
                    Ok(None) => return Parsed::More,
                    Err(()) => return Parsed::Nothing,
                }
            }
            return Parsed::Operate {
                count: total,
                register,
                operator: *operator,
                target,
                wrap,
            };
        }
    }
    let all = own.iter().copied().chain(MOTIONS.iter().copied());
    match lookup(all, rest) {
        Found::Whole(name, _) if own.contains(&name) => Parsed::Command {
            count,
            register,
            name: name.into(),
            arg: None,
        },
        Found::Whole(name, _) => Parsed::Motion {
            count,
            name: name.into(),
            arg: None,
        },
        Found::Part => Parsed::More,
        Found::None
            if !visual
                && rest.len() == 1
                && OPERATORS.iter().any(|(name, _)| name.starts_with(first)) =>
        {
            Parsed::More
        }
        Found::None => Parsed::Nothing,
    }
}

fn wrapping(keys: &[String]) -> Result<Option<String>, ()> {
    let Some(first) = keys.first() else {
        return Ok(None);
    };
    if first == "t" || first == "<" || first == "<lt>" {
        let text: String = keys[1..].iter().filter_map(|key| single(key)).collect();
        return Ok(text
            .contains(['>', '\n'])
            .then(|| format!("<{}", text.trim_end_matches(['>', '\n']))));
    }
    single(first).map(|c| Some(c.to_string())).ok_or(())
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Reach {
    Before,
    Through,
    Lines,
}

struct Hit {
    at: usize,
    reach: Reach,
    from: Option<usize>,
}

fn hit(at: usize, reach: Reach) -> Option<Hit> {
    Some(Hit {
        at,
        reach,
        from: None,
    })
}

fn kind(c: char, big: bool) -> u8 {
    match c {
        c if c.is_whitespace() => 0,
        _ if big => 1,
        c if is_word(c) && c != '$' => 1,
        _ => 2,
    }
}

fn first_text(buffer: &Buffer, line: usize) -> usize {
    let text = buffer.line(line);
    let blank = text.len() - text.trim_start().len();
    let start = buffer.line_start(line);
    if blank == text.len() && blank > 0 {
        buffer.previous(start + blank)
    } else {
        start + blank
    }
}

fn empty(buffer: &Buffer, line: usize) -> bool {
    buffer.line_start(line) == buffer.line_end(line)
}

fn last_line(buffer: &Buffer) -> usize {
    let last = buffer.line_count() - 1;
    if last > 0 && empty(buffer, last) {
        last - 1
    } else {
        last
    }
}

fn line_last(buffer: &Buffer, line: usize) -> usize {
    let (start, end) = (buffer.line_start(line), buffer.line_end(line));
    if end > start {
        buffer.previous(end)
    } else {
        start
    }
}

pub fn clamp(buffer: &Buffer, at: usize) -> usize {
    let at = buffer.clip(at);
    let line = buffer.line_of(at).min(last_line(buffer));
    at.min(line_last(buffer, line)).max(buffer.line_start(line))
}

fn advance(buffer: &Buffer, at: &mut usize) -> i8 {
    match buffer.char_after(*at) {
        Some('\n') if buffer.line_of(*at) < last_line(buffer) => {
            *at += 1;
            1
        }
        None | Some('\n') => -1,
        Some(_) => {
            *at = buffer.next(*at);
            if buffer.char_after(*at).is_none_or(|c| c == '\n') {
                2
            } else {
                0
            }
        }
    }
}

fn forward_word(
    buffer: &Buffer,
    mut at: usize,
    big: bool,
    count: usize,
    stop: bool,
) -> (usize, bool) {
    let class = |at: usize| buffer.char_after(at).map_or(0, |c| kind(c, big));
    for left in (0..count).rev() {
        let own = class(at);
        let last = buffer.line_of(at) == last_line(buffer);
        let halt = stop && left == 0;
        let moved = advance(buffer, &mut at);
        if moved == -1 || moved >= 1 && last {
            return (at, false);
        }
        if moved >= 1 && halt {
            return (at, true);
        }
        while own != 0 && class(at) == own {
            let moved = advance(buffer, &mut at);
            if moved == -1 || moved >= 1 && halt {
                return (at, true);
            }
        }
        while class(at) == 0 {
            if at == buffer.line_start(buffer.line_of(at)) && empty(buffer, buffer.line_of(at)) {
                break;
            }
            let last = buffer.line_of(at) == last_line(buffer);
            let moved = advance(buffer, &mut at);
            if moved == -1 || moved >= 1 && last {
                return (at, true);
            }
        }
    }
    (at, true)
}

fn next_word(buffer: &Buffer, at: usize, big: bool) -> usize {
    forward_word(buffer, at, big, 1, false).0
}

fn word_end(buffer: &Buffer, at: usize, big: bool) -> usize {
    let len = buffer.len();
    let class = |at: usize| buffer.char_after(at).map_or(0, |c| kind(c, big));
    let mut at = buffer.next(at);
    while at < len && class(at) == 0 {
        at = buffer.next(at);
    }
    if at >= len {
        return buffer.previous(len);
    }
    let own = class(at);
    while buffer.next(at) < len && class(buffer.next(at)) == own {
        at = buffer.next(at);
    }
    at
}

fn word_back(buffer: &Buffer, mut at: usize, big: bool) -> usize {
    let before = |at: usize| buffer.char_before(at).map_or(0, |c| kind(c, big));
    while at > 0 && before(at) == 0 {
        at = buffer.previous(at);
        if buffer.char_after(at) == Some('\n') && buffer.char_before(at).is_none_or(|c| c == '\n') {
            return at;
        }
    }
    let own = before(at);
    while at > 0 && own != 0 && before(at) == own {
        at = buffer.previous(at);
    }
    at
}

fn end_back(buffer: &Buffer, mut at: usize, big: bool) -> usize {
    let class = |at: usize| buffer.char_after(at).map_or(0, |c| kind(c, big));
    let own = class(at);
    while at > 0 && own != 0 && class(at) == own {
        at = buffer.previous(at);
        if class(at) != own {
            break;
        }
        if at == 0 {
            return 0;
        }
    }
    if own == 0 && at > 0 {
        at = buffer.previous(at);
    }
    while at > 0 && class(at) == 0 {
        if buffer.char_after(at) == Some('\n') && buffer.char_before(at) == Some('\n') {
            return at;
        }
        at = buffer.previous(at);
    }
    at
}

fn paragraph(buffer: &Buffer, line: usize, forward: bool) -> usize {
    let last = last_line(buffer);
    let mut line = line;
    if forward {
        while line <= last && empty(buffer, line) {
            line += 1;
        }
        while line <= last && !empty(buffer, line) {
            line += 1;
        }
        if line > last {
            line_last(buffer, last)
        } else {
            buffer.line_start(line)
        }
    } else {
        while line > 0 && empty(buffer, line) {
            line -= 1;
        }
        while line > 0 && !empty(buffer, line) {
            line -= 1;
        }
        buffer.line_start(line)
    }
}

fn sentences(buffer: &Buffer, line: usize) -> Vec<usize> {
    let last = last_line(buffer);
    let (mut first, mut end) = (line.min(last), line.min(last));
    for blank in [true, false, true] {
        while first > 0 && empty(buffer, first - 1) == blank && first + 400 > line {
            first -= 1;
        }
    }
    for blank in [true, false, true] {
        while end < last && empty(buffer, end + 1) == blank && end < line + 400 {
            end += 1;
        }
    }
    let mut out = Vec::new();
    let mut fresh = true;
    let mut at = buffer.line_start(first);
    let stop = buffer.line_end((end + 1).min(last));
    while at < stop {
        let Some(c) = buffer.char_after(at) else {
            break;
        };
        let line = buffer.line_of(at);
        if c == '\n' && buffer.line_start(line) == at {
            if at == 0 || buffer.line_start(line.saturating_sub(1)) != at - 1 || line == 0 {
                out.push(at);
            }
            fresh = true;
        } else if !c.is_whitespace() {
            if fresh {
                out.push(at);
            }
            fresh = false;
            if ['.', '!', '?'].contains(&c) {
                let mut after = buffer.next(at);
                while buffer
                    .char_after(after)
                    .is_some_and(|c| [')', ']', '"', '\''].contains(&c))
                {
                    after = buffer.next(after);
                }
                if buffer.char_after(after).is_none_or(char::is_whitespace) {
                    fresh = true;
                    at = after;
                    continue;
                }
            }
        }
        at = buffer.next(at);
    }
    out
}

fn enclosing(buffer: &Buffer, at: usize, open: char, close: char) -> Option<(usize, usize)> {
    let start = buffer.rope.byte_to_char(at);
    if buffer.char_after(at) == Some(close) {
        return match_back(buffer, start, open, close).map(|from| (from, at));
    }
    let from = if buffer.char_after(at) == Some(open) {
        at
    } else {
        match_back(buffer, start, open, close)?
    };
    let mut depth = 0;
    let mut byte = from;
    for c in buffer.rope.chars_at(buffer.rope.byte_to_char(from)) {
        depth += (c == open) as usize;
        if c == close {
            depth -= 1;
            if depth == 0 {
                return Some((from, byte));
            }
        }
        byte += c.len_utf8();
    }
    None
}

fn match_back(buffer: &Buffer, start: usize, open: char, close: char) -> Option<usize> {
    let mut depth = 0;
    let mut byte = buffer.rope.char_to_byte(start);
    for c in buffer.rope.chars_at(start).reversed() {
        byte -= c.len_utf8();
        if c == close {
            depth += 1;
        } else if c == open {
            if depth == 0 {
                return Some(byte);
            }
            depth -= 1;
        }
    }
    None
}

pub fn compile(source: &str, smart: bool) -> Result<Regex, String> {
    let (mut insensitive, mut very) = (None, false);
    let mut out = String::new();
    let mut chars = source.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('c') => insensitive = Some(true),
                Some('C') => insensitive = Some(false),
                Some('v') => very = true,
                Some('V') => {
                    out.push_str(&regex::escape(&chars.by_ref().collect::<String>()));
                }
                Some('m') => very = false,
                Some('<' | '>') => out.push_str(r"\b"),
                Some('{') if !very => {
                    let lazy = chars.next_if_eq(&'-').is_some();
                    let body: String = chars
                        .by_ref()
                        .take_while(|c| *c != '}')
                        .filter(|c| *c != '\\')
                        .collect();
                    out.push_str(&match body.as_str() {
                        "" => "*".to_string(),
                        body if body.starts_with(',') => format!("{{0{body}}}"),
                        body => format!("{{{body}}}"),
                    });
                    if lazy {
                        out.push('?');
                    }
                }
                Some('=') if !very => out.push('?'),
                Some(c @ ('(' | ')' | '|' | '+' | '?')) if !very => out.push(c),
                Some('a') => out.push_str("[A-Za-z]"),
                Some('h') => out.push_str("[A-Za-z_]"),
                Some('x') => out.push_str("[0-9A-Fa-f]"),
                Some('l') => out.push_str("[a-z]"),
                Some('u') => out.push_str("[A-Z]"),
                Some('s') => out.push_str(r"[ \t]"),
                Some('_') => match chars.next() {
                    Some('s') => out.push_str(r"\s"),
                    Some('.') => out.push_str(r"(?s:.)"),
                    _ => {}
                },
                Some('%') if chars.peek() == Some(&'V') => {
                    chars.next();
                }
                Some('z') if chars.peek().is_some_and(|c| ['s', 'e'].contains(c)) => {
                    chars.next();
                }
                Some(c) if c.is_alphanumeric() => out.extend(['\\', c]),
                Some(c) => out.push_str(&regex::escape(&c.to_string())),
                None => out.push_str(r"\\"),
            },
            '<' | '>' if very => out.push_str(r"\b"),
            '=' if very => out.push('?'),
            '{' if very && chars.peek() == Some(&'-') => {
                chars.next();
                let body: String = chars.by_ref().take_while(|c| *c != '}').collect();
                out.push_str(&if body.is_empty() {
                    "*?".to_string()
                } else {
                    format!("{{{body}}}?")
                });
            }
            '(' | ')' | '|' | '+' | '?' | '{' | '}' if !very => out.extend(['\\', c]),
            '$' if !very => {
                let rest: String = chars.clone().collect();
                out.push_str(
                    if rest.is_empty()
                        || [r"\|", r"\)", r"\n", r"\&"]
                            .iter()
                            .any(|end| rest.starts_with(end))
                    {
                        "$"
                    } else {
                        r"\$"
                    },
                );
            }
            '^' if !very
                && !(out.is_empty()
                    || out.ends_with(['(', '|'])
                        && !out.ends_with(r"\(")
                        && !out.ends_with(r"\|")
                    || out.ends_with(r"\n")) =>
            {
                out.push_str(r"\^")
            }
            '~' => out.push_str(r"\~"),
            '*' if out.is_empty() || out == "^" => out.push_str(r"\*"),
            '[' => {
                let rest: String = chars.clone().collect();
                if rest.contains(']') {
                    out.push('[')
                } else {
                    out.push_str(r"\[")
                }
            }
            '/' => out.push('/'),
            c => out.push(c),
        }
    }
    let lower = !source.chars().any(char::is_uppercase);
    RegexBuilder::new(&out.replace(r"\~", "~"))
        .case_insensitive(insensitive.unwrap_or(smart && lower))
        .multi_line(true)
        .build()
        .map_err(|_| format!("Pattern not understood: {source}"))
}

pub fn find_all(buffer: &Buffer, pattern: &Regex, limit: usize) -> Vec<Range<usize>> {
    pattern
        .find_iter(&buffer.rope.to_string())
        .map(|found| found.range())
        .take(limit)
        .collect()
}

fn seek(
    buffer: &Buffer,
    pattern: &Regex,
    at: usize,
    forward: bool,
    count: usize,
) -> Option<(Range<usize>, bool)> {
    let found = find_all(buffer, pattern, usize::MAX);
    if found.is_empty() {
        return None;
    }
    let split = found.partition_point(|range| {
        if forward {
            range.start <= at
        } else {
            range.start < at
        }
    });
    let (ix, wrapped) = if forward {
        let ix = split + count - 1;
        (ix % found.len(), ix >= found.len())
    } else {
        let size = found.len() as isize;
        let ix = split as isize - count as isize;
        (ix.rem_euclid(size) as usize, ix < 0)
    };
    Some((found[ix].clone(), wrapped))
}

fn node_at<'a>(buffer: &'a Buffer, range: Range<usize>) -> Option<Node<'a>> {
    buffer.syntax.node(&range)
}

fn code_object(
    buffer: &Buffer,
    span: Range<usize>,
    object: char,
    around: bool,
) -> Option<Range<usize>> {
    let mut node = node_at(buffer, span.clone())?;
    if object == 'a' || object == ',' {
        loop {
            let parent = node.parent()?;
            let kind = parent.kind();
            let list = (kind.contains("argument")
                || kind.contains("parameter")
                || [
                    "array",
                    "tuple",
                    "list",
                    "array_expression",
                    "tuple_expression",
                    "object",
                    "array_creation_expression",
                ]
                .contains(&kind))
                && parent.named_child_count() > 0
                && parent
                    .child(0)
                    .is_some_and(|first| ["(", "[", "<", "{", "|"].contains(&first.kind()));
            if list && node.is_named() {
                break;
            }
            node = parent;
        }
        let range = node.byte_range();
        if !around {
            return Some(range);
        }
        let mut next = node.next_sibling();
        while next.is_some_and(|next| next.kind() == "comment") {
            next = next.and_then(|next| next.next_sibling());
        }
        if let Some(after) = next
            .filter(|next| next.kind() == ",")
            .and_then(|comma| comma.next_named_sibling())
        {
            return Some(range.start..after.start_byte());
        }
        let before = node
            .prev_sibling()
            .filter(|previous| previous.kind() == ",");
        return Some(before.map_or(range.start, |comma| comma.start_byte())..range.end);
    }
    let words: &[&str] = if object == 'f' {
        &["function", "method", "lambda", "closure", "arrow"]
    } else {
        &[
            "class",
            "struct",
            "impl_item",
            "interface",
            "trait",
            "enum",
            "module",
        ]
    };
    loop {
        let kind = node.kind();
        let body = node.child_by_field_name("body").or_else(|| {
            node.child_by_field_name("value")
                .and_then(|value| value.child_by_field_name("body"))
        });
        let fits = words.iter().any(|word| kind.contains(word))
            && !kind.contains("call")
            && !kind.contains("body")
            && node.is_named()
            && body.is_some()
            && node.byte_range() != span;
        if fits {
            if around {
                let outer = node
                    .parent()
                    .filter(|parent| {
                        [
                            "export_statement",
                            "decorated_definition",
                            "lexical_declaration",
                        ]
                        .contains(&parent.kind())
                    })
                    .unwrap_or(node);
                return Some(outer.byte_range());
            }
            let body = body?.byte_range();
            let braces = buffer.char_after(body.start) == Some('{');
            if !braces {
                return Some(body);
            }
            let (first, last) = (buffer.line_of(body.start), buffer.line_of(body.end));
            if last > first + 1 {
                return Some(buffer.line_start(first + 1)..buffer.line_start(last));
            }
            return Some(body.start + 1..body.end - 1);
        }
        node = node.parent()?;
    }
}

fn tag(buffer: &Buffer, at: Range<usize>, around: bool) -> Option<Range<usize>> {
    let text = buffer.rope.to_string();
    let pattern =
        Regex::new(r#"<(/?)([A-Za-z][\w:.-]*)((?:"[^"]*"|'[^']*'|[^"'>])*?)(/?)>"#).ok()?;
    let mut open: Vec<(String, Range<usize>)> = Vec::new();
    let mut best: Option<(Range<usize>, Range<usize>)> = None;
    for found in pattern.captures_iter(&text) {
        let whole = found.get(0)?.range();
        if !found[4].is_empty() {
            continue;
        }
        if found[1].is_empty() {
            open.push((found[2].to_string(), whole));
            continue;
        }
        let Some(ix) = open.iter().rposition(|(name, _)| *name == found[2]) else {
            continue;
        };
        let start = open.split_off(ix).remove(0).1;
        let outer = start.start..whole.end;
        let inner = start.end..whole.start;
        let chosen = if around { &outer } else { &inner };
        let fits =
            outer.start <= at.start && at.end <= outer.end && (at.len() < 2 || *chosen != at);
        if fits
            && best
                .as_ref()
                .is_none_or(|(known, _)| outer.len() < known.len())
        {
            best = Some((outer, inner));
        }
    }
    best.map(|(outer, inner)| if around { outer } else { inner })
}

fn quoted(buffer: &Buffer, at: usize, quote: char, around: bool) -> Option<Range<usize>> {
    let line = buffer.line_of(at);
    let start = buffer.line_start(line);
    let text = buffer.line(line);
    let mut marks = Vec::new();
    let mut escaped = false;
    for (ix, c) in text.char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == quote {
            marks.push(start + ix);
        }
    }
    let pair = marks.as_chunks::<2>().0.iter().find(|pair| at <= pair[1])?;
    let (from, to) = (pair[0], pair[1] + 1);
    if !around {
        return Some(from + 1..to - 1);
    }
    let after = text[to - start..].len() - text[to - start..].trim_start().len();
    if after > 0 {
        return Some(from..to + after);
    }
    let before = text[..from - start].len() - text[..from - start].trim_end().len();
    Some(if before < from - start {
        from - before..to
    } else {
        from..to
    })
}

fn word_object(buffer: &Buffer, at: usize, big: bool, around: bool, count: usize) -> Range<usize> {
    let line = buffer.line_of(at);
    let (first, end) = (buffer.line_start(line), buffer.line_end(line));
    let class = |at: usize| buffer.char_after(at).map_or(0, |c| kind(c, big));
    let run = |from: usize| {
        let own = class(from);
        let mut to = from;
        while to < end && class(to) == own {
            to = buffer.next(to);
        }
        to
    };
    if first == end {
        let next = next_word(buffer, at, big);
        if around && next > at && next < buffer.len() && empty(buffer, buffer.line_of(next)) {
            return at..next;
        }
        return if around && next > at && next < buffer.len() {
            at..buffer.next(word_end(buffer, buffer.previous(next), big))
        } else {
            at..at
        };
    }
    let own = class(at);
    let mut start = at;
    while start > first && class(buffer.previous(start)) == own {
        start = buffer.previous(start);
    }
    let mut to = run(at);
    let mut trailing = own == 0;
    for step in 0..count {
        if step > 0 && to < end {
            to = run(to);
        }
        if around && to < end && (own == 0 || class(to) == 0) {
            to = run(to);
            trailing = true;
        } else if around {
            trailing = own == 0;
        }
    }
    if around && own == 0 && to == end && line < last_line(buffer) {
        let next = next_word(buffer, at, big);
        return start..buffer.next(word_end(buffer, buffer.previous(next), big));
    }
    if around && !trailing {
        while start > first && class(buffer.previous(start)) == 0 {
            start = buffer.previous(start);
        }
        if start == first && own != 0 {
            let mut text = first;
            while class(text) == 0 && text < at {
                text = buffer.next(text);
            }
            start = text;
        }
    }
    start..to
}

fn pair_of(object: char) -> Option<(char, char)> {
    Some(match object {
        'b' | '(' | ')' => ('(', ')'),
        'B' | '{' | '}' => ('{', '}'),
        '[' | ']' | 'r' => ('[', ']'),
        '<' | '>' => ('<', '>'),
        _ => return None,
    })
}

struct Area {
    range: Range<usize>,
    lines: bool,
}

fn object(view: &View, span: Range<usize>, around: bool, name: char, count: usize) -> Option<Area> {
    let buffer = &*view.buffer;
    let at = span.start;
    let chars = |range: Range<usize>| {
        Some(Area {
            range,
            lines: false,
        })
    };
    let lines = |first: usize, last: usize| {
        Some(Area {
            range: buffer.line_start(first)..buffer.line_end(last),
            lines: true,
        })
    };
    match name {
        'w' | 'W' => chars(word_object(buffer, at, name == 'W', around, count)),
        '"' | '\'' | '`' => chars(quoted(buffer, at, name, around)?),
        'q' => ['"', '\'', '`']
            .iter()
            .filter_map(|quote| quoted(buffer, at, *quote, around))
            .min_by_key(|range| (range.start > at, range.len()))
            .and_then(chars),
        'p' => {
            let blank = |line: usize| buffer.line(line).trim().is_empty();
            let last = last_line(buffer);
            let mut first = buffer.line_of(at).min(last);
            let mut end = first;
            let own = blank(first);
            while first > 0 && blank(first - 1) == own {
                first -= 1;
            }
            let mut left = count * if around { 2 } else { 1 };
            let mut now = own;
            loop {
                while end < last && blank(end + 1) == now {
                    end += 1;
                }
                left -= 1;
                if left == 0 {
                    break;
                }
                if end == last {
                    if around && !own {
                        while first > 0 && blank(first - 1) {
                            first -= 1;
                        }
                    }
                    break;
                }
                end += 1;
                now = !now;
            }
            lines(first, end)
        }
        's' => {
            let starts = sentences(buffer, buffer.line_of(at));
            let ix = starts
                .partition_point(|start| *start <= at)
                .checked_sub(1)?;
            let from = starts[ix];
            let mut to = starts
                .get(ix + count)
                .copied()
                .unwrap_or(buffer.line_end(last_line(buffer)));
            let text = |to: usize| from + buffer.slice(from..to).to_string().trim_end().len();
            if !around {
                to = text(to);
                if at >= to {
                    return chars(to..starts.get(ix + 1).copied().unwrap_or(buffer.len()));
                }
            } else if buffer.slice(from..to).to_string().contains("\n\n") {
                to = text(to);
            }
            chars(from..to)
        }
        't' => chars(tag(buffer, span, around)?),
        'a' | ',' | 'f' | 'c' => {
            let range = code_object(buffer, span, name, around)?;
            let whole = name != 'a'
                && name != ','
                && buffer
                    .slice(buffer.line_start(buffer.line_of(range.start))..range.start)
                    .chars()
                    .all(char::is_whitespace);
            match range.end {
                end if whole && !range.is_empty() => lines(
                    buffer.line_of(range.start),
                    buffer.line_of(
                        if end > 0 && end == buffer.line_start(buffer.line_of(end)) {
                            end - 1
                        } else {
                            end
                        },
                    ),
                ),
                _ => chars(range),
            }
        }
        'i' => {
            let depth = |line: usize| {
                let text = buffer.line(line);
                (!text.trim().is_empty()).then(|| text.len() - text.trim_start().len())
            };
            let line = buffer.line_of(at);
            let own = depth(line).or_else(|| (line..buffer.line_count()).find_map(depth))?;
            let (mut first, mut last) = (line, line);
            while first > 0 && depth(first - 1).is_none_or(|deep| deep >= own) {
                first -= 1;
            }
            while last + 1 < buffer.line_count() && depth(last + 1).is_none_or(|deep| deep >= own) {
                last += 1;
            }
            while first < line && depth(first).is_none() {
                first += 1;
            }
            while last > line && depth(last).is_none() {
                last -= 1;
            }
            if around {
                lines(first.saturating_sub(1), (last + 1).min(last_line(buffer)))
            } else {
                lines(first, last)
            }
        }
        'e' | 'g' if name == 'e' => lines(0, last_line(buffer)),
        'g' => {
            let line = buffer.line_of(at);
            let hunk = view.hunks.iter().find(|hunk| hunk.contains(&line))?;
            lines(hunk.start, hunk.end.max(hunk.start + 1) - 1)
        }
        _ => {
            let (open, close) = pair_of(name)?;
            let mut found = enclosing(buffer, at, open, close).or_else(|| {
                let ahead = buffer
                    .rope
                    .chars_at(buffer.rope.byte_to_char(at))
                    .take(20_000)
                    .scan(at, |place, c| {
                        *place += c.len_utf8();
                        Some((*place - c.len_utf8(), c))
                    });
                let next = ahead
                    .into_iter()
                    .find(|(_, c)| *c == open)
                    .map(|(place, _)| place)
                    .filter(|_| span.len() < 2)?;
                enclosing(buffer, next, open, close)
            });
            let mut left = count;
            while let Some((from, to)) = found {
                let inner = from + 1..to;
                let same = span.len() > 1
                    && (if around {
                        from <= span.start && to < span.end
                    } else {
                        inner.start >= span.start && inner.end <= span.end
                    });
                if !same {
                    left -= 1;
                }
                if left == 0 {
                    break;
                }
                let start = buffer.rope.byte_to_char(from);
                found = match_back(buffer, start, open, close)
                    .and_then(|from| enclosing(buffer, from, open, close));
            }
            let (from, to) = found?;
            if around {
                return chars(from..to + 1);
            }
            let (first, last) = (buffer.line_of(from), buffer.line_of(to));
            let alone = buffer
                .slice(from + 1..buffer.line_end(first))
                .chars()
                .all(char::is_whitespace)
                && buffer
                    .slice(buffer.line_start(last)..to)
                    .chars()
                    .all(char::is_whitespace);
            if last > first && alone {
                return if last == first + 1 {
                    chars(to..to)
                } else {
                    lines(first + 1, last - 1)
                };
            }
            chars(from + 1..to)
        }
    }
}

impl Vim {
    pub fn head(&self) -> Option<usize> {
        self.mode
            .is_visual()
            .then(|| self.spans.last().map(|span| span.head))
            .flatten()
    }

    pub fn cursors(&self, buffer: &Buffer) -> Vec<usize> {
        if self.mode == Mode::Block {
            self.spans.iter().map(|span| span.head).collect()
        } else if self.mode.is_visual() {
            self.spans.iter().map(|span| span.head).collect()
        } else {
            buffer
                .selections
                .iter()
                .map(|selection| selection.head)
                .collect()
        }
    }

    pub fn wants_clipboard(&self, key: &str) -> bool {
        ["p", "P", ".", "@"].contains(&key)
            || key.starts_with("<C-r>")
            || self.keys.iter().any(|key| key == "@")
    }

    pub fn play(&mut self, keys: &[String], view: &mut View) -> Vec<Effect> {
        let from = view.buffer.history();
        let out = self.feed(keys, view, 1);
        if !self.mode.is_insert() {
            view.buffer.group(from, None);
        }
        out
    }

    pub fn is_pending(&self) -> bool {
        !self.keys.is_empty()
    }

    pub fn typed(&self) -> String {
        self.keys
            .iter()
            .map(|key| if key == "<Space>" { "Space " } else { key })
            .collect()
    }

    pub fn settle(&mut self, buffer: &mut Buffer) {
        if self.mode.is_insert() || buffer.selections == self.shown {
            return;
        }
        if buffer
            .selections
            .iter()
            .all(|selection| selection.is_empty())
        {
            if self.mode.is_visual() {
                self.leave_visual(buffer);
            }
            for selection in &mut buffer
                .selections
                .clone()
                .iter()
                .enumerate()
                .collect::<Vec<_>>()
            {
                let at = clamp(buffer, selection.1.head);
                buffer.selections[selection.0] = Selection::caret(at);
            }
            buffer.normalize();
        } else {
            self.spans = buffer
                .selections
                .iter()
                .map(|selection| {
                    let range = selection.range();
                    let last = if range.is_empty() {
                        range.end
                    } else {
                        buffer.previous(range.end)
                    };
                    if selection.head < selection.anchor {
                        Span {
                            anchor: last,
                            head: range.start,
                        }
                    } else {
                        Span {
                            anchor: range.start,
                            head: last,
                        }
                    }
                })
                .collect();
            self.mode = Mode::Visual;
        }
        self.goal = None;
        self.shown = buffer.selections.clone();
    }

    fn leave_visual(&mut self, buffer: &Buffer) {
        if self.mode.is_visual() {
            let place = |at: usize| {
                let line = buffer.line_of(at);
                (line, at - buffer.line_start(line))
            };
            self.previous = Some((
                self.mode,
                self.spans
                    .iter()
                    .flat_map(|span| [place(span.anchor), place(span.head)])
                    .collect(),
            ));
            self.mode = Mode::Normal;
        }
        self.to_end = false;
    }

    fn carets(&mut self, view: &mut View, carets: impl IntoIterator<Item = usize>) {
        view.buffer.selections = carets
            .into_iter()
            .map(|at| Selection::caret(clamp(view.buffer, at)))
            .collect();
        view.buffer.normalize();
        self.shown = view.buffer.selections.clone();
    }

    fn show(&mut self, buffer: &mut Buffer) {
        buffer.selections = match self.mode {
            Mode::Visual => self
                .spans
                .iter()
                .map(|span| {
                    if span.head < span.anchor {
                        Selection {
                            anchor: buffer.next(span.anchor),
                            head: span.head,
                        }
                    } else {
                        Selection {
                            anchor: span.anchor,
                            head: buffer.next(span.head).max(span.head),
                        }
                    }
                })
                .collect(),
            Mode::Lines => self
                .spans
                .iter()
                .map(|span| {
                    let (first, last) = (
                        buffer.line_of(span.anchor.min(span.head)),
                        buffer.line_of(span.anchor.max(span.head)),
                    );
                    let (from, to) = (buffer.line_start(first), buffer.line_start(last + 1));
                    if span.head < span.anchor {
                        Selection {
                            anchor: to,
                            head: from,
                        }
                    } else {
                        Selection {
                            anchor: from,
                            head: to,
                        }
                    }
                })
                .collect(),
            Mode::Block => self
                .block(buffer)
                .into_iter()
                .map(|range| Selection {
                    anchor: range.start,
                    head: range.end,
                })
                .collect(),
            _ => return,
        };
        let keep = self.spans.len() == 1 || self.mode == Mode::Block;
        if !keep {
            let count = buffer.selections.len();
            buffer.normalize();
            if buffer.selections.len() < count {
                self.spans.sort_by_key(|span| span.anchor.min(span.head));
                let merged: Vec<Span> = buffer
                    .selections
                    .iter()
                    .map(|selection| {
                        let range = selection.range();
                        let last = buffer.previous(range.end).max(range.start);
                        if selection.head < selection.anchor {
                            Span {
                                anchor: last,
                                head: range.start,
                            }
                        } else {
                            Span {
                                anchor: range.start,
                                head: last,
                            }
                        }
                    })
                    .collect();
                self.spans = merged;
            }
        }
        self.shown = buffer.selections.clone();
    }

    fn column(buffer: &Buffer, at: usize) -> usize {
        buffer
            .slice(buffer.line_start(buffer.line_of(at))..at)
            .chars()
            .fold(0, |column, c| {
                if c == '\t' {
                    column / TAB * TAB + TAB
                } else {
                    column + 1
                }
            })
    }

    fn at_column(buffer: &Buffer, line: usize, column: usize) -> usize {
        let text = buffer.line(line);
        let mut seen = 0;
        for (ix, c) in text.char_indices() {
            seen = if c == '\t' {
                seen / TAB * TAB + TAB
            } else {
                seen + 1
            };
            if seen > column {
                return buffer.line_start(line) + ix;
            }
        }
        buffer.line_end(line)
    }

    fn resting(buffer: &Buffer, at: usize) -> usize {
        Self::column(buffer, at)
            + if buffer.char_after(at) == Some('\t') {
                TAB - 1 - Self::column(buffer, at) % TAB
            } else {
                0
            }
    }

    fn block(&self, buffer: &Buffer) -> Vec<Range<usize>> {
        let Some(span) = self.spans.first() else {
            return Vec::new();
        };
        let (a, b) = (buffer.line_of(span.anchor), buffer.line_of(span.head));
        let (x, y) = (
            Self::column(buffer, span.anchor),
            if self.to_end {
                Self::column(buffer, buffer.line_end(b))
            } else {
                self.goal.unwrap_or(Self::column(buffer, span.head))
            },
        );
        let (left, right) = (x.min(y), x.max(y));
        (a.min(b)..=a.max(b))
            .map(|line| {
                let from = Self::at_column(buffer, line, left);
                let to = if self.to_end {
                    buffer.line_end(line)
                } else {
                    Self::at_column(buffer, line, right + 1)
                };
                from..to.max(from)
            })
            .collect()
    }

    pub fn feed(&mut self, keys: &[String], view: &mut View, depth: usize) -> Vec<Effect> {
        let mut out = Vec::new();
        let mut at = 0;
        self.failed = false;
        while at < keys.len() && !self.failed && depth < 60 {
            let key = keys[at].as_str();
            at += 1;
            if self.mode.is_insert()
                && !["<Esc>", "<C-c>", "<C-[>", "<C-o>", "<C-u>", "<C-w>"].contains(&key)
                && !(key == "<BS>" && self.mode == Mode::Replace)
            {
                if key == "<C-r>" && at < keys.len() {
                    out.extend(self.press(&format!("<C-r>{}", keys[at]), view));
                    at += 1;
                    continue;
                }
                self.write(key, view);
                continue;
            }
            for effect in self.press(key, view) {
                match effect {
                    Effect::Line('\n', text) => out.extend(self.run_line(&text, view, depth)),
                    Effect::Line(kind, start) => {
                        let end = keys[at..]
                            .iter()
                            .position(|key| key == "<CR>" || key == "<Esc>")
                            .map_or(keys.len(), |end| at + end);
                        let typed: String = keys[at..end]
                            .iter()
                            .map(|key| single(key).map_or(key.clone(), String::from))
                            .collect();
                        let sent = keys.get(end).is_some_and(|key| key == "<CR>");
                        at = (end + 1).min(keys.len());
                        out.extend(match kind {
                            ':' if sent => self.run_line(&(start + &typed), view, depth),
                            ':' => Vec::new(),
                            kind => self.finish_search(view, sent.then_some((typed, kind == '/'))),
                        });
                    }
                    Effect::Replay(again) => {
                        let from = view.buffer.history();
                        out.extend(self.feed(&again, view, depth + 1));
                        if depth == 0 && !self.mode.is_insert() {
                            view.buffer.group(from, None);
                        }
                    }
                    Effect::Record(Some(_)) => {
                        let end = self.recorded(&keys[at..]);
                        let body = keys[at..at + end].to_vec();
                        self.recording = None;
                        out.extend(self.feed(&body, view, depth + 1));
                        self.failed = false;
                        self.recording = single(&keys[at - 1]).map(|name| (name, 0));
                        self.finish_recording(body, view.shared);
                        at = (at + end + 1).min(keys.len());
                    }
                    effect => out.push(effect),
                }
            }
        }
        out
    }

    fn recorded(&self, keys: &[String]) -> usize {
        let mut typing = false;
        for (ix, key) in keys.iter().enumerate() {
            match key.as_str() {
                "<Esc>" => typing = false,
                "q" if !typing => return ix,
                "i" | "a" | "o" | "I" | "A" | "O" | "C" | "s" | "S" if !typing => typing = true,
                _ => {}
            }
        }
        keys.len()
    }

    pub fn run_line(&mut self, text: &str, view: &mut View, depth: usize) -> Vec<Effect> {
        view.shared.last_command = text.into();
        let (mut out, orders) = match ex::run(self, view, text) {
            Ok(done) => done,
            Err(error) => {
                self.failed = true;
                return vec![Effect::Say(error, true)];
            }
        };
        for order in orders {
            let (lines, keys) = match order {
                ex::Order::Normal(lines, keys) => (lines.collect::<Vec<_>>(), keys),
                ex::Order::Lines(lines, body) => {
                    let word = body
                        .find(|c: char| !c.is_alphabetic())
                        .unwrap_or(body.len());
                    (
                        lines,
                        split_keys(body[word..].trim_start_matches('!').trim_start()),
                    )
                }
                order => {
                    out.push(Effect::Order(order));
                    continue;
                }
            };
            let from = view.buffer.history();
            view.buffer.tracked = lines
                .iter()
                .map(|line| Some(view.buffer.line_start(*line)))
                .collect();
            for ix in 0..lines.len() {
                if let Some(at) = view.buffer.tracked[ix] {
                    self.carets(view, [at]);
                    out.extend(self.feed(&keys, view, depth + 1));
                    if self.mode.is_insert() || self.mode.is_visual() || self.is_pending() {
                        self.keys.clear();
                        out.extend(self.press("<Esc>", view));
                    }
                }
            }
            view.buffer.tracked.clear();
            view.buffer.group(from, None);
        }
        out
    }

    fn write(&mut self, key: &str, view: &mut View) {
        let text = match key {
            "<CR>" => {
                let line = view
                    .buffer
                    .line(view.buffer.line_of(view.buffer.selections[0].head));
                format!(
                    "\n{}",
                    line.chars()
                        .take_while(|c| c.is_whitespace())
                        .collect::<String>()
                )
            }
            "<Tab>" => view.buffer.indent.clone(),
            "<BS>" | "<Del>" => {
                let list = view
                    .buffer
                    .selections
                    .iter()
                    .map(|selection| {
                        (
                            if key == "<BS>" {
                                view.buffer.previous(selection.head)..selection.head
                            } else {
                                selection.head..view.buffer.next(selection.head)
                            },
                            String::new(),
                        )
                    })
                    .collect();
                return view.buffer.edit(list, None, true);
            }
            "<Left>" | "<Right>" => {
                view.buffer.selections = view
                    .buffer
                    .selections
                    .iter()
                    .map(|selection| {
                        Selection::caret(if key == "<Left>" {
                            view.buffer.previous(selection.head)
                        } else {
                            view.buffer.next(selection.head)
                        })
                    })
                    .collect();
                return;
            }
            key => match single(key) {
                Some(c) => c.to_string(),
                None => return,
            },
        };
        let replaced = if self.mode == Mode::Replace {
            self.replace_char(view.buffer)
        } else {
            None
        };
        let list = match replaced {
            Some(range) => vec![(range, text)],
            None => view
                .buffer
                .selections
                .iter()
                .map(|selection| (selection.range(), text.clone()))
                .collect(),
        };
        view.buffer.edit(list, None, true);
    }

    pub fn press(&mut self, key: &str, view: &mut View) -> Vec<Effect> {
        let mut out = Vec::new();
        self.settle(view.buffer);
        if self.mode.is_insert() {
            self.press_insert(key, view);
            return out;
        }
        if ["<Esc>", "<C-c>", "<C-[>"].contains(&key) && !self.keys.is_empty() {
            self.keys.clear();
            return out;
        }
        if ["'", "`"].contains(&key) {
            self.marks = view
                .buffer
                .all_marks()
                .iter()
                .filter(|(name, _)| name.is_ascii_lowercase())
                .map(|(name, at)| (*name, view.buffer.line_of(*at) + 1))
                .collect();
        }
        self.keys.push(key.into());
        match parse(&self.keys, self.mode.is_visual()) {
            Parsed::More => return out,
            Parsed::Nothing => {
                self.failed = true;
                self.keys.clear();
                return out;
            }
            parsed => {
                let keys = std::mem::take(&mut self.keys);
                let keys_last = keys.last().cloned().unwrap_or_default();
                let from = view.buffer.history();
                let version = view.buffer.version;
                self.origin = view.buffer.selections.clone();
                self.run(parsed, keys, view, &mut out);
                if !self.mode.is_insert() && view.buffer.version != version {
                    let origin = self.origin.clone();
                    if !["u", "<C-r>"].contains(&keys_last.as_str()) {
                        view.buffer.group(from, Some(origin));
                    }
                }
                if self.once
                    && !self.mode.is_insert()
                    && !self.mode.is_visual()
                    && self.waiting.is_none()
                {
                    self.once = false;
                    let heads: Vec<usize> = view
                        .buffer
                        .selections
                        .iter()
                        .map(|selection| selection.head)
                        .collect();
                    self.enter_insert(view, heads, 1, Vec::new(), false);
                }
            }
        }
        out
    }

    fn run(&mut self, parsed: Parsed, keys: Vec<String>, view: &mut View, out: &mut Vec<Effect>) {
        match parsed {
            Parsed::More | Parsed::Nothing => {}
            Parsed::Motion { count, name, arg } => self.travel(&name, arg, count, view, out),
            Parsed::Object {
                count,
                around,
                object: name,
            } => {
                for ix in 0..self.spans.len() {
                    let span = self.spans[ix];
                    let range =
                        span.anchor.min(span.head)..view.buffer.next(span.anchor.max(span.head));
                    let from = if range.len() > 1 && ['w', 'W', 's'].contains(&name) {
                        range.end..range.end
                    } else {
                        range.clone()
                    };
                    let Some(area) = object(view, from, around, name, count).filter(|area| {
                        !area.range.is_empty() || area.lines || ['w', 'W'].contains(&name)
                    }) else {
                        self.failed = true;
                        continue;
                    };
                    let grown = range.len() > 1 && ['w', 'W', 's', 'p'].contains(&name);
                    let start = if grown {
                        range.start.min(area.range.start)
                    } else {
                        area.range.start
                    };
                    self.spans[ix] = Span {
                        anchor: start,
                        head: if area.lines {
                            view.buffer
                                .line_start(view.buffer.line_of(area.range.end))
                                .max(start)
                        } else {
                            view.buffer.previous(area.range.end).max(start)
                        },
                    };
                    self.mode = if area.lines {
                        Mode::Lines
                    } else if self.mode == Mode::Lines && name != 'p' {
                        Mode::Visual
                    } else {
                        self.mode
                    };
                }
                self.goal = None;
                self.show(view.buffer);
            }
            Parsed::Operate {
                count,
                register,
                operator,
                target: Target::Search(forward),
                ..
            } => {
                self.waiting = Some((keys, count.unwrap_or(1), register, operator));
                out.push(Effect::Line(if forward { '/' } else { '?' }, String::new()));
            }
            Parsed::Operate {
                count,
                register,
                operator,
                target,
                wrap,
            } => {
                if view.readonly && operator != Operator::Yank {
                    return out.push(Effect::Say("This file is read only".into(), true));
                }
                let heads: Vec<usize> = view
                    .buffer
                    .selections
                    .iter()
                    .map(|selection| selection.head)
                    .collect();
                let mut areas = Vec::new();
                for head in &heads {
                    if let Some(area) = self.area(&target, *head, count, operator, view, out) {
                        areas.push(area);
                    }
                }
                if areas.is_empty() {
                    self.failed = true;
                    return;
                }
                let block = matches!(target, Target::Motion(_, _, Some(Shape::Block)));
                if operator != Operator::Yank {
                    self.remember(keys.clone(), None, view.shared);
                }
                self.numbered = matches!(&target, Target::Motion(name, ..) if ["%", "(", ")", "{", "}", "`", "n", "N"].contains(&name.as_str()));
                self.operate(
                    operator,
                    areas,
                    if block { Shape::Block } else { Shape::Chars },
                    register,
                    1,
                    wrap,
                    &heads,
                    keys,
                    view,
                    out,
                );
                self.numbered = false;
                self.goal = None;
                self.to_end = false;
            }
            Parsed::Command {
                count,
                register,
                name,
                arg,
            } => {
                if self.mode.is_visual() {
                    self.visual(count, register, &name, arg, keys, view, out);
                } else {
                    self.command(count, register, &name, arg, keys, view, out);
                }
                if self.mode == Mode::Normal
                    && ![
                        "m", "q", "v", "V", "<C-d>", "<C-u>", "<C-f>", "<C-b>", "<C-e>", "<C-y>",
                        "zz", "zt", "zb",
                    ]
                    .contains(&name.as_str())
                {
                    self.goal = None;
                    self.to_end = false;
                }
            }
        }
    }

    fn remember(
        &self,
        keys: Vec<String>,
        extent: Option<(Mode, usize, usize)>,
        shared: &mut Shared,
    ) {
        if !self.repeating {
            shared.last = Some(Repeat {
                keys,
                typed: None,
                extent,
            });
        }
    }

    fn travel(
        &mut self,
        name: &str,
        arg: Option<char>,
        count: Option<usize>,
        view: &mut View,
        out: &mut Vec<Effect>,
    ) {
        let jump = [
            "G", "gg", "n", "N", "*", "#", "g*", "g#", "%", "(", ")", "{", "}", "[[", "]]", "H",
            "M", "L", "'", "`",
        ]
        .contains(&name);
        if jump {
            out.push(Effect::Jumped);
        }
        let origin = self.cursors(view.buffer).last().copied().filter(|_| jump);
        let kept = (self.goal, self.to_end);
        if ![
            "j", "k", "<Up>", "<Down>", "gj", "gk", "$", "<End>", "<C-n>", "<C-p>", "<C-j>",
        ]
        .contains(&name)
        {
            self.goal = None;
            self.to_end = false;
        }
        if ["$", "<End>"].contains(&name) {
            self.goal = None;
            self.to_end = true;
        }
        if self.mode.is_visual() {
            for ix in 0..self.spans.len() {
                let head = self.spans[ix].head;
                let found = self.motion(name, arg, count, head, None, view, out);
                self.failed |= found.as_ref().is_none_or(|hit| {
                    [
                        "h", "l", "j", "k", "w", "b", "e", "ge", "W", "B", "E", "+", "-",
                    ]
                    .contains(&name)
                        && hit.at == head
                });
                if let Some(hit) = found {
                    let buffer = &*view.buffer;
                    let end = buffer.line_end(buffer.line_of(hit.at));
                    self.spans[ix].head = hit.at.min(if name == "$" && self.mode == Mode::Visual {
                        end
                    } else {
                        end.max(buffer.line_start(buffer.line_of(hit.at)))
                    });
                    if hit.at >= buffer.len() {
                        self.spans[ix].head = clamp(buffer, hit.at);
                    }
                    if let Some(from) = hit.from {
                        self.spans[ix].anchor = from;
                    }
                }
            }
            if let Some(origin) = origin {
                view.buffer.mark('\'', origin);
            }
            self.show(view.buffer);
            return;
        }
        let heads: Vec<usize> = view
            .buffer
            .selections
            .iter()
            .map(|selection| selection.head)
            .collect();
        let mut next = Vec::new();
        for head in heads {
            let found = self.motion(name, arg, count, head, None, view, out);
            if found.is_none() {
                (self.goal, self.to_end) = kept;
            }
            let stuck = [
                "h", "l", "j", "k", "w", "b", "e", "ge", "W", "B", "E", "+", "-", "<CR>", "}", "{",
            ]
            .contains(&name);
            self.failed |= found
                .as_ref()
                .is_none_or(|hit| stuck && clamp(view.buffer, hit.at) == head);
            if let Some(Hit {
                at,
                from: Some(from),
                ..
            }) = found
            {
                self.mode = Mode::Visual;
                self.spans = vec![Span {
                    anchor: from,
                    head: at,
                }];
                return self.show(view.buffer);
            }
            next.push(found.map_or(head, |hit| hit.at));
        }
        if let Some(origin) = origin.filter(|_| !self.failed) {
            view.buffer.mark('\'', origin);
        }
        self.carets(view, next);
    }

    fn motion(
        &mut self,
        name: &str,
        arg: Option<char>,
        count: Option<usize>,
        at: usize,
        operator: Option<Operator>,
        view: &mut View,
        out: &mut Vec<Effect>,
    ) -> Option<Hit> {
        let buffer = &*view.buffer;
        let times = count.unwrap_or(1);
        let line = buffer.line_of(at);
        let last = last_line(buffer);
        let (start, end) = (buffer.line_start(line), buffer.line_end(line));
        let lines = |line: usize| hit(first_text(buffer, line.min(last)), Reach::Lines);
        let repeat = |step: fn(&Buffer, usize, bool) -> usize, big: bool| {
            (0..times).fold(at, |at, _| step(buffer, at, big))
        };
        match name {
            "h" | "<Left>" | "<C-h>" => {
                if at == start && operator.is_some() {
                    return None;
                }
                hit(
                    (0..times).fold(
                        at,
                        |at, _| if at > start { buffer.previous(at) } else { at },
                    ),
                    Reach::Before,
                )
            }
            "l" | "<Right>" => {
                let stop = if operator.is_some() || self.mode.is_visual() {
                    end
                } else {
                    line_last(buffer, line)
                };
                hit(
                    (0..times).fold(at, |at, _| if at < stop { buffer.next(at) } else { at }),
                    Reach::Before,
                )
            }
            "<Space>" => hit(
                (0..times).fold(at, |at, _| {
                    if at >= line_last(buffer, buffer.line_of(at)) && operator.is_none() {
                        buffer
                            .line_start((buffer.line_of(at) + 1).min(last))
                            .max(at)
                    } else {
                        buffer.next(at)
                    }
                }),
                Reach::Before,
            ),
            "<BS>" => hit(
                (0..times).fold(at, |at, _| {
                    if at == buffer.line_start(buffer.line_of(at)) && at > 0 {
                        line_last(buffer, buffer.line_of(at) - 1)
                    } else {
                        buffer.previous(at)
                    }
                }),
                Reach::Before,
            ),
            "j" | "k" | "<Down>" | "<Up>" | "gj" | "gk" | "<C-n>" | "<C-p>" | "<C-j>" => {
                let down = ["j", "<Down>", "gj", "<C-n>", "<C-j>"].contains(&name);
                let goal = self.goal.unwrap_or(Self::resting(buffer, at));
                self.goal = Some(goal);
                let row = buffer.hidden.row(line);
                if operator.is_some() && (down && line >= last || !down && line == 0) {
                    return None;
                }
                let bottom = buffer.hidden.row(last);
                let row = if down {
                    (row + times).min(bottom)
                } else {
                    row.saturating_sub(times)
                };
                let line = buffer.hidden.line(row);
                let stop = if self.mode == Mode::Visual {
                    buffer.line_end(line)
                } else {
                    line_last(buffer, line)
                };
                let at = if self.to_end {
                    stop
                } else {
                    Self::at_column(buffer, line, goal).min(stop)
                };
                hit(at, Reach::Lines)
            }
            "0" | "<Home>" | "g0" => hit(start, Reach::Before),
            "^" | "g^" => hit(first_text(buffer, line), Reach::Before),
            "$" | "<End>" | "g$" => {
                let line = line + times - 1;
                if line > last && operator.is_some() {
                    return None;
                }
                let line = line.min(last);
                if operator.is_some() && empty(buffer, line) {
                    return hit(buffer.line_start(line), Reach::Before);
                }
                hit(
                    if self.mode == Mode::Visual {
                        buffer.line_end(line).min(buffer.previous(buffer.len()))
                    } else {
                        line_last(buffer, line)
                    },
                    Reach::Through,
                )
            }
            "g_" => {
                let line = (line + times - 1).min(last);
                let text = buffer.line(line);
                let trimmed = text.trim_end().len();
                hit(
                    buffer.line_start(line)
                        + text[..trimmed]
                            .char_indices()
                            .last()
                            .map_or(0, |(ix, _)| ix),
                    Reach::Through,
                )
            }
            "gm" | "gM" => hit(
                Self::at_column(buffer, line, buffer.slice(start..end).len_chars() / 2),
                Reach::Before,
            ),
            "|" => {
                self.goal = Some(times - 1);
                hit(
                    Self::at_column(buffer, line, times - 1).min(line_last(buffer, line)),
                    Reach::Before,
                )
            }
            "w" | "W" | "<S-Right>" | "<C-Right>" => {
                let big = name == "W" || name == "<C-Right>";
                let Some(operator) = operator else {
                    {
                        let (to, moved) = forward_word(buffer, at, big, times, false);
                        let to = clamp(buffer, to);
                        self.failed |= !moved;
                        return if moved || to > at {
                            hit(to, Reach::Before)
                        } else {
                            None
                        };
                    };
                };
                if operator == Operator::Change
                    && buffer.char_after(at).is_some_and(|c| !c.is_whitespace())
                {
                    let class = |at: usize| buffer.char_after(at).map_or(0, |c| kind(c, big));
                    let own = class(at);
                    let mut to = at;
                    while buffer.next(to) < buffer.len() && class(buffer.next(to)) == own {
                        to = buffer.next(to);
                    }
                    return hit(
                        (1..times).fold(to, |at, _| word_end(buffer, at, big)),
                        Reach::Through,
                    );
                }
                hit(forward_word(buffer, at, big, times, true).0, Reach::Before)
            }
            "b" | "B" | "<S-Left>" | "<C-Left>" => {
                if at == 0 && operator.is_some() {
                    return None;
                }
                hit(
                    repeat(word_back, name == "B" || name == "<C-Left>"),
                    Reach::Before,
                )
            }
            "e" | "E" => {
                let mut to = at;
                for _ in 0..times {
                    self.failed |= operator.is_none()
                        && buffer
                            .slice(buffer.next(to).min(buffer.len())..buffer.len())
                            .chars()
                            .all(char::is_whitespace);
                    to = word_end(buffer, to, name == "E");
                }
                hit(to, Reach::Through)
            }
            "ge" | "gE" => hit(repeat(end_back, name == "gE"), Reach::Through),
            "gg" | "<C-Home>" => lines(count.unwrap_or(1) - 1),
            "G" | "<C-End>" => lines(count.map_or(last, |count| count - 1)),
            "go" => hit(buffer.clip(times - 1), Reach::Before),
            "+" | "<CR>" | "<C-m>" => {
                if line + times > last {
                    None
                } else {
                    lines(line + times)
                }
            }
            "-" => {
                if times > line {
                    None
                } else {
                    lines(line.saturating_sub(times))
                }
            }
            "_" => lines(line + times - 1),
            "H" => lines((view.shown.start + times - 1).min(view.shown.end)),
            "L" => lines(
                view.shown
                    .end
                    .saturating_sub(times - 1)
                    .max(view.shown.start),
            ),
            "M" => lines((view.shown.start + view.shown.end) / 2),
            "{" | "}" => {
                let forward = name == "}";
                let to =
                    (0..times).fold(at, |at, _| paragraph(buffer, buffer.line_of(at), forward));
                if forward
                    && operator.is_some()
                    && buffer.line_of(to) == last
                    && !empty(buffer, last)
                {
                    return hit(buffer.line_end(last), Reach::Before);
                }
                hit(to, Reach::Before)
            }
            "(" | ")" => {
                let mut to = at;
                for _ in 0..times {
                    let starts = sentences(buffer, buffer.line_of(to));
                    to = if name == ")" {
                        match starts.iter().find(|start| **start > to) {
                            Some(next) => *next,
                            None if operator.is_some() => buffer.line_end(last),
                            None => line_last(buffer, last),
                        }
                    } else {
                        let mut line = buffer.line_of(to);
                        if line > 0
                            && !empty(buffer, line)
                            && empty(buffer, line - 1)
                            && to <= first_text(buffer, line)
                        {
                            to = buffer.line_start(line - 1);
                            continue;
                        }
                        while line > 0 && empty(buffer, line) && empty(buffer, line - 1) {
                            line -= 1;
                        }
                        let bound = if empty(buffer, line) {
                            buffer.line_start(line)
                        } else {
                            to
                        };
                        starts
                            .iter()
                            .rev()
                            .find(|start| **start < bound)
                            .copied()
                            .unwrap_or(0)
                    };
                }
                hit(to, Reach::Before)
            }
            "%" => {
                if let Some(percent) = count {
                    return lines((percent * (last + 1)).div_ceil(100).saturating_sub(1));
                }
                let from = at
                    + buffer
                        .slice(at..end)
                        .to_string()
                        .find(|c: char| "()[]{}".contains(c))?;
                let (open, close) =
                    [('(', ')'), ('[', ']'), ('{', '}')]
                        .into_iter()
                        .find(|pair| {
                            buffer
                                .char_after(from)
                                .is_some_and(|c| c == pair.0 || c == pair.1)
                        })?;
                let (a, b) = enclosing(buffer, from, open, close)?;
                hit(if a == from { b } else { a }, Reach::Through)
            }
            "[(" | "[{" | "])" | "]}" => {
                let (open, close) = if name.ends_with(['(', ')']) {
                    ('(', ')')
                } else {
                    ('{', '}')
                };
                let mut place = at;
                for _ in 0..times {
                    let inner = buffer.char_after(place)
                        == Some(if name.starts_with('[') { open } else { close });
                    let start = buffer.rope.byte_to_char(place);
                    let from = if buffer.char_after(place) == Some(open) && !inner {
                        place
                    } else {
                        match_back(buffer, start, open, close)?
                    };
                    let (a, b) = enclosing(buffer, from, open, close)?;
                    place = if name.starts_with('[') { a } else { b };
                }
                hit(place, Reach::Before)
            }
            "[[" | "]]" | "[]" | "][" => {
                let forward = name.starts_with(']');
                let mark = if ["[[", "]]"].contains(&name) {
                    '{'
                } else {
                    '}'
                };
                let mut now = line;
                for _ in 0..times {
                    let found = if forward {
                        (now + 1..=last)
                            .find(|line| buffer.char_after(buffer.line_start(*line)) == Some(mark))
                    } else {
                        (0..now)
                            .rev()
                            .find(|line| buffer.char_after(buffer.line_start(*line)) == Some(mark))
                    };
                    now = found.unwrap_or(if forward { last } else { 0 });
                }
                hit(buffer.line_start(now), Reach::Before)
            }
            "[c" | "]c" | "[m" | "]m" => {
                let places: Vec<usize> = if name.ends_with('c') {
                    view.hunks.iter().map(|hunk| hunk.start.min(last)).collect()
                } else {
                    buffer
                        .syntax
                        .functions(&buffer.rope)
                        .into_iter()
                        .map(|at| buffer.line_of(at))
                        .collect()
                };
                let found = if name.starts_with(']') {
                    places.iter().filter(|place| **place > line).nth(times - 1)
                } else {
                    places
                        .iter()
                        .rev()
                        .filter(|place| **place < line)
                        .nth(times - 1)
                };
                lines(*found?)
            }
            "f" | "F" | "t" | "T" | ";" | "," => {
                let (name, wanted, again) = match (name, arg) {
                    (";" | ",", _) => {
                        let (kind, c) = view.shared.find?;
                        let flipped = if kind.is_lowercase() {
                            kind.to_ascii_uppercase()
                        } else {
                            kind.to_ascii_lowercase()
                        };
                        (if name == ";" { kind } else { flipped }, c, true)
                    }
                    (_, Some(c)) => {
                        let kind = name.chars().next()?;
                        view.shared.find = Some((kind, c));
                        (kind, c, false)
                    }
                    _ => return None,
                };
                let text = buffer.line(line);
                let offset = at - start;
                let places: Vec<usize> = text
                    .char_indices()
                    .filter(|(_, c)| *c == wanted)
                    .map(|(ix, _)| ix)
                    .collect();
                let till = name == 't' || name == 'T';
                let skip = |place: usize| {
                    again
                        && till
                        && times == 1
                        && if name == 't' {
                            start + place == buffer.next(at)
                        } else {
                            buffer.next(start + place) == at
                        }
                };
                let found = if name.is_lowercase() {
                    places
                        .into_iter()
                        .filter(|place| *place > offset && !skip(*place))
                        .nth(times - 1)
                } else {
                    places
                        .into_iter()
                        .rev()
                        .filter(|place| *place < offset && !skip(*place))
                        .nth(times - 1)
                }?;
                let at = start + found;
                match name {
                    'f' => hit(at, Reach::Through),
                    't' => hit(buffer.previous(at), Reach::Through),
                    'T' => hit(buffer.next(at), Reach::Before),
                    _ => hit(at, Reach::Before),
                }
            }
            "'" | "`" | "g'" | "g`" => {
                let mark = arg?;
                let line_only = name.ends_with('\'');
                let place = match mark {
                    '\'' | '`' => buffer.marked('\'').unwrap_or(0),
                    '<' | '>' => {
                        let (mode, spans) = self.previous.as_ref()?;
                        let mut spots: Vec<_> = spans.clone();
                        spots.sort();
                        let (line, column) = if mark == '<' {
                            *spots.first()?
                        } else {
                            *spots.last()?
                        };
                        if *mode == Mode::Lines {
                            if mark == '<' {
                                buffer.line_start(line.min(last))
                            } else {
                                line_last(buffer, line.min(last))
                            }
                        } else {
                            (buffer.line_start(line.min(last)) + column).min(buffer.len())
                        }
                    }
                    mark if mark.is_ascii_uppercase() => {
                        out.push(Effect::GlobalMark(mark));
                        return None;
                    }
                    mark => match buffer.marked(mark) {
                        Some(place) => place,
                        None => {
                            out.push(Effect::Say(format!("Mark {mark} is not set"), true));
                            return None;
                        }
                    },
                };
                if line_only {
                    lines(buffer.line_of(place))
                } else {
                    hit(clamp(buffer, place), Reach::Before)
                }
            }
            "*" | "#" | "g*" | "g#" => {
                let text = buffer.line(line);
                let offset = at - start;
                let from = text[offset..]
                    .char_indices()
                    .find(|(_, c)| kind(*c, false) == 1)
                    .or_else(|| {
                        text[offset..]
                            .char_indices()
                            .find(|(_, c)| !c.is_whitespace())
                    })
                    .map(|(ix, _)| start + offset + ix)?;
                let range = word_object(buffer, from, false, false, 1);
                let word = buffer.slice(range.clone()).to_string();
                let escaped: String = word
                    .chars()
                    .flat_map(|c| {
                        if "\\/.*[]^$~".contains(c) {
                            vec!['\\', c]
                        } else {
                            vec![c]
                        }
                    })
                    .collect();
                let whole = !name.starts_with('g') && word.chars().all(|c| kind(c, false) == 1);
                let forward = name.ends_with('*');
                view.shared.search = Some(Search {
                    source: if whole {
                        format!("\\<{escaped}\\>")
                    } else {
                        escaped
                    },
                    forward,
                    offset: String::new(),
                });
                view.shared.highlight = true;
                self.again(true, times, range.start, operator, view, out)
            }
            "n" | "N" => self.again(name == "n", times, at, operator, view, out),
            "gn" | "gN" => {
                let search = view.shared.search.clone()?;
                let pattern = compile(&search.source, view.smartcase).ok()?;
                let all = find_all(buffer, &pattern, usize::MAX);
                let found = if name == "gn" {
                    all.iter().find(|range| range.end > at).or(all.first())
                } else {
                    all.iter()
                        .rev()
                        .find(|range| range.start <= at)
                        .or(all.last())
                }?;
                Some(Hit {
                    at: buffer.previous(found.end).max(found.start),
                    reach: Reach::Through,
                    from: Some(found.start),
                })
            }
            _ => None,
        }
    }

    fn again(
        &mut self,
        same: bool,
        count: usize,
        at: usize,
        operator: Option<Operator>,
        view: &mut View,
        out: &mut Vec<Effect>,
    ) -> Option<Hit> {
        let Some(search) = view.shared.search.clone() else {
            out.push(Effect::Say(
                "Nothing searched yet. Press / to search".into(),
                true,
            ));
            return None;
        };
        view.shared.highlight = true;
        let pattern = match compile(&search.source, view.smartcase) {
            Ok(pattern) => pattern,
            Err(error) => {
                out.push(Effect::Say(error, true));
                return None;
            }
        };
        let forward = search.forward == same;
        let Some((range, wrapped)) = seek(view.buffer, &pattern, at, forward, count) else {
            out.push(Effect::Say(format!("Not found: {}", search.source), true));
            return None;
        };
        if wrapped && operator.is_none() {
            out.push(Effect::Say(
                if forward {
                    "Search continued from the top"
                } else {
                    "Search continued from the bottom"
                }
                .into(),
                false,
            ));
        }
        let buffer = &*view.buffer;
        let line = buffer.line_of(range.start);
        match search.offset.as_str() {
            "" => hit(range.start, Reach::Before),
            "e" => hit(buffer.previous(range.end).max(range.start), Reach::Through),
            offset => {
                let by: isize = match offset {
                    "+" => 1,
                    "-" => -1,
                    offset => offset.parse().unwrap_or(0),
                };
                hit(
                    first_text(
                        buffer,
                        line.saturating_add_signed(by).min(last_line(buffer)),
                    ),
                    Reach::Lines,
                )
            }
        }
    }

    fn area(
        &mut self,
        target: &Target,
        at: usize,
        count: Option<usize>,
        operator: Operator,
        view: &mut View,
        out: &mut Vec<Effect>,
    ) -> Option<Area> {
        let times = count.unwrap_or(1);
        match target {
            Target::Lines => {
                let buffer = &*view.buffer;
                let line = buffer.line_of(at);
                let last = last_line(buffer);
                if times > 1 && line == last {
                    return None;
                }
                let end = buffer
                    .hidden
                    .containing(line + 1)
                    .filter(|hidden| hidden.start == line + 1)
                    .map_or(line, |hidden| hidden.end - 1);
                let to = (end + times - 1).min(last);
                Some(Area {
                    range: buffer.line_start(line)..buffer.line_end(to),
                    lines: true,
                })
            }
            Target::Object(around, name) => {
                object(view, at..at, *around, *name, times).map(|area| {
                    if *around {
                        Self::widened(area, operator, view.buffer)
                    } else {
                        area
                    }
                })
            }
            Target::Search(_) => None,
            Target::Motion(name, arg, force) => {
                self.goal = None;
                self.to_end = false;
                let found = self.motion(name, *arg, count, at, Some(operator), view, out);
                self.goal = None;
                let found = found?;
                let area = self.reach(at, found, *force, view.buffer)?;
                Some(if force.is_none() {
                    Self::widened(area, operator, view.buffer)
                } else {
                    area
                })
            }
        }
    }

    fn widened(area: Area, operator: Operator, buffer: &Buffer) -> Area {
        let (first, last) = (
            buffer.line_of(area.range.start),
            buffer.line_of(area.range.end),
        );
        let blank = |range: Range<usize>| buffer.slice(range).chars().all(char::is_whitespace);
        if operator == Operator::Delete
            && !area.lines
            && last > first
            && blank(buffer.line_start(first)..area.range.start)
            && blank(area.range.end..buffer.line_end(last))
        {
            return Area {
                range: buffer.line_start(first)..buffer.line_end(last),
                lines: true,
            };
        }
        area
    }

    fn reach(&self, at: usize, found: Hit, force: Option<Shape>, buffer: &Buffer) -> Option<Area> {
        let from = found.from.unwrap_or(at);
        let (start, mut end) = (from.min(found.at), from.max(found.at));
        let mut reach = found.reach;
        match force {
            Some(Shape::Lines) => reach = Reach::Lines,
            Some(Shape::Chars) => {
                reach = if reach == Reach::Before {
                    Reach::Through
                } else {
                    Reach::Before
                }
            }
            Some(Shape::Block) => {
                reach = if reach == Reach::Lines {
                    Reach::Through
                } else {
                    reach
                }
            }
            None => {}
        }
        if reach == Reach::Lines {
            return Some(Area {
                range: buffer.line_start(buffer.line_of(start))
                    ..buffer.line_end(buffer.line_of(end)),
                lines: true,
            });
        }
        if reach == Reach::Through {
            end = buffer.next(end);
        } else if force.is_none()
            && end > start
            && buffer.line_of(end) > buffer.line_of(start)
            && end == buffer.line_start(buffer.line_of(end))
        {
            let first = buffer.line_of(start);
            let lead = buffer
                .slice(buffer.line_start(first)..start)
                .chars()
                .all(char::is_whitespace);
            end -= 1;
            if lead {
                return Some(Area {
                    range: buffer.line_start(first)..buffer.line_end(buffer.line_of(end)),
                    lines: true,
                });
            }
        }
        Some(Area {
            range: start..end,
            lines: false,
        })
    }

    fn store(
        &self,
        name: Option<char>,
        register: Register,
        removed: bool,
        view: &mut View,
        out: &mut Vec<Effect>,
    ) {
        let shared = &mut *view.shared;
        if name == Some('_') {
            return;
        }
        let text = register.text();
        if text.is_empty() {
            return;
        }
        let whole = register.shape == Shape::Lines;
        match name.filter(|name| *name != '"') {
            Some('+' | '*') => out.push(Effect::Clip(text.clone(), whole)),
            Some(name) if name.is_ascii_uppercase() => {
                let known = shared
                    .registers
                    .entry(name.to_ascii_lowercase())
                    .or_default();
                let mut old = known.text();
                if (whole || known.shape == Shape::Lines) && !old.is_empty() && !old.ends_with('\n')
                {
                    old.push('\n');
                }
                let mut joined = old + &text;
                let shape = if whole || known.shape == Shape::Lines {
                    Shape::Lines
                } else {
                    Shape::Chars
                };
                if shape == Shape::Lines && !joined.ends_with('\n') {
                    joined.push('\n');
                }
                *known = Register {
                    parts: vec![joined],
                    shape,
                };
            }
            Some(name) => {
                shared.registers.insert(name, register.clone());
            }
            None if removed => {
                if whole || text.contains('\n') || self.numbered {
                    for ix in (b'1'..b'9').rev() {
                        if let Some(old) = shared.registers.get(&(ix as char)).cloned() {
                            shared.registers.insert((ix + 1) as char, old);
                        }
                    }
                    shared.registers.insert('1', register.clone());
                } else {
                    shared.registers.insert('-', register.clone());
                }
            }
            None => {
                shared.registers.insert('0', register.clone());
            }
        }
        if !matches!(name, Some('+' | '*'))
            && (view.clipboard == Clipboard::Always
                || view.clipboard == Clipboard::Yank && !removed && name.is_none())
        {
            out.push(Effect::Clip(text, whole));
        }
        shared.registers.insert('"', register);
    }

    fn read(&self, name: Option<char>, view: &View) -> Option<Register> {
        let outside = |text: &str| Register {
            parts: vec![text.to_string()],
            shape: if text.ends_with('\n') && text.len() > 1 {
                Shape::Lines
            } else {
                Shape::Chars
            },
        };
        let shared = &*view.shared;
        match name {
            Some('+' | '*') => view.clip.as_deref().map(|text| {
                shared
                    .registers
                    .get(&'"')
                    .filter(|own| own.text() == text)
                    .cloned()
                    .unwrap_or_else(|| outside(text))
            }),
            Some('/') => shared.search.as_ref().map(|search| outside(&search.source)),
            Some(':') => Some(outside(&shared.last_command)),
            Some('.') => Some(outside(&shared.last_insert)),
            Some('%') => view
                .path
                .as_ref()
                .map(|path| outside(&path.to_string_lossy())),
            Some(name) if name != '"' => shared.registers.get(&name.to_ascii_lowercase()).cloned(),
            _ => {
                let own = shared.registers.get(&'"').cloned();
                match view
                    .clip
                    .as_deref()
                    .filter(|_| view.clipboard != Clipboard::Never)
                {
                    Some(text)
                        if own.as_ref().is_none_or(|own| own.text() != text)
                            && !shared.registers.get(&'0').is_some_and(|yanked| {
                                yanked.text() == text && view.clipboard == Clipboard::Yank
                            }) =>
                    {
                        Some(outside(text))
                    }
                    _ => own,
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn operate(
        &mut self,
        operator: Operator,
        areas: Vec<Area>,
        shape: Shape,
        register: Option<char>,
        count: usize,
        wrap: Option<String>,
        heads: &[usize],
        keys: Vec<String>,
        view: &mut View,
        out: &mut Vec<Effect>,
    ) {
        let whole = areas.iter().all(|area| area.lines);
        let buffer = &mut *view.buffer;
        let taken = |buffer: &Buffer| Register {
            parts: areas
                .iter()
                .map(|area| {
                    let text = buffer.slice(area.range.clone()).to_string();
                    if whole { text + "\n" } else { text }
                })
                .collect(),
            shape: if whole { Shape::Lines } else { shape },
        };
        let first = areas.first().map_or(0, |area| area.range.start);
        if !self.repeating {
            let visual = self.mode.is_visual();
            self.origin = areas
                .iter()
                .enumerate()
                .map(|(ix, area)| {
                    Selection::caret(
                        heads
                            .get(ix)
                            .copied()
                            .filter(|head| {
                                !visual
                                    && area.lines
                                    && buffer.line_of(*head) == buffer.line_of(area.range.start)
                            })
                            .unwrap_or(area.range.start),
                    )
                })
                .collect();
        }
        let shifted = |edits: &[(Range<usize>, String)], at: usize| {
            edits
                .iter()
                .filter(|(range, _)| range.end <= at && range.start < at)
                .fold(at as isize, |at, (range, text)| {
                    at + text.len() as isize - range.len() as isize
                })
                .max(0) as usize
        };
        match operator {
            Operator::Yank => {
                let register_text = taken(buffer);
                let flash = areas.iter().map(|area| area.range.clone()).collect();
                buffer.mark('[', first);
                buffer.mark(']', areas.last().map_or(0, |area| area.range.end));
                let next: Vec<usize> = if shape == Shape::Block {
                    vec![first]
                } else {
                    areas
                        .iter()
                        .enumerate()
                        .map(|(ix, area)| {
                            let head = heads.get(ix).copied().unwrap_or(area.range.start);
                            if !area.lines
                                || self.mode.is_visual()
                                || keys.len() > 2
                                    && ["i", "a"].contains(&keys[keys.len() - 2].as_str())
                            {
                                return area.range.start;
                            }
                            Self::at_column(
                                buffer,
                                buffer.line_of(area.range.start),
                                Self::column(buffer, head),
                            )
                        })
                        .collect()
                };
                let many = register_text.text().matches('\n').count();
                self.store(register, register_text, false, view, out);
                out.push(Effect::Flash(flash));
                if many > 2 {
                    out.push(Effect::Say(format!("{many} lines copied"), false));
                }
                self.leave_visual(view.buffer);
                self.carets(view, next);
            }
            Operator::Delete | Operator::Change => {
                let removed = taken(buffer);
                let change = operator == Operator::Change;
                let mut edits: Vec<(Range<usize>, String)> = Vec::new();
                for area in &areas {
                    if !area.lines {
                        let end = if area.range.end == buffer.len()
                            && buffer.char_before(area.range.end) == Some('\n')
                        {
                            area.range.end - 1
                        } else {
                            area.range.end
                        };
                        edits.push((area.range.start.min(end)..end, String::new()));
                        continue;
                    }
                    let (from, to) = (
                        buffer.line_of(area.range.start),
                        buffer.line_of(area.range.end),
                    );
                    if change {
                        let indent = buffer
                            .line(from)
                            .chars()
                            .take_while(|c| c.is_whitespace())
                            .collect::<String>();
                        edits.push((area.range.clone(), indent));
                    } else if to + 1 < buffer.line_count() {
                        edits.push((
                            buffer.line_start(from)..buffer.line_start(to + 1),
                            String::new(),
                        ));
                    } else {
                        edits.push((
                            buffer.line_start(from).saturating_sub(1)..area.range.end,
                            String::new(),
                        ));
                    }
                }
                let lines = removed.text().matches('\n').count();
                let extent = self.extent(buffer);
                self.store(register, removed, true, view, out);
                let buffer = &mut *view.buffer;
                let history = buffer.history();
                let places: Vec<usize> = edits
                    .iter()
                    .map(|(range, text)| shifted(&edits, range.start) + text.len())
                    .collect();
                let before: Vec<Selection> =
                    heads.iter().map(|head| Selection::caret(*head)).collect();
                if !before.is_empty() && !self.mode.is_visual() {
                    buffer.selections = before;
                }
                buffer.edit(
                    edits,
                    Some(places.iter().map(|at| Selection::caret(*at)).collect()),
                    false,
                );
                buffer.mark('.', places[0]);
                let visual = self.mode;
                self.leave_visual(buffer);
                if change {
                    if shape == Shape::Block {
                        self.enter_insert(view, places, 1, keys, false);
                        self.session
                            .iter_mut()
                            .for_each(|session| session.block = true);
                    } else {
                        self.enter_insert(view, places, 1, keys, false);
                    }
                    if let Some(session) = &mut self.session {
                        session.from = history;
                        session.indented = whole;
                        session.extent = visual.is_visual().then_some(extent).flatten();
                    }
                    return;
                }
                let next: Vec<usize> = if shape == Shape::Block {
                    vec![places[0]]
                } else if whole {
                    places
                        .iter()
                        .map(|at| first_text(buffer, buffer.line_of(*at).min(last_line(buffer))))
                        .collect()
                } else {
                    places
                };
                if lines > 2 {
                    out.push(Effect::Say(format!("{lines} lines deleted"), false));
                }
                self.carets(view, next);
            }
            Operator::Right | Operator::Left => {
                self.origin = vec![Selection::caret(first)];
                let tabs = buffer.indent.starts_with('\t');
                let unit = if tabs { TAB } else { buffer.indent.len() };
                let mut edits = Vec::new();
                for area in &areas {
                    for line in buffer.line_of(area.range.start)..=buffer.line_of(area.range.end) {
                        let (start, text) = (buffer.line_start(line), buffer.line(line));
                        let old = text.len() - text.trim_start_matches([' ', '\t']).len();
                        if text.is_empty() {
                            continue;
                        }
                        let wide = Self::column(buffer, start + old);
                        let next = if operator == Operator::Right {
                            wide + unit * count
                        } else {
                            wide.saturating_sub(unit * count)
                        };
                        if next == wide {
                            continue;
                        }
                        edits.push((
                            start..start + old,
                            if tabs {
                                "\t".repeat(next / TAB) + &" ".repeat(next % TAB)
                            } else {
                                " ".repeat(next)
                            },
                        ));
                    }
                }
                let rows: Vec<usize> = areas
                    .iter()
                    .map(|area| buffer.line_of(area.range.start))
                    .collect();
                buffer.edit(edits, None, false);
                let next: Vec<usize> = rows
                    .into_iter()
                    .map(|line| first_text(buffer, line))
                    .collect();
                self.leave_visual(view.buffer);
                self.carets(view, next);
            }
            Operator::Indent => {
                let mut edits = Vec::new();
                for area in &areas {
                    let first = buffer.line_of(area.range.start);
                    let mut above = (0..first)
                        .rev()
                        .map(|line| buffer.line(line))
                        .find(|text| !text.trim().is_empty());
                    for line in first..=buffer.line_of(area.range.end) {
                        let text = buffer.line(line);
                        let trimmed = text.trim();
                        let wanted = if trimmed.is_empty() {
                            String::new()
                        } else {
                            deeper(above.as_deref(), trimmed, &buffer.indent)
                        };
                        let old = text.len() - text.trim_start().len();
                        if text[..old] != wanted {
                            edits.push((
                                buffer.line_start(line)..buffer.line_start(line) + old,
                                wanted.clone(),
                            ));
                        }
                        if !trimmed.is_empty() {
                            above = Some(wanted + trimmed);
                        }
                    }
                }
                let rows: Vec<usize> = areas
                    .iter()
                    .map(|area| buffer.line_of(area.range.start))
                    .collect();
                buffer.edit(edits, None, false);
                let next: Vec<usize> = rows
                    .into_iter()
                    .map(|line| first_text(buffer, line))
                    .collect();
                self.leave_visual(view.buffer);
                self.carets(view, next);
            }
            Operator::Lower | Operator::Upper | Operator::Swap => {
                let edits = areas.iter().map(|area| {
                    let text = buffer.slice(area.range.clone()).to_string();
                    let new = match operator {
                        Operator::Lower => text.to_lowercase(),
                        Operator::Upper => text.to_uppercase(),
                        _ => swapped(&text),
                    };
                    (area.range.clone(), new)
                });
                let edits: Vec<_> = edits.collect();
                let visual = self.mode.is_visual();
                let next: Vec<usize> = if shape == Shape::Block {
                    vec![first]
                } else {
                    areas
                        .iter()
                        .enumerate()
                        .map(|(ix, area)| {
                            let head = heads.get(ix).copied().unwrap_or(area.range.start);
                            if area.lines
                                && !visual
                                && buffer.line_of(head) == buffer.line_of(area.range.start)
                            {
                                first_text(buffer, buffer.line_of(head)).min(head)
                            } else {
                                area.range.start
                            }
                        })
                        .collect()
                };
                buffer.edit(edits, None, false);
                self.leave_visual(view.buffer);
                self.carets(view, next);
            }
            Operator::Comment => {
                let visual = self.mode.is_visual();
                for area in &areas {
                    let (from, to) = (
                        buffer.line_of(area.range.start),
                        buffer.line_of(area.range.end),
                    );
                    out.push(Effect::Comment(from..to + 1));
                }
                let next: Vec<usize> = areas
                    .iter()
                    .enumerate()
                    .map(|(ix, area)| {
                        if visual || !area.lines {
                            area.range.start
                        } else {
                            heads
                                .get(ix)
                                .copied()
                                .unwrap_or(area.range.start)
                                .min(area.range.end)
                                .max(area.range.start)
                        }
                    })
                    .collect();
                self.leave_visual(view.buffer);
                self.carets(view, next);
            }
            Operator::Wrap => {
                let edits: Vec<_> = areas
                    .iter()
                    .map(|area| {
                        let range = buffer.line_start(buffer.line_of(area.range.start))
                            ..buffer.line_end(buffer.line_of(area.range.end));
                        let text = wrapped(&buffer.slice(range.clone()).to_string(), 80);
                        (range, text)
                    })
                    .collect();
                let next: Vec<usize> = edits.iter().map(|(range, _)| range.start).collect();
                buffer.edit(edits, None, false);
                self.leave_visual(view.buffer);
                self.carets(view, next);
            }
            Operator::Surround => {
                let Some((open, close)) = wrap.as_deref().and_then(surrounding) else {
                    return;
                };
                let mut edits = Vec::new();
                for area in &areas {
                    let range = if area.lines {
                        let (from, to) = (
                            buffer.line_of(area.range.start),
                            buffer.line_of(area.range.end),
                        );
                        if self.mode == Mode::Lines {
                            let indent: String = buffer
                                .line(from)
                                .chars()
                                .take_while(|c| c.is_whitespace())
                                .collect();
                            edits.push((
                                area.range.start..area.range.start,
                                format!("{indent}{}\n", open.trim_end()),
                            ));
                            edits.push((
                                area.range.end..area.range.end,
                                format!("\n{indent}{}", close.trim_start()),
                            ));
                            continue;
                        }
                        let text = buffer.line(to);
                        first_text(buffer, from)..buffer.line_start(to) + text.trim_end().len()
                    } else if self.mode.is_visual() || shape == Shape::Block {
                        area.range.clone()
                    } else {
                        let text = buffer.slice(area.range.clone()).to_string();
                        area.range.start..area.range.start + text.trim_end().len()
                    };
                    edits.push((range.start..range.start, open.clone()));
                    edits.push((range.end..range.end, close.clone()));
                }
                buffer.edit(edits, None, false);
                self.leave_visual(view.buffer);
                self.carets(
                    view,
                    areas
                        .iter()
                        .map(|area| area.range.start)
                        .collect::<Vec<_>>(),
                );
            }
        }
    }

    fn extent(&self, buffer: &Buffer) -> Option<(Mode, usize, usize)> {
        let span = self.spans.first().filter(|_| self.mode.is_visual())?;
        let (a, b) = (span.anchor.min(span.head), span.anchor.max(span.head));
        let lines = buffer.line_of(b) - buffer.line_of(a);
        let columns = match self.mode {
            Mode::Block if self.to_end => usize::MAX,
            Mode::Block => Self::column(buffer, span.anchor)
                .abs_diff(self.goal.unwrap_or(Self::column(buffer, span.head))),
            _ if lines == 0 => Self::column(buffer, b) - Self::column(buffer, a),
            _ => Self::column(buffer, b),
        };
        Some((self.mode, lines, columns))
    }

    #[allow(clippy::too_many_arguments)]
    fn visual(
        &mut self,
        count: Option<usize>,
        register: Option<char>,
        name: &str,
        arg: Option<String>,
        keys: Vec<String>,
        view: &mut View,
        out: &mut Vec<Effect>,
    ) {
        let times = count.unwrap_or(1);
        let mode = self.mode;
        let change = [
            "d", "x", "c", "s", "r", "p", "P", "u", "U", "~", "J", "gJ", ">", "<", "=", "gu", "gU",
            "g~", "gc", "gq", "gw", "I", "A", "X", "D", "C", "R", "S", "<C-a>", "<C-x>", "g<C-a>",
            "g<C-x>", "<Del>", "<BS>",
        ]
        .contains(&name);
        if change && view.readonly {
            return out.push(Effect::Say("This file is read only".into(), true));
        }
        let extent = self.extent(view.buffer);
        if change {
            self.remember(keys.clone(), extent, view.shared);
        }
        let buffer = &*view.buffer;
        let areas = |this: &Self, lines: bool| -> Vec<Area> {
            if this.mode == Mode::Block && !lines {
                return this
                    .block(buffer)
                    .into_iter()
                    .map(|range| Area {
                        range,
                        lines: false,
                    })
                    .collect();
            }
            this.spans
                .iter()
                .map(|span| {
                    let (a, b) = (span.anchor.min(span.head), span.anchor.max(span.head));
                    if lines || this.mode == Mode::Lines {
                        return Area {
                            range: buffer.line_start(buffer.line_of(a))
                                ..buffer.line_end(buffer.line_of(b)),
                            lines: true,
                        };
                    }
                    Area {
                        range: a..buffer.next(b).min(buffer.len()),
                        lines: false,
                    }
                })
                .collect()
        };
        let shape = if mode == Mode::Block {
            Shape::Block
        } else {
            Shape::Chars
        };
        let heads: Vec<usize> = self.spans.iter().map(|span| span.head).collect();
        let operator = match name {
            "d" | "x" | "<Del>" | "<BS>" => Some((Operator::Delete, false)),
            "X" | "D" if mode != Mode::Block => Some((Operator::Delete, true)),
            "D" | "X" => {
                self.to_end = name == "D" || self.to_end;
                Some((Operator::Delete, name == "X"))
            }
            "c" | "s" => Some((Operator::Change, false)),
            "C" if mode == Mode::Block => {
                self.to_end = true;
                Some((Operator::Change, false))
            }
            "C" | "R" => Some((Operator::Change, true)),
            "y" => Some((Operator::Yank, false)),
            "Y" => Some((Operator::Yank, true)),
            ">" => Some((Operator::Right, true)),
            "<" => Some((Operator::Left, true)),
            "=" => Some((Operator::Indent, true)),
            "u" | "gu" => Some((Operator::Lower, false)),
            "U" | "gU" => Some((Operator::Upper, false)),
            "~" | "g~" => Some((Operator::Swap, false)),
            "gc" => Some((Operator::Comment, true)),
            "gq" | "gw" => Some((Operator::Wrap, true)),
            "S" => Some((Operator::Surround, false)),
            _ => None,
        };
        if let Some((operator, lines)) = operator {
            let areas = areas(self, lines);
            let shape = if lines { Shape::Chars } else { shape };
            return self.operate(
                operator, areas, shape, register, times, arg, &heads, keys, view, out,
            );
        }
        match name {
            "<Esc>" | "<C-c>" | "<C-[>" => {
                if name == "<C-c>" {
                    let text: Vec<String> = areas(self, false)
                        .iter()
                        .map(|area| {
                            buffer.slice(area.range.clone()).to_string()
                                + if area.lines { "\n" } else { "" }
                        })
                        .collect();
                    out.push(Effect::Clip(
                        text.join(if mode == Mode::Lines { "" } else { "\n" }),
                        mode == Mode::Lines,
                    ));
                }
                let many = self.spans.len() > 1;
                let heads: Vec<usize> = self.spans.iter().map(|span| span.head).collect();
                self.leave_visual(view.buffer);
                self.carets(view, heads);
                if many && name == "<C-c>" {
                    self.carets(view, heads_last(view.buffer));
                }
            }
            "v" | "V" | "<C-v>" | "<C-q>" => {
                let wanted = match name {
                    "v" => Mode::Visual,
                    "V" => Mode::Lines,
                    _ => Mode::Block,
                };
                if wanted == mode {
                    self.leave_visual(view.buffer);
                    return self.carets(view, heads);
                }
                self.mode = wanted;
                self.show(view.buffer);
            }
            "o" => {
                self.spans
                    .iter_mut()
                    .for_each(|span| std::mem::swap(&mut span.anchor, &mut span.head));
                self.goal = None;
                self.show(view.buffer);
            }
            "O" => {
                for span in &mut self.spans {
                    if mode == Mode::Block {
                        let (x, y) = (
                            Self::column(view.buffer, span.anchor),
                            Self::column(view.buffer, span.head),
                        );
                        let (a, b) = (
                            view.buffer.line_of(span.anchor),
                            view.buffer.line_of(span.head),
                        );
                        *span = Span {
                            anchor: Self::at_column(view.buffer, a, y),
                            head: Self::at_column(view.buffer, b, x),
                        };
                    } else {
                        std::mem::swap(&mut span.anchor, &mut span.head);
                    }
                }
                self.goal = None;
                self.show(view.buffer);
            }
            "gv" => self.restore(view),
            "r" => {
                let with = arg.unwrap_or_default();
                let areas = areas(self, false);
                let next = areas[0].range.start;
                let edits = areas
                    .iter()
                    .map(|area| {
                        (
                            area.range.clone(),
                            buffer
                                .slice(area.range.clone())
                                .chars()
                                .map(|c| {
                                    if c == '\n' {
                                        "\n".to_string()
                                    } else {
                                        with.clone()
                                    }
                                })
                                .collect(),
                        )
                    })
                    .collect();
                view.buffer.edit(edits, None, false);
                self.leave_visual(view.buffer);
                self.carets(view, [next]);
            }
            "J" | "gJ" => {
                let rows: Vec<(usize, usize)> = self
                    .spans
                    .iter()
                    .map(|span| {
                        (
                            buffer.line_of(span.anchor.min(span.head)),
                            buffer.line_of(span.anchor.max(span.head)),
                        )
                    })
                    .collect();
                self.leave_visual(view.buffer);
                let first = rows
                    .first()
                    .map_or(0, |(from, _)| view.buffer.line_start(*from));
                self.carets(view, [first]);
                self.join(
                    rows.into_iter()
                        .map(|(from, to)| (from, (to - from).max(1)))
                        .collect(),
                    name == "J",
                    view,
                );
            }
            "p" | "P" => {
                let Some(text) = self.read(register, view) else {
                    return;
                };
                let areas = areas(self, false);
                let removed = Register {
                    parts: areas
                        .iter()
                        .map(|area| {
                            view.buffer.slice(area.range.clone()).to_string()
                                + if area.lines { "\n" } else { "" }
                        })
                        .collect(),
                    shape: if mode == Mode::Lines {
                        Shape::Lines
                    } else {
                        shape
                    },
                };
                let whole = mode == Mode::Lines;
                let mut edits = Vec::new();
                let count = areas.len();
                for (ix, area) in areas.iter().enumerate() {
                    let part = if text.parts.len() == count && count > 1 {
                        text.parts[ix].clone()
                    } else {
                        text.text()
                    };
                    let part = part.repeat(times);
                    let part = match (whole, text.shape == Shape::Lines) {
                        (true, _) => part.strip_suffix('\n').unwrap_or(&part).to_string(),
                        (false, true) => format!("\n{part}"),
                        (false, false) => part,
                    };
                    edits.push((
                        area.range.clone(),
                        if mode == Mode::Block
                            && ix > 0
                            && text.parts.len() != count
                            && text.shape != Shape::Chars
                        {
                            String::new()
                        } else {
                            part
                        },
                    ));
                }
                let first = areas[0].range.start;
                self.origin = vec![Selection::caret(first)];
                let long = edits[0].1.len();
                view.buffer.edit(edits, None, false);
                if name == "p" {
                    self.store(None, removed, true, view, out);
                }
                self.leave_visual(view.buffer);
                let at = if whole || text.shape == Shape::Lines {
                    first_text(view.buffer, view.buffer.line_of(first + (!whole) as usize))
                } else if text.text().contains('\n') {
                    first
                } else {
                    view.buffer.previous(first + long).max(first)
                };
                self.carets(view, [at]);
            }
            "I" | "A" => {
                let places: Vec<usize> = match mode {
                    Mode::Block => self
                        .block(buffer)
                        .into_iter()
                        .filter(|range| name == "A" || !range.is_empty() || self.to_end)
                        .map(|range| if name == "I" { range.start } else { range.end })
                        .collect(),
                    Mode::Lines => self
                        .spans
                        .iter()
                        .flat_map(|span| {
                            buffer.line_of(span.anchor.min(span.head))
                                ..=buffer.line_of(span.anchor.max(span.head))
                        })
                        .map(|line| {
                            if name == "I" {
                                buffer.line_start(line)
                            } else {
                                buffer.line_end(line)
                            }
                        })
                        .collect(),
                    _ => self
                        .spans
                        .iter()
                        .map(|span| {
                            if name == "I" {
                                span.anchor.min(span.head)
                            } else {
                                buffer.next(span.anchor.max(span.head))
                            }
                        })
                        .collect(),
                };
                self.leave_visual(view.buffer);
                if places.is_empty() {
                    self.failed = true;
                    return self.carets(view, heads);
                }
                self.enter_insert(view, places, 1, keys, false);
                if let Some(session) = &mut self.session {
                    session.block = mode == Mode::Block || mode == Mode::Lines;
                    session.extent = extent;
                }
            }
            "<C-a>" | "<C-x>" | "g<C-a>" | "g<C-x>" => {
                let by = if name.ends_with("<C-a>") {
                    times as i64
                } else {
                    -(times as i64)
                };
                let climbing = name.starts_with('g');
                let mut edits = Vec::new();
                let mut step = 0;
                for area in areas(self, mode == Mode::Lines) {
                    for line in buffer.line_of(area.range.start)..=buffer.line_of(area.range.end) {
                        let from = area.range.start.max(buffer.line_start(line));
                        let to = area.range.end.min(buffer.line_end(line));
                        if let Some(edit) = bumped(
                            buffer,
                            from,
                            to,
                            by * if climbing { step + 1 } else { 1 },
                            true,
                        ) {
                            step += 1;
                            edits.push(edit);
                        }
                    }
                }
                let at = self
                    .spans
                    .iter()
                    .map(|span| span.anchor.min(span.head))
                    .min()
                    .unwrap_or(0);
                view.buffer.edit(edits, None, false);
                self.leave_visual(view.buffer);
                self.carets(view, [at]);
            }
            ":" => {
                self.leave_visual(view.buffer);
                self.carets(view, heads);
                out.push(Effect::Line(':', "'<,'>".into()));
            }
            "/" | "?" => out.push(Effect::Line(
                name.chars().next().unwrap_or('/'),
                String::new(),
            )),
            "gb" => out.push(Effect::Act("editor::SelectNext")),
            "gl" => out.push(Effect::Act("editor::SelectNext")),
            "gL" => out.push(Effect::Act("editor::SelectAllMatches")),
            "an" => out.push(Effect::Act("editor::ExpandSelection")),
            "in" => out.push(Effect::Act("editor::ShrinkSelection")),
            "gra" | "g." => out.push(Effect::Act("editor::CodeActions")),
            "gx" => {
                let text = areas(self, false)
                    .first()
                    .map(|area| buffer.slice(area.range.clone()).to_string())
                    .unwrap_or_default();
                out.push(Effect::Link(text.trim().into()));
            }
            _ => self.common(name, times, view, out),
        }
    }

    fn restore(&mut self, view: &mut View) {
        let Some((mode, spots)) = self.previous.clone() else {
            self.failed = true;
            return;
        };
        self.leave_visual(view.buffer);
        let last = last_line(view.buffer);
        let place = |(line, column): (usize, usize)| {
            let line = line.min(last);
            clamp(
                view.buffer,
                (view.buffer.line_start(line) + column).min(view.buffer.line_end(line)),
            )
        };
        self.spans = spots
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| Span {
                anchor: place(pair[0]),
                head: place(pair[1]),
            })
            .collect();
        self.mode = mode;
        self.goal = None;
        self.show(view.buffer);
    }

    fn join(&mut self, rows: Vec<(usize, usize)>, spaced: bool, view: &mut View) {
        let mut edits: Vec<(Range<usize>, String)> = Vec::new();
        let mut spots = Vec::new();
        for (line, count) in rows {
            let buffer = &*view.buffer;
            let last = last_line(buffer);
            let mut spot = None;
            for line in line..line + count {
                if line >= last {
                    break;
                }
                let end = buffer.line_end(line);
                let text = buffer.line(line + 1);
                let lead = if spaced {
                    text.len() - text.trim_start().len()
                } else {
                    0
                };
                let before = buffer.line(line);
                let rest = text[lead..].trim_start();
                let gap = spaced
                    && !rest.is_empty()
                    && !rest.starts_with(')')
                    && !before.ends_with([' ', '\t'])
                    && !(before.is_empty() && edits.is_empty());
                edits.push((
                    end..end + 1 + lead,
                    if gap { " ".into() } else { String::new() },
                ));
                spot = Some((end, gap));
            }
            if let Some((end, gap)) = spot {
                let moved =
                    edits[..edits.len() - 1]
                        .iter()
                        .fold(end as isize, |at, (range, text)| {
                            if range.end <= end {
                                at + text.len() as isize - range.len() as isize
                            } else {
                                at
                            }
                        }) as usize;
                spots.push((moved, gap));
            }
        }
        if edits.is_empty() {
            self.failed = true;
            return;
        }
        view.buffer.edit(edits, None, false);
        let next: Vec<usize> = spots.into_iter().map(|(at, _)| at).collect();
        self.carets(view, next);
    }

    fn common(&mut self, name: &str, times: usize, view: &mut View, out: &mut Vec<Effect>) {
        let half = (view.page / 2).max(1) as isize;
        let counted = times as isize;
        let scroll = match name {
            "zz" | "z." => Some(Scroll::Center),
            "zt" | "z<CR>" => Some(Scroll::Top),
            "zb" | "z-" => Some(Scroll::Bottom),
            "<C-e>" => Some(Scroll::Lines(counted)),
            "<C-y>" => Some(Scroll::Lines(-counted)),
            "<C-d>" => Some(Scroll::Pages(half)),
            "<C-u>" => Some(Scroll::Pages(-half)),
            "<C-f>" | "<PageDown>" => Some(Scroll::Pages(view.page as isize * counted)),
            "<C-b>" | "<PageUp>" => Some(Scroll::Pages(-(view.page as isize) * counted)),
            _ => None,
        };
        if let Some(scroll) = scroll {
            if let Scroll::Pages(by) = scroll {
                self.travel(
                    if by > 0 { "j" } else { "k" },
                    None,
                    Some(by.unsigned_abs()),
                    view,
                    out,
                );
            } else if ["z.", "z<CR>", "z-"].contains(&name) {
                self.travel("^", None, None, view, out);
            }
            out.push(Effect::Scroll(scroll));
            return;
        }
        let action = match name {
            "gd" | "<C-]>" => "editor::GoToDefinition",
            "gD" | "gri" => "editor::GoToImplementation",
            "gy" | "grt" => "editor::GoToTypeDefinition",
            "grr" | "gA" => "editor::FindReferences",
            "grn" | "cd" => "editor::Rename",
            "gra" | "g." => "editor::CodeActions",
            "gh" | "K" => "editor::Hover",
            "gO" | "gs" => "workspace::GoToSymbol",
            "gt" | "]b" | "]t" => "workspace::NextTab",
            "gT" | "[b" | "[t" => "workspace::PreviousTab",
            "<C-o>" | "<C-t>" => "workspace::GoBack",
            "<C-i>" | "<Tab>" => "workspace::GoForward",
            "<C-^>" | "<C-6>" => "vim::Alternate",
            "ZZ" => "vim::SaveAndClose",
            "ZQ" => "vim::CloseWithoutSaving",
            "]d" | "]e" => "editor::NextProblem",
            "[d" | "[e" => "editor::PreviousProblem",
            "zo" | "zv" => "editor::Unfold",
            "zc" | "zf" => "editor::Fold",
            "za" => "editor::ToggleFold",
            "zO" => "editor::UnfoldRecursively",
            "zC" | "zA" => "editor::FoldRecursively",
            "zR" => "editor::UnfoldAll",
            "zM" => "editor::FoldAll",
            "gb" | "gl" => "editor::SelectNext",
            "gL" => "editor::SelectAllMatches",
            _ => "",
        };
        if !action.is_empty() {
            if action.contains("GoTo") {
                let head = self.cursors(view.buffer).last().copied().unwrap_or(0);
                view.buffer.mark('\'', head);
            }
            out.push(Effect::Act(action));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn command(
        &mut self,
        count: Option<usize>,
        register: Option<char>,
        name: &str,
        arg: Option<String>,
        keys: Vec<String>,
        view: &mut View,
        out: &mut Vec<Effect>,
    ) {
        let times = count.unwrap_or(1);
        let edits = [
            "x", "X", "D", "C", "S", "s", "i", "I", "a", "A", "gi", "gI", "o", "O", "p", "P", "gp",
            "gP", "]p", "[p", "]P", "[P", "J", "gJ", "~", "u", "<C-r>", ".", "R", "&", "g&",
            "<C-a>", "<C-x>", "r", "ds", "cs", "[<Space>", "]<Space>", "<Del>", "<Insert>",
        ]
        .contains(&name);
        if edits && view.readonly {
            return out.push(Effect::Say("This file is read only".into(), true));
        }
        if edits
            && ![
                "u", "<C-r>", ".", "i", "I", "a", "A", "gi", "gI", "o", "O", "R", "<Insert>",
            ]
            .contains(&name)
        {
            self.remember(keys.clone(), None, view.shared);
        }
        let heads: Vec<usize> = view
            .buffer
            .selections
            .iter()
            .map(|selection| selection.head)
            .collect();
        let as_operator =
            |operator: Operator, motion: &str, count: Option<usize>| Parsed::Operate {
                count,
                register,
                operator,
                target: if motion.is_empty() {
                    Target::Lines
                } else {
                    Target::Motion(motion.into(), None, None)
                },
                wrap: None,
            };
        let buffer = &*view.buffer;
        match name {
            "x" | "<Del>" | "X" | "s" => {
                if name != "s"
                    && heads.iter().all(|head| {
                        if name == "X" {
                            *head == buffer.line_start(buffer.line_of(*head))
                        } else {
                            *head == buffer.line_end(buffer.line_of(*head))
                        }
                    })
                {
                    return;
                }
                let operator = if name == "s" {
                    Operator::Change
                } else {
                    Operator::Delete
                };
                self.run(
                    as_operator(operator, if name == "X" { "h" } else { "l" }, count),
                    keys,
                    view,
                    out,
                )
            }
            "D" => self.run(as_operator(Operator::Delete, "$", count), keys, view, out),
            "C" => self.run(as_operator(Operator::Change, "$", count), keys, view, out),
            "Y" => self.run(as_operator(Operator::Yank, "", count), keys, view, out),
            "S" => self.run(as_operator(Operator::Change, "", count), keys, view, out),
            "i" | "<Insert>" => self.enter_insert(view, heads, times, keys, false),
            "a" => {
                let places = heads
                    .iter()
                    .map(|head| {
                        if *head < buffer.line_end(buffer.line_of(*head)) {
                            buffer.next(*head)
                        } else {
                            *head
                        }
                    })
                    .collect();
                self.enter_insert(view, places, times, keys, false)
            }
            "I" => {
                let places = heads
                    .iter()
                    .map(|head| {
                        let line = buffer.line_of(*head);
                        let text = buffer.line(line);
                        buffer.line_start(line) + text.len() - text.trim_start().len()
                    })
                    .collect();
                self.enter_insert(view, places, times, keys, false)
            }
            "gI" => {
                let places = heads
                    .iter()
                    .map(|head| buffer.line_start(buffer.line_of(*head)))
                    .collect();
                self.enter_insert(view, places, times, keys, false)
            }
            "A" => {
                let places = heads
                    .iter()
                    .map(|head| buffer.line_end(buffer.line_of(*head)))
                    .collect();
                self.enter_insert(view, places, times, keys, false)
            }
            "gi" => {
                let at = buffer.marked('^').unwrap_or(heads[0]);
                self.enter_insert(view, vec![at], times, keys, false)
            }
            "o" | "O" => {
                let from = buffer.history();
                let mut list = Vec::new();
                for head in &heads {
                    let line = buffer.line_of(*head);
                    let text = buffer.line(line);
                    let own: String = text.chars().take_while(|c| c.is_whitespace()).collect();
                    if name == "o" {
                        let opens = text.trim_end().ends_with(['{', '(', '['])
                            || text.trim_end().ends_with(':')
                                && ["python", "yaml"].contains(&buffer.lang.id);
                        let line = buffer
                            .hidden
                            .containing(line + 1)
                            .filter(|hidden| hidden.start == line + 1)
                            .map_or(line, |hidden| hidden.end - 1);
                        let at = buffer.line_end(line);
                        list.push((
                            at..at,
                            format!("\n{own}{}", if opens { buffer.indent.as_str() } else { "" }),
                        ));
                    } else {
                        let at = buffer.line_start(line);
                        let closes = text.trim_start().starts_with(['}', ')', ']']);
                        list.push((
                            at..at,
                            format!(
                                "{own}{}\n",
                                if closes { buffer.indent.as_str() } else { "" }
                            ),
                        ));
                    }
                }
                let mut shift = 0;
                let places: Vec<usize> = list
                    .iter()
                    .map(|(range, text)| {
                        let at = range.start + shift + text.len() - (name == "O") as usize;
                        shift += text.len();
                        at
                    })
                    .collect();
                view.buffer.edit(
                    list,
                    Some(places.iter().map(|at| Selection::caret(*at)).collect()),
                    false,
                );
                self.enter_insert(view, places, times, keys, true);
                if let Some(session) = &mut self.session {
                    session.from = from;
                }
            }
            "R" => {
                self.enter_insert(view, heads, times, keys, false);
                self.mode = Mode::Replace;
            }
            "r" => {
                let with = arg.unwrap_or_default();
                let mut list = Vec::new();
                for head in &heads {
                    let end = buffer.line_end(buffer.line_of(*head));
                    let to =
                        (0..times).try_fold(*head, |at, _| (at < end).then(|| buffer.next(at)));
                    let Some(to) = to else {
                        self.failed = true;
                        return;
                    };
                    list.push((
                        *head..to,
                        if with == "\n" {
                            with.clone()
                        } else {
                            with.repeat(times)
                        },
                    ));
                }
                let after: Vec<usize> = if with == "\n" {
                    heads.iter().map(|head| head + 1).collect()
                } else {
                    heads
                        .iter()
                        .enumerate()
                        .map(|(ix, head)| {
                            let grown: isize = list[..ix]
                                .iter()
                                .map(|(range, text)| text.len() as isize - range.len() as isize)
                                .sum();
                            head.saturating_add_signed(grown) + with.len() * (times - 1)
                        })
                        .collect()
                };
                view.buffer.edit(list, None, false);
                self.carets(view, after);
            }
            "~" if heads
                .iter()
                .all(|head| empty(buffer, buffer.line_of(*head))) =>
            {
                self.failed = true
            }
            "~" => {
                let list: Vec<_> = heads
                    .iter()
                    .map(|head| {
                        let end = buffer.line_end(buffer.line_of(*head));
                        let to = (0..times)
                            .fold(*head, |at, _| if at < end { buffer.next(at) } else { at });
                        (*head..to, swapped(&buffer.slice(*head..to).to_string()))
                    })
                    .collect();
                let next: Vec<usize> = list
                    .iter()
                    .map(|(range, text)| range.start + text.len())
                    .collect();
                view.buffer.edit(list, None, false);
                self.carets(view, next);
            }
            "J" | "gJ" => {
                let rows = heads
                    .iter()
                    .map(|head| (buffer.line_of(*head), times.max(2) - 1))
                    .collect();
                self.join(rows, name == "J", view);
            }
            "p" | "P" | "gp" | "gP" | "]p" | "[p" | "]P" | "[P" => {
                self.put(register, times, name, view)
            }
            "u" | "<C-r>" => {
                let mut moved = None;
                for _ in 0..times {
                    let redo = name != "u";
                    let spot = view.buffer.next_change(redo);
                    if !(if redo {
                        view.buffer.redo()
                    } else {
                        view.buffer.undo()
                    }) {
                        if moved.is_none() {
                            self.failed = true;
                            return out.push(Effect::Say(
                                if redo {
                                    "Already at the newest change"
                                } else {
                                    "Already at the oldest change"
                                }
                                .into(),
                                false,
                            ));
                        }
                        break;
                    }
                    moved = spot;
                }
                if let Some((at, end, before)) = moved {
                    let line = view
                        .buffer
                        .line_of(at.min(view.buffer.len()))
                        .min(last_line(view.buffer));
                    let size = if end == usize::MAX {
                        0
                    } else {
                        view.buffer.line_of(end.min(view.buffer.len())) + 1
                            - line.min(view.buffer.line_of(end.min(view.buffer.len())))
                    };
                    let first = view.buffer.line_of(at.min(view.buffer.len()));
                    let before = before.filter(|before| {
                        (first.saturating_sub(1)..=first + size)
                            .contains(&view.buffer.line_of(*before))
                    });
                    let at = before.unwrap_or_else(|| first_text(view.buffer, line));
                    self.carets(view, [at]);
                }
            }
            "." => {
                let Some(mut last) = view.shared.last.clone() else {
                    return;
                };
                if let Some(count) = count {
                    let (_, used) = number(&last.keys);
                    last.keys.drain(..used);
                    let size = [2, 1]
                        .into_iter()
                        .find(|size| {
                            last.keys.len() > *size
                                && OPERATORS
                                    .iter()
                                    .any(|(name, _)| *name == last.keys[..*size].concat())
                        })
                        .unwrap_or(0);
                    if size > 0 {
                        let (_, used) = number(&last.keys[size..]);
                        last.keys.drain(size..size + used);
                    }
                    last.keys
                        .splice(0..0, count.to_string().chars().map(|c| c.to_string()));
                    view.shared.last = Some(last.clone());
                }
                self.repeating = true;
                if let Some((mode, lines, columns)) = last.extent {
                    self.spans = heads
                        .iter()
                        .map(|head| {
                            let line = buffer.line_of(*head);
                            let end = (line + lines).min(last_line(buffer));
                            let column = if mode == Mode::Block {
                                Self::column(buffer, *head).saturating_add(columns)
                            } else if lines == 0 {
                                Self::column(buffer, *head) + columns
                            } else {
                                columns
                            };
                            let to = Self::at_column(buffer, end, column);
                            Span {
                                anchor: *head,
                                head: to.min(line_last(buffer, end)),
                            }
                        })
                        .collect();
                    self.mode = mode;
                    self.goal = (mode == Mode::Block).then(|| {
                        Self::column(buffer, heads[0])
                            .saturating_add(columns)
                            .min(100_000)
                    });
                    self.to_end = mode == Mode::Block && columns == usize::MAX;
                    self.show(view.buffer);
                }
                let parsed = parse(&last.keys, self.mode.is_visual());
                self.run(parsed, last.keys.clone(), view, out);
                if self.mode.is_insert() {
                    if let Some(typed) = &last.typed {
                        let replace = self.mode == Mode::Replace;
                        let list = view
                            .buffer
                            .selections
                            .iter()
                            .map(|selection| {
                                let end = view.buffer.line_end(view.buffer.line_of(selection.head));
                                let to = if replace {
                                    typed.chars().fold(selection.head, |at, _| {
                                        if at < end { view.buffer.next(at) } else { at }
                                    })
                                } else {
                                    selection.head
                                };
                                (selection.head..to, typed.clone())
                            })
                            .collect();
                        view.buffer.edit(list, None, false);
                    }
                    self.press_insert("<Esc>", view);
                }
                self.repeating = false;
            }
            "v" | "V" | "<C-v>" | "<C-q>" => {
                self.mode = match name {
                    "v" => Mode::Visual,
                    "V" => Mode::Lines,
                    _ => Mode::Block,
                };
                self.spans = heads
                    .iter()
                    .map(|head| Span {
                        anchor: *head,
                        head: *head,
                    })
                    .collect();
                if self.mode == Mode::Block {
                    self.spans.truncate(1);
                }
                self.show(view.buffer);
                if times > 1 {
                    self.travel(
                        if name == "V" { "j" } else { "l" },
                        None,
                        Some(times - 1),
                        view,
                        out,
                    );
                }
            }
            "gv" => self.restore(view),
            "m" => {
                let mark = arg.and_then(|arg| arg.chars().next()).unwrap_or(' ');
                if mark.is_ascii_uppercase() {
                    if let Some(path) = view.path.clone() {
                        let line = buffer.line_of(heads[0]);
                        view.shared
                            .marks
                            .insert(mark, (path, line + 1, Self::column(buffer, heads[0]) + 1));
                    }
                } else {
                    view.buffer
                        .mark(if mark == '`' { '\'' } else { mark }, heads[0]);
                }
            }
            "q" => {
                let register = arg.and_then(|arg| arg.chars().next());
                self.recording = register.map(|register| (register, 0));
                out.push(Effect::Record(register));
            }
            "@" => {
                let name = arg.and_then(|arg| arg.chars().next()).unwrap_or('@');
                let name = if name == '@' {
                    view.shared.last_macro.unwrap_or('@')
                } else {
                    name
                };
                if name == ':' {
                    return out.push(Effect::Line('\n', view.shared.last_command.clone()));
                }
                view.shared.last_macro = Some(name);
                let keys = view
                    .shared
                    .macros
                    .get(&name.to_ascii_lowercase())
                    .cloned()
                    .or_else(|| {
                        self.read(Some(name), view)
                            .map(|register| split_keys(register.text().trim_end_matches('\n')))
                    });
                match keys.filter(|keys| !keys.is_empty()) {
                    Some(keys) => out.push(Effect::Replay(
                        std::iter::repeat_n(keys, times.min(1_000))
                            .flatten()
                            .collect(),
                    )),
                    None => out.push(Effect::Say(format!("Nothing recorded in {name}"), true)),
                }
            }
            "&" | "g&" => out.push(Effect::Line(
                '\n',
                if name == "&" { "s" } else { "%s//~/&" }.into(),
            )),
            "<C-a>" | "<C-x>" => {
                let by = if name == "<C-a>" {
                    times as i64
                } else {
                    -(times as i64)
                };
                let list: Vec<_> = heads
                    .iter()
                    .filter_map(|head| {
                        bumped(
                            buffer,
                            *head,
                            buffer.line_end(buffer.line_of(*head)),
                            by,
                            false,
                        )
                    })
                    .collect();
                if list.is_empty() {
                    return;
                }
                let mut shift = 0isize;
                let next: Vec<usize> = list
                    .iter()
                    .map(|(range, text)| {
                        let at = (range.start as isize + shift) as usize + text.len() - 1;
                        shift += text.len() as isize - range.len() as isize;
                        at
                    })
                    .collect();
                view.buffer.edit(list, None, false);
                self.carets(view, next);
            }
            "[<Space>" | "]<Space>" => {
                let mut shift = 0;
                let below = name.starts_with(']');
                let list: Vec<_> = heads
                    .iter()
                    .map(|head| {
                        let line = buffer.line_of(*head);
                        let at = if below {
                            buffer.line_end(line)
                        } else {
                            buffer.line_start(line)
                        };
                        (at..at, "\n".repeat(times))
                    })
                    .collect();
                let next: Vec<usize> = heads
                    .iter()
                    .map(|head| {
                        let at = head + shift + if below { 0 } else { times };
                        shift += times;
                        at
                    })
                    .collect();
                view.buffer.edit(list, None, false);
                self.carets(view, next);
            }
            "ds" | "cs" => {
                let arg = arg.unwrap_or_default();
                let old = arg.chars().next().unwrap_or(' ');
                let new = &arg[old.len_utf8().min(arg.len())..];
                let wrap = if name == "cs" {
                    surrounding(new)
                } else {
                    Some(Default::default())
                };
                let Some((open, close)) = wrap else {
                    return;
                };
                let mut list = Vec::new();
                for head in &heads {
                    let Some((before, after)) = around(buffer, *head, old) else {
                        continue;
                    };
                    list.push((before, open.clone()));
                    list.push((after, close.clone()));
                }
                let Some(first) = list.first().map(|(range, _)| range.start) else {
                    return;
                };
                let next = if heads.len() == 1 {
                    vec![first]
                } else {
                    heads.clone()
                };
                view.buffer.edit(list, None, false);
                self.carets(view, next);
            }
            ":" => out.push(Effect::Line(
                ':',
                count
                    .map(|count| {
                        if count == 1 {
                            ".".to_string()
                        } else {
                            format!(".,.+{}", count - 1)
                        }
                    })
                    .unwrap_or_default(),
            )),
            "/" | "?" => out.push(Effect::Line(
                name.chars().next().unwrap_or('/'),
                String::new(),
            )),
            "q:" | "q/" => out.push(Effect::Act("vim::History")),
            "<Esc>" | "<C-c>" | "<C-[>" | "<C-l>" => {
                view.shared.highlight = false;
                if heads.len() > 1 {
                    self.carets(view, heads_last(view.buffer));
                } else {
                    out.push(Effect::Act("vim::Clear"));
                }
            }
            "gx" => {
                let line = buffer.line(buffer.line_of(heads[0]));
                let offset = heads[0] - buffer.line_start(buffer.line_of(heads[0]));
                let pattern = Regex::new(r#"https?://[^\s"'<>)\]]+"#).expect("valid");
                if let Some(found) = pattern.find_iter(&line).find(|found| found.end() > offset) {
                    out.push(Effect::Link(found.as_str().into()));
                }
            }
            "gf" | "gF" => {
                let line = buffer.line(buffer.line_of(heads[0]));
                let offset = heads[0] - buffer.line_start(buffer.line_of(heads[0]));
                let part = |c: char| !c.is_whitespace() && !"\"'`()[]{}<>,;".contains(c);
                let from = line[..offset]
                    .char_indices()
                    .rev()
                    .take_while(|(_, c)| part(*c))
                    .last()
                    .map_or(offset, |(ix, _)| ix);
                let to = line[offset..]
                    .char_indices()
                    .find(|(_, c)| !part(*c))
                    .map_or(line.len(), |(ix, _)| offset + ix);
                out.push(Effect::File(line[from..to].to_string()));
            }
            "ga" | "g8" => {
                if let Some(c) = buffer.char_after(heads[0]) {
                    out.push(Effect::Say(
                        format!("<{c}>  U+{:04X}  {}", c as u32, c as u32),
                        false,
                    ));
                }
            }
            "<C-g>" | "g<C-g>" => {
                let line = buffer.line_of(heads[0]) + 1;
                let total = last_line(buffer) + 1;
                out.push(Effect::Say(
                    format!(
                        "Line {line} of {total} ({}%), column {}",
                        line * 100 / total,
                        Self::column(buffer, heads[0]) + 1
                    ),
                    false,
                ));
            }
            _ => self.common(name, times, view, out),
        }
    }

    fn put(&mut self, register: Option<char>, times: usize, name: &str, view: &mut View) {
        let Some(found) = self
            .read(register, view)
            .filter(|found| !found.text().is_empty())
        else {
            self.failed = true;
            return;
        };
        let heads: Vec<usize> = view
            .buffer
            .selections
            .iter()
            .map(|selection| selection.head)
            .collect();
        let buffer = &*view.buffer;
        let after = name.ends_with('p') && !name.starts_with('[');
        let leave = name.starts_with('g');
        let mut edits: Vec<(Range<usize>, String)> = Vec::new();
        if found.shape == Shape::Block {
            let line = buffer.line_of(heads[0]);
            let column = Self::column(buffer, heads[0]) + (after && !empty(buffer, line)) as usize;
            let wide = found
                .parts
                .iter()
                .map(|part| part.chars().count())
                .max()
                .unwrap_or(0);
            let mut tail = String::new();
            let first = Self::at_column(buffer, line, column);
            for (ix, part) in found.parts.iter().enumerate() {
                let row = line + ix;
                let missing = row > last_line(buffer);
                let length = if missing {
                    0
                } else {
                    buffer
                        .slice(buffer.line_start(row)..buffer.line_end(row))
                        .len_chars()
                };
                let gap = " ".repeat(column.saturating_sub(length));
                let at_end = column >= length;
                let padded = format!("{part}{}", " ".repeat(wide - part.chars().count()));
                let text = padded.repeat(times);
                let text = if at_end {
                    text.trim_end().to_string()
                } else {
                    text
                };
                if missing {
                    tail.push_str(&format!("\n{gap}{text}"));
                } else {
                    let at = Self::at_column(buffer, row, column);
                    edits.push((at..at, gap + &text));
                }
            }
            let end = buffer.line_end(last_line(buffer));
            match edits.last_mut().filter(|(range, _)| range.start == end) {
                Some(last) => last.1.push_str(&tail),
                None if !tail.is_empty() => edits.push((end..end, tail)),
                None => {}
            }
            view.buffer.edit(edits, None, false);
            return self.carets(view, [first]);
        }
        let mut next = Vec::new();
        let mut shift = 0;
        for (ix, head) in heads.iter().enumerate() {
            let part = if found.parts.len() == heads.len() && heads.len() > 1 {
                found.parts[ix].clone()
            } else {
                found.text()
            };
            if found.shape != Shape::Lines {
                let at = if after && *head < buffer.line_end(buffer.line_of(*head)) {
                    buffer.next(*head)
                } else {
                    *head
                };
                let text = part.repeat(times);
                let end = at + shift + text.len();
                next.push(if leave {
                    end
                } else if text.contains('\n') {
                    at + shift
                } else {
                    end - text.chars().last().map_or(0, char::len_utf8)
                });
                shift += text.len();
                edits.push((at..at, text));
                continue;
            }
            let line = buffer.line_of(*head);
            let mut text = part;
            if name.starts_with([']', '[']) {
                let own: String = buffer
                    .line(line)
                    .chars()
                    .take_while(|c| c.is_whitespace())
                    .collect();
                let lead: String = text
                    .chars()
                    .take_while(|c| *c == ' ' || *c == '\t')
                    .collect();
                text = text
                    .lines()
                    .map(|one| {
                        if one.trim().is_empty() {
                            "\n".to_string()
                        } else {
                            format!(
                                "{own}{}\n",
                                one.strip_prefix(lead.as_str()).unwrap_or(one.trim_start())
                            )
                        }
                    })
                    .collect();
            }
            let text = text.repeat(times);
            let (at, text) = if after {
                let line = buffer
                    .hidden
                    .containing(line + 1)
                    .filter(|hidden| hidden.start == line + 1)
                    .map_or(line, |hidden| hidden.end - 1);
                let end = buffer.line_end(line);
                (
                    end,
                    format!(
                        "\n{}",
                        text.trim_end_matches('\n').to_string()
                            + &"\n".repeat(text.len() - text.trim_end_matches('\n').len() - 1)
                    ),
                )
            } else {
                (buffer.line_start(line), text)
            };
            let lead = text.trim_start_matches('\n').len()
                - text
                    .trim_start_matches('\n')
                    .trim_start_matches([' ', '\t'])
                    .len();
            next.push(if leave {
                at + shift + text.len() + after as usize
            } else {
                at + shift + after as usize + lead
            });
            shift += text.len();
            edits.push((at..at, text));
        }
        let first = edits[0].0.start;
        view.buffer.edit(edits, None, false);
        view.buffer.mark('[', first);
        view.buffer.mark(']', first + shift);
        self.carets(view, next);
    }

    fn enter_insert(
        &mut self,
        view: &mut View,
        places: Vec<usize>,
        count: usize,
        keys: Vec<String>,
        opened: bool,
    ) {
        self.mode = Mode::Insert;
        self.goal = None;
        view.buffer.selections = places.iter().map(|at| Selection::caret(*at)).collect();
        view.buffer.normalize();
        let at = view.buffer.selections[0].head;
        view.buffer.pin = Some((at, at));
        self.session = Some(Session {
            from: view.buffer.history(),
            count,
            keys,
            extent: None,
            opened,
            indented: opened,
            block: false,
            replaced: Vec::new(),
        });
    }

    pub fn replace_char(&mut self, buffer: &Buffer) -> Option<Range<usize>> {
        let at = buffer.selections.first()?.head;
        let end = buffer.line_end(buffer.line_of(at));
        let old = (at < end).then(|| buffer.char_after(at)).flatten();
        self.session.as_mut()?.replaced.push((at, old));
        Some(at..if at < end { buffer.next(at) } else { at })
    }

    fn press_insert(&mut self, key: &str, view: &mut View) {
        match key {
            "<Esc>" | "<C-c>" | "<C-[>" => {
                let Some(session) = self.session.take() else {
                    self.mode = Mode::Normal;
                    let heads: Vec<usize> = view
                        .buffer
                        .selections
                        .iter()
                        .map(|selection| selection.head)
                        .collect();
                    return self.carets(view, heads);
                };
                let replace = self.mode == Mode::Replace;
                self.mode = Mode::Normal;
                let buffer = &mut *view.buffer;
                let typed = buffer
                    .pin
                    .take()
                    .map(|(from, to)| buffer.slice(from..to.max(from)).to_string())
                    .unwrap_or_default();
                if session.count > 1 && !typed.is_empty() {
                    let more = if session.opened {
                        let line = buffer.line(buffer.line_of(buffer.selections[0].head));
                        format!("\n{line}").repeat(session.count - 1)
                    } else {
                        typed.repeat(session.count - 1)
                    };
                    let list: Vec<_> = buffer
                        .selections
                        .iter()
                        .map(|selection| {
                            let at = if session.opened {
                                buffer.line_end(buffer.line_of(selection.head))
                            } else {
                                selection.head
                            };
                            let end = buffer.line_end(buffer.line_of(at));
                            let to = if replace {
                                more.chars()
                                    .fold(at, |at, _| if at < end { buffer.next(at) } else { at })
                            } else {
                                at
                            };
                            (at..to, more.clone())
                        })
                        .collect();
                    buffer.edit(list, None, false);
                }
                if typed.is_empty() && session.indented {
                    let list: Vec<_> = buffer
                        .selections
                        .iter()
                        .filter_map(|selection| {
                            let line = buffer.line_of(selection.head);
                            let text = buffer.line(line);
                            (!text.is_empty() && text.trim().is_empty()).then(|| {
                                (
                                    buffer.line_start(line)..buffer.line_end(line),
                                    String::new(),
                                )
                            })
                        })
                        .collect();
                    if !list.is_empty() {
                        buffer.edit(list, None, false);
                    }
                }
                buffer.group(session.from, Some(self.origin.clone()));
                let head = buffer.selections[0].head;
                buffer.mark('^', head);
                buffer.mark('.', buffer.previous(head));
                view.shared.last_typed = typed.clone();
                if !typed.is_empty() {
                    view.shared.last_insert = typed.clone();
                }
                if !self.repeating && !session.keys.is_empty() {
                    view.shared.last = Some(Repeat {
                        keys: session.keys,
                        typed: Some(typed),
                        extent: session.extent,
                    });
                }
                let buffer = &*view.buffer;
                let mut heads: Vec<usize> = buffer
                    .selections
                    .iter()
                    .map(|selection| {
                        let start = buffer.line_start(buffer.line_of(selection.head));
                        if selection.head > start {
                            buffer.previous(selection.head)
                        } else {
                            selection.head
                        }
                    })
                    .collect();
                if session.block {
                    heads.truncate(1);
                }
                self.once = false;
                self.carets(view, heads);
            }
            "<C-o>" => {
                let heads: Vec<usize> = view
                    .buffer
                    .selections
                    .iter()
                    .map(|selection| selection.head)
                    .collect();
                self.press_insert("<Esc>", view);
                self.carets(view, heads);
                self.once = true;
            }
            "<C-u>" => {
                let list = view
                    .buffer
                    .selections
                    .iter()
                    .map(|selection| {
                        let start = first_text(view.buffer, view.buffer.line_of(selection.head))
                            .min(selection.head);
                        let start = if start == selection.head {
                            view.buffer.line_start(view.buffer.line_of(selection.head))
                        } else {
                            start
                        };
                        (start..selection.head, String::new())
                    })
                    .collect();
                view.buffer.edit(list, None, true);
            }
            "<C-w>" => {
                let list = view
                    .buffer
                    .selections
                    .iter()
                    .map(|selection| {
                        let start = view.buffer.line_start(view.buffer.line_of(selection.head));
                        let to = if selection.head == start {
                            view.buffer.previous(start)
                        } else {
                            word_back(view.buffer, selection.head, false).max(start)
                        };
                        (to..selection.head, String::new())
                    })
                    .collect();
                view.buffer.edit(list, None, true);
            }
            "<BS>" if self.mode == Mode::Replace => {
                let Some((at, old)) = self
                    .session
                    .as_mut()
                    .and_then(|session| session.replaced.pop())
                else {
                    return;
                };
                let head = view.buffer.selections[0].head;
                view.buffer.edit(
                    vec![(
                        at.min(head)..head,
                        old.map(String::from).unwrap_or_default(),
                    )],
                    Some(vec![Selection::caret(at)]),
                    true,
                );
            }
            key if key.starts_with("<C-r>") => {
                let name = key["<C-r>".len()..].chars().next();
                if let Some(found) = name.and_then(|name| self.read(Some(name), view)) {
                    let list = view
                        .buffer
                        .selections
                        .iter()
                        .map(|selection| (selection.range(), found.text()))
                        .collect();
                    view.buffer.edit(list, None, false);
                }
            }
            _ => {}
        }
    }

    pub fn finish_search(&mut self, view: &mut View, text: Option<(String, bool)>) -> Vec<Effect> {
        let mut out = Vec::new();
        let waiting = self.waiting.take();
        let Some((text, forward)) = text else {
            return out;
        };
        let mark = if forward { '/' } else { '?' };
        let cut = text
            .char_indices()
            .find(|(ix, c)| *c == mark && !text[..*ix].ends_with('\\'))
            .map(|(ix, _)| ix);
        let (source, offset) = cut.map_or((text.as_str(), ""), |ix| (&text[..ix], &text[ix + 1..]));
        let source = if source.is_empty() {
            view.shared
                .search
                .as_ref()
                .map(|search| search.source.clone())
                .unwrap_or_default()
        } else {
            source.to_string()
        };
        if source.is_empty() {
            return out;
        }
        view.shared.search = Some(Search {
            source,
            forward,
            offset: offset.into(),
        });
        view.shared.highlight = true;
        match waiting {
            None => self.travel("n", None, None, view, &mut out),
            Some((keys, count, register, operator)) => {
                let heads: Vec<usize> = view
                    .buffer
                    .selections
                    .iter()
                    .map(|selection| selection.head)
                    .collect();
                let Some(found) = self.again(true, count, heads[0], Some(operator), view, &mut out)
                else {
                    return out;
                };
                let Some(area) = self.reach(heads[0], found, None, view.buffer) else {
                    return out;
                };
                let mut keys: Vec<String> = keys[..keys.len() - 1].to_vec();
                keys.push("n".into());
                let from = view.buffer.history();
                if operator != Operator::Yank {
                    self.remember(keys.clone(), None, view.shared);
                }
                self.operate(
                    operator,
                    vec![area],
                    Shape::Chars,
                    register,
                    1,
                    None,
                    &heads,
                    keys,
                    view,
                    &mut out,
                );
                if !self.mode.is_insert() {
                    view.buffer.group(from, None);
                }
            }
        }
        out
    }

    pub fn finish_recording(&mut self, keys: Vec<String>, shared: &mut Shared) {
        if let Some((name, _)) = self.recording.take() {
            let lower = name.to_ascii_lowercase();
            let mut all = if name.is_ascii_uppercase() {
                shared.macros.get(&lower).cloned().unwrap_or_default()
            } else {
                Vec::new()
            };
            all.extend(keys);
            shared.registers.insert(
                lower,
                Register {
                    parts: vec![all.concat()],
                    shape: Shape::Chars,
                },
            );
            shared.macros.insert(lower, all);
            shared.last_macro = Some(lower);
        }
    }
}

fn heads_last(buffer: &Buffer) -> Vec<usize> {
    buffer
        .selections
        .last()
        .map(|selection| selection.head)
        .into_iter()
        .collect()
}

fn swapped(text: &str) -> String {
    text.chars()
        .flat_map(|c| {
            if c.is_uppercase() {
                c.to_lowercase().collect::<Vec<_>>()
            } else {
                c.to_uppercase().collect()
            }
        })
        .collect()
}

fn deeper(above: Option<&str>, text: &str, unit: &str) -> String {
    let Some(above) = above else {
        return String::new();
    };
    let mut indent: String = above.chars().take_while(|c| c.is_whitespace()).collect();
    if above.trim_end().ends_with(['{', '(', '[']) {
        indent.push_str(unit);
    }
    if text.starts_with(['}', ')', ']']) {
        let cut = indent.len().saturating_sub(unit.len());
        indent.truncate(cut);
    }
    indent
}

fn wrapped(text: &str, width: usize) -> String {
    let mut out: Vec<String> = Vec::new();
    for (blank, lines) in text
        .split('\n')
        .collect::<Vec<_>>()
        .chunk_by(|a, b| a.trim().is_empty() == b.trim().is_empty())
        .map(|lines| (lines[0].trim().is_empty(), lines))
    {
        if blank {
            out.extend(lines.iter().map(|_| String::new()));
            continue;
        }
        let head = lines[0];
        let lead: String = head.chars().take_while(|c| c.is_whitespace()).collect();
        let mark = ["///", "//!", "//", "#", "*", "--", ">"]
            .into_iter()
            .find(|mark| head.trim_start().starts_with(mark))
            .unwrap_or("");
        let lead = if mark.is_empty() {
            lead
        } else {
            format!("{lead}{mark} ")
        };
        let words: Vec<&str> = lines
            .iter()
            .flat_map(|line| {
                line.trim_start()
                    .strip_prefix(mark)
                    .unwrap_or(line.trim_start())
                    .split_whitespace()
            })
            .collect();
        let mut line = String::new();
        for word in words {
            if !line.is_empty()
                && lead.chars().count() + line.chars().count() + 1 + word.chars().count() >= width
            {
                out.push(format!("{lead}{line}"));
                line.clear();
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
        out.push(format!("{lead}{line}"));
    }
    out.join("\n")
}

fn surrounding(text: &str) -> Option<(String, String)> {
    if let Some(tag) = text.strip_prefix('<').filter(|tag| !tag.is_empty()) {
        let name = tag.split_whitespace().next()?;
        return Some((format!("<{tag}>"), format!("</{name}>")));
    }
    let c = text.chars().next()?;
    Some(match c {
        '(' => ("( ".into(), " )".into()),
        '[' => ("[ ".into(), " ]".into()),
        '{' => ("{ ".into(), " }".into()),
        ')' | 'b' => ("(".into(), ")".into()),
        ']' | 'r' => ("[".into(), "]".into()),
        '}' | 'B' => ("{".into(), "}".into()),
        '>' | 'a' => ("<".into(), ">".into()),
        c if c.is_alphanumeric() => return None,
        c => (c.to_string(), c.to_string()),
    })
}

fn around(buffer: &Buffer, at: usize, old: char) -> Option<(Range<usize>, Range<usize>)> {
    if old == 't' {
        let (outer, inner) = (tag(buffer, at..at, true)?, tag(buffer, at..at, false)?);
        return Some((outer.start..inner.start, inner.end..outer.end));
    }
    let name = if old == 'a' { '>' } else { old };
    if let Some((open, close)) = pair_of(name) {
        let (mut from, mut to) =
            enclosing(buffer, at, open, close).map(|(from, to)| (from..from + 1, to..to + 1))?;
        if ['(', '[', '{', '<'].contains(&old) {
            while from.end < to.start && buffer.char_after(from.end) == Some(' ') {
                from.end += 1;
            }
            while to.start > from.end && buffer.char_before(to.start) == Some(' ') {
                to.start -= 1;
            }
        }
        return Some((from, to));
    }
    let quote = if old == 'q' {
        ['"', '\'', '`']
            .into_iter()
            .find(|quote| quoted(buffer, at, *quote, false).is_some())?
    } else {
        old
    };
    let inner = quoted(buffer, at, quote, false)?;
    Some((
        inner.start - quote.len_utf8()..inner.start,
        inner.end..inner.end + quote.len_utf8(),
    ))
}

fn bumped(
    buffer: &Buffer,
    from: usize,
    to: usize,
    by: i64,
    inside: bool,
) -> Option<(Range<usize>, String)> {
    let start = if inside {
        from
    } else {
        buffer.line_start(buffer.line_of(from))
    };
    let text = buffer.slice(start..to).to_string();
    let offset = from - start;
    let pattern = Regex::new(r"0[xX][0-9a-fA-F]+|0[bB][01]+|-?\d+|\b(?:true|false|True|False|TRUE|FALSE|yes|no|on|off)\b").ok()?;
    let found = pattern
        .find_iter(&text)
        .find(|found| found.end() > offset)?;
    let word = found.as_str();
    let mut range = start + found.start()..start + found.end();
    const TWINS: [(&str, &str); 6] = [
        ("true", "false"),
        ("True", "False"),
        ("TRUE", "FALSE"),
        ("yes", "no"),
        ("on", "off"),
        ("0", "0"),
    ];
    if let Some((a, b)) = TWINS
        .iter()
        .find(|(a, b)| !a.starts_with('0') && (*a == word || *b == word))
    {
        return Some((range, if *a == word { b } else { a }.to_string()));
    }
    let lower = word.to_lowercase();
    if let Some((base, digits)) = [(16, "0x"), (2, "0b")]
        .into_iter()
        .find_map(|(base, mark)| Some((base, lower.strip_prefix(mark)?)))
    {
        let value = u64::from_str_radix(digits, base)
            .ok()?
            .wrapping_add_signed(by);
        let width = digits.len();
        let new = match base {
            16 if word[2..].chars().any(|c| c.is_ascii_uppercase()) => format!("{value:0width$X}"),
            16 => format!("{value:0width$x}"),
            _ => format!("{value:0width$b}"),
        };
        return Some((range, format!("{}{new}", &word[..2])));
    }
    let joined =
        word.starts_with('-') && text[..found.start()].ends_with(|c: char| c.is_alphanumeric());
    let digits = word.trim_start_matches('-');
    if joined {
        range.start += 1;
    }
    let value: i64 = if joined { digits } else { word }.parse().ok()?;
    let next = value.checked_add(by)?;
    let padded = digits.len() > 1 && digits.starts_with('0');
    let width = digits.len();
    Some((
        range,
        match (padded, next < 0) {
            (true, true) => format!("-{:0width$}", -next),
            (true, false) => format!("{next:0width$}"),
            _ => next.to_string(),
        },
    ))
}
