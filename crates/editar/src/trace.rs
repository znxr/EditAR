use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
};

use gpui::{Context, Window};
use ignore::gitignore::Gitignore;
use regex::Regex;
use ropey::Rope;
use ui::prelude::*;

use crate::{
    cryo,
    editor::syntax::{Lang, Syntax},
    git,
    palette::Item as Entry,
    search, settings,
    workspace::{Target, Workspace},
};

const DEEP: usize = 8;
const MANY: usize = 200;
const VERBS: &str = "get|post|put|patch|delete|options|head|any|all|route|match|handle|handlefunc|path|re_path|resource|apiresource";

macro_rules! pattern {
    ($name:ident, $($text:tt)*) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new(&format!($($text)*)).expect("valid pattern"));
    };
}

pattern!(
    CALLED,
    r#"(?im)(?:\b(?:route|\w*router|app|api|server|fastify|mux|http|blueprint|bp|r|e|g|v1)\s*(?:::|\.|->)\s*|^\s*)({VERBS})(?:\(|[ \t]+)\s*r?["'`]([^"'`\n]*)["'`]"#
);
pattern!(
    MARKED,
    r#"(?i)(?:@(?:\w+\.)?|\[http|#\[)({VERBS}|(?:get|post|put|patch|delete|request)mapping|controller)\b\(?\s*(?:value\s*=\s*|path\s*=\s*)?(?:r?["'`]([^"'`\n]*)["'`])?"#
);
pattern!(WORD, r"[A-Za-z_]\w*");
pattern!(
    BEFORE,
    r#"([A-Za-z_]\w*)(?:::class\s*,\s*["']|\(\)\s*\.|@|#|\?\.|\.|::|->)\s*$"#
);
pattern!(
    TEXT,
    r#"(?s)"""(.*?)"""|"((?:[^"\\\n]|\\.)*)"|'((?:[^'\\\n]|\\.)*)'|`([^`]*)`"#
);
pattern!(
    QUERY,
    r"(?is)^\s*(select|insert|update|delete|with|replace|merge)\s"
);
pattern!(
    TABLE,
    r#"(?i)\b(from|join|into|update)\s+["`\[]?([a-z_][\w.]*)"#
);
pattern!(
    BUILDER,
    r#"(?i)\b(?:table|from|knex|into|insertinto|selectfrom|updatetable|deletefrom|collection)\(\s*["'`]([\w.]+)["'`]"#
);
pattern!(PRISMA, r"\bprisma\.([a-z]\w*)\.\w+\(");
pattern!(
    WRITES,
    r"(?i)(?:\.|->|::)\s*(?:insert|create|update|upsert|delete|destroy|save|remove|sync|attach|detach|increment|decrement|persist|add)\w*\s*\("
);
pattern!(
    GROUP,
    r#"\bprefix\(\s*["']([^"']*)["'][^;{{}}]{{0,300}}?group\(|["']prefix["']\s*=>\s*["']([^"']*)["']"#
);
pattern!(
    CHANGED,
    r"(?i)([a-z_]\w*)(?:\.|->|::)(?:insert|create|update|upsert|delete|destroy|save|remove|sync|attach|detach|increment|decrement|forcedelete)\w*\s*\("
);
pattern!(
    MODEL,
    r"(?i)extends\s+(?:\w*Model|Authenticatable|Pivot)\b|models\.Model|\(\s*(?:db\.Model|Base|SQLModel)\b|ApplicationRecord|@Entity\b|gorm\.Model"
);
pattern!(
    NAMED,
    r#"(?:\$table\s*=|__tablename__\s*=|db_table\s*=|table_name\s*=|@Entity\(|@Table\(\s*name\s*=)\s*["'`]([\w.]+)["'`]"#
);

struct Function {
    name: String,
    owner: String,
    file: usize,
    range: Range<usize>,
}

struct File {
    path: PathBuf,
    text: String,
    family: &'static str,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Route {
    pub method: String,
    pub path: String,
    file: usize,
    at: usize,
    range: Range<usize>,
    function: Option<usize>,
}

#[derive(Default)]
pub struct Code {
    files: Vec<File>,
    functions: Vec<Function>,
    names: HashMap<String, Vec<usize>>,
    tables: HashMap<String, String>,
    pub routes: Vec<Route>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    Function(String),
    Table(String, bool),
}

#[derive(Clone, Debug)]
pub struct Step {
    pub what: What,
    pub depth: usize,
    pub path: PathBuf,
    pub line: usize,
}

fn family(id: &str) -> Option<&'static str> {
    Some(match id {
        "javascript" | "javascriptreact" | "typescript" | "typescriptreact" => "web",
        "php" => "php",
        "python" => "python",
        "go" => "go",
        "ruby" => "ruby",
        "rust" => "rust",
        "java" | "kotlin" => "java",
        "csharp" => "csharp",
        _ => return None,
    })
}

fn plain(text: &str) -> String {
    text.to_lowercase().replace('_', "")
}

fn plural(class: &str) -> String {
    let mut out = String::new();
    for (ix, c) in class.chars().enumerate() {
        if c.is_uppercase() && ix > 0 {
            out.push('_');
        }
        out.extend(c.to_lowercase());
    }
    let vowel = |c: Option<char>| c.is_some_and(|c| "aeiou".contains(c));
    if out.ends_with('y') && !vowel(out.chars().rev().nth(1)) {
        out.pop();
        out + "ies"
    } else if ["s", "x", "ch", "sh"].iter().any(|end| out.ends_with(end)) {
        out + "es"
    } else {
        out + "s"
    }
}

fn closing(text: &str, from: usize) -> usize {
    let (mut open, mut quote) = (0, None);
    let mut escaped = false;
    let mut comment = false;
    for (ix, byte) in text.bytes().enumerate().skip(from) {
        if escaped {
            escaped = false;
            continue;
        }
        comment = byte != b'\n'
            && (comment || quote.is_none() && text.as_bytes()[ix..].starts_with(b"//"));
        if comment {
            continue;
        }
        match (byte, quote) {
            (b'\\', Some(_)) => escaped = true,
            (_, Some(end)) if byte == end => quote = None,
            (_, Some(_)) => {}
            (b'"' | b'\'' | b'`', None) => quote = Some(byte),
            (b'(' | b'{' | b'[', None) => open += 1,
            (b')' | b'}' | b']', None) => {
                open -= 1;
                if open < 0 {
                    return ix;
                }
            }
            (b';', None) if open == 0 => return ix,
            (b'\n', None) if open == 0 => {
                let next = text[ix..].trim_start();
                if !next.starts_with(['.', '-']) {
                    return ix;
                }
            }
            _ => {}
        }
    }
    text.len()
}

fn join(prefix: &str, path: &str) -> String {
    let parts = prefix.split('/').chain(path.split('/'));
    let parts: Vec<_> = parts.filter(|part| !part.is_empty()).collect();
    format!("/{}", parts.join("/"))
}

impl Code {
    pub fn read(root: &Path, hidden: Gitignore) -> Self {
        let found: Vec<_> = search::walker(root, hidden)
            .build()
            .flatten()
            .filter(|entry| {
                entry.file_type().is_some_and(|kind| kind.is_file())
                    && entry.metadata().is_ok_and(|meta| meta.len() < 500_000)
                    && !entry.path().components().any(|part| {
                        ["vendor", "node_modules"].contains(&&*part.as_os_str().to_string_lossy())
                    })
            })
            .filter_map(|entry| {
                let lang = Lang::for_path(entry.path());
                Some((entry.into_path(), lang, family(lang.id)?))
            })
            .collect();
        let hands = std::thread::available_parallelism().map_or(4, usize::from);
        let size = found.len().div_ceil(hands).max(1);
        let parts: Vec<_> = std::thread::scope(|scope| {
            let hands: Vec<_> = found
                .chunks(size)
                .map(|part| {
                    scope.spawn(move || {
                        part.iter()
                            .filter_map(|(path, lang, family)| {
                                let text = std::fs::read_to_string(path).ok()?;
                                let rope = Rope::from_str(&text);
                                let outline = Syntax::parse(&rope, lang, None).outline(&rope);
                                let file = File {
                                    path: path.clone(),
                                    text,
                                    family,
                                };
                                Some((file, outline))
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            let done = hands.into_iter().filter_map(|hand| hand.join().ok());
            done.flatten().collect()
        });
        let mut code = Self::default();
        for (file, outline) in parts {
            let at = code.files.len();
            let first = code.functions.len();
            let mut classes: Vec<(String, Range<usize>)> = Vec::new();
            for symbol in outline {
                let range = symbol.at..symbol.until.min(file.text.len());
                if !symbol.function {
                    classes.push((symbol.name, range));
                    continue;
                }
                let owner = classes
                    .iter()
                    .rev()
                    .find(|(_, all)| all.contains(&range.start));
                let owner = owner.map(|(name, _)| name.clone()).unwrap_or_default();
                let name = symbol.name;
                code.names
                    .entry(plain(&name))
                    .or_default()
                    .push(code.functions.len());
                code.functions.push(Function {
                    name,
                    owner,
                    file: at,
                    range,
                });
            }
            let models = classes
                .iter()
                .filter(|(name, _)| name.starts_with(char::is_uppercase));
            for (name, range) in models {
                let line = file.text[..range.start].rfind('\n').map_or(0, |ix| ix + 1);
                let above = file.text[..line].trim_end().rfind("\n\n").unwrap_or(0);
                let body = file.text.get(line..range.end).unwrap_or_default();
                let head = &body[..body.find(['{', '\n']).unwrap_or(body.len())];
                let marks = &file.text[above..line];
                if MODEL.is_match(head) || MODEL.is_match(marks) || body.contains("gorm.Model") {
                    let own = NAMED.captures(marks).or_else(|| NAMED.captures(body));
                    let table = own.map_or_else(|| plural(name), |own| own[1].to_string());
                    code.tables.insert(name.clone(), table);
                }
            }
            code.files.push(file);
            code.find_routes(at, first, &classes);
        }
        let mut seen = HashSet::new();
        code.routes
            .retain(|route| seen.insert((route.method.clone(), route.path.clone(), route.at)));
        code.routes
            .sort_by(|a, b| (&a.path, &a.method).cmp(&(&b.path, &b.method)));
        code
    }

    fn find_routes(&mut self, at: usize, first: usize, classes: &[(String, Range<usize>)]) {
        let file = &self.files[at];
        let text = &file.text;
        let comment = |at: usize| {
            let line = text[..at].rfind('\n').map_or(0, |ix| ix + 1);
            let line = text[line..].trim_start();
            ["//", "*", "/*"]
                .iter()
                .any(|start| line.starts_with(start))
                || line.starts_with('#') && !line.starts_with("#[")
        };
        let mut out = Vec::new();
        let mut prefixes: Vec<(Range<usize>, String)> = Vec::new();
        for found in MARKED.captures_iter(text) {
            let (whole, verb) = (found.get(0).expect("a match"), found[1].to_lowercase());
            let path = found.get(2).map_or("", |path| path.as_str());
            let client = file.family == "java" && !verb.ends_with("mapping");
            if comment(whole.start()) || file.family == "php" || client {
                continue;
            }
            let next = (first..self.functions.len())
                .find(|ix| self.functions[*ix].range.start > whole.end());
            let class = classes.iter().find(|(_, all)| all.start > whole.end());
            let start = next.map_or(usize::MAX, |ix| self.functions[ix].range.start);
            if let Some((_, all)) = class.filter(|(_, all)| all.start < start) {
                prefixes.push((all.clone(), path.to_string()));
                continue;
            }
            let Some(next) = next.filter(|_| verb != "controller") else {
                continue;
            };
            let method = match verb.trim_end_matches("mapping") {
                "route" | "request" | "any" | "all" => "ANY",
                verb => verb,
            };
            let within = prefixes
                .iter()
                .find(|(all, _)| all.contains(&whole.start()));
            out.push(Route {
                method: method.to_uppercase(),
                path: join(within.map_or("", |(_, prefix)| prefix), path),
                file: at,
                at: whole.start(),
                range: whole.range(),
                function: Some(next),
            });
        }
        if file.family == "php" {
            for found in GROUP.captures_iter(text) {
                let mut start = found.get(0).expect("a match").end();
                let path = found.get(1).or(found.get(2)).expect("a path").as_str();
                if found.get(2).is_some() {
                    start = (closing(text, start) + 1).min(text.len());
                }
                prefixes.push((start..closing(text, start), path.to_string()));
            }
        }
        for found in CALLED.captures_iter(text) {
            let (whole, path) = (found.get(0).expect("a match"), &found[2]);
            let verb = found[1].to_lowercase();
            let after = text[whole.end()..].trim_start();
            let paths = path.starts_with('/') || ["php", "ruby", "python"].contains(&file.family);
            if comment(whole.start())
                || !paths
                || path.contains("://")
                || !after.starts_with([',', '=']) && !after.starts_with("do")
            {
                continue;
            }
            let within = prefixes
                .iter()
                .filter(|(all, _)| all.contains(&whole.start()));
            let prefix = within.fold(String::new(), |all, (_, one)| join(&all, one));
            let start = whole.end();
            let range = start..closing(text, start);
            let route = |method: &str, path: String, function| Route {
                method: method.to_string(),
                path,
                file: at,
                at: whole.start(),
                range: range.clone(),
                function,
            };
            if verb.contains("resource") {
                out.push(route("RESOURCE", join(&prefix, path), None));
                continue;
            }
            let method = match verb.as_str() {
                "route" | "any" | "all" | "match" | "handle" | "handlefunc" | "path"
                | "re_path" => "ANY",
                verb => verb,
            };
            out.push(route(&method.to_uppercase(), join(&prefix, path), None));
        }
        if file.path.file_stem().is_some_and(|stem| stem == "route") && file.family == "web" {
            let folder = file.path.parent().unwrap_or(Path::new(""));
            let parts: Vec<_> = folder
                .components()
                .map(|part| part.as_os_str().to_string_lossy().into_owned())
                .collect();
            let from = parts.iter().rposition(|part| part == "app");
            let inside = parts[from.map_or(parts.len(), |ix| ix + 1)..].iter();
            let path: Vec<_> = inside
                .filter(|part| !part.starts_with('('))
                .cloned()
                .collect();
            for (ix, function) in self.functions.iter().enumerate().skip(first) {
                if ["GET", "POST", "PUT", "PATCH", "DELETE"].contains(&function.name.as_str()) {
                    out.push(Route {
                        method: function.name.clone(),
                        path: join("", &path.join("/")),
                        file: at,
                        at: function.range.start,
                        range: function.range.start..function.range.start,
                        function: Some(ix),
                    });
                }
            }
        }
        self.routes.extend(out);
    }

    fn line(&self, file: usize, at: usize) -> usize {
        self.files[file].text[..at].matches('\n').count() + 1
    }

    pub fn place(&self, route: &Route) -> (PathBuf, usize) {
        let path = self.files[route.file].path.clone();
        (path, self.line(route.file, route.at))
    }

    fn resolve(&self, owner: &str, name: &str, from: (usize, &str)) -> Option<usize> {
        let all = self.names.get(&plain(name))?;
        let kind = self.files[from.0].family;
        let same = all
            .iter()
            .copied()
            .filter(|ix| self.files[self.functions[*ix].file].family == kind);
        let own = ["this", "self", "Self", "static", "cls"].contains(&owner);
        if owner.is_empty() || own {
            let near = same.clone().find(|ix| {
                let function = &self.functions[*ix];
                function.file == from.0 && (!own || function.owner == from.1)
            });
            let mut same = same.filter(|ix| own || self.functions[*ix].owner.is_empty());
            let only = || same.next().filter(|_| same.next().is_none());
            return near.or_else(only);
        }
        let wanted = plain(owner);
        let wanted = wanted.trim_start_matches('$');
        let score = |ix: &usize| {
            let function = &self.functions[*ix];
            let stem = self.files[function.file].path.file_stem();
            let stem = plain(&stem.unwrap_or_default().to_string_lossy());
            let (owner, stem) = (plain(&function.owner), stem.replace(['.', '-'], ""));
            [&owner, &stem]
                .into_iter()
                .filter(|name| !name.is_empty())
                .map(|name| match name.as_str() {
                    name if name == wanted => 3,
                    name if name.strip_suffix("controller") == Some(wanted) => 2,
                    name if wanted.len() > 2
                        && (name.contains(wanted) || wanted.contains(name)) =>
                    {
                        1
                    }
                    _ => 0,
                })
                .max()
                .unwrap_or(0)
        };
        same.filter(|ix| self.functions[*ix].owner != from.1 || from.1.is_empty())
            .max_by_key(|ix| (score(ix), std::cmp::Reverse(*ix)))
            .filter(|ix| score(ix) > 0)
    }

    fn touches(&self, text: &str) -> Vec<(usize, String, bool)> {
        let writes = |at: usize| {
            let end = text[at..].find([';', '{', '}']);
            let end = end.map_or(text.len(), |ix| at + ix);
            WRITES.is_match(&text[at..end])
        };
        let mut out = Vec::new();
        for found in TEXT.captures_iter(text) {
            let inner = found.iter().skip(1).flatten().next().expect("a text");
            let Some(verb) = QUERY.captures(inner.as_str()) else {
                continue;
            };
            let write = !["select", "with"].contains(&verb[1].to_lowercase().as_str());
            for (ix, table) in TABLE.captures_iter(inner.as_str()).enumerate() {
                out.push((inner.start(), table[2].to_string(), write && ix == 0));
            }
        }
        for found in BUILDER.captures_iter(text) {
            let at = found.get(0).expect("a match").start();
            let write = found[0].to_lowercase();
            let write = ["into", "update", "delete"]
                .iter()
                .any(|word| write.contains(word));
            out.push((at, found[1].to_string(), write || writes(at)));
        }
        for found in PRISMA.captures_iter(text) {
            let at = found.get(0).expect("a match").start();
            out.push((at, found[1].to_string(), writes(at)));
        }
        let changed: HashSet<_> = CHANGED
            .captures_iter(text)
            .map(|one| plain(&one[1]))
            .collect();
        for word in WORD.find_iter(text) {
            let name = word.as_str();
            let short = ["Repository", "Repo", "Model"]
                .iter()
                .find_map(|end| name.strip_suffix(end))
                .map(|name| name.trim_end_matches('s'));
            let table = self.tables.get(name).or_else(|| {
                let short = short.filter(|short| !short.is_empty())?;
                let same = |class: &&String| class.eq_ignore_ascii_case(short);
                self.tables.get(self.tables.keys().find(same)?)
            });
            if let Some(table) = table {
                let write = writes(word.start()) || changed.contains(&plain(name));
                out.push((word.start(), table.clone(), write));
            }
        }
        out
    }

    fn follow(
        &self,
        file: usize,
        range: Range<usize>,
        owner: &str,
        depth: usize,
        out: &mut (Vec<Step>, HashSet<usize>),
    ) {
        let Some(text) = self.files[file].text.get(range.clone()) else {
            return;
        };
        let start = range.start;
        let step = |what, at: usize| Step {
            what,
            depth,
            path: self.files[file].path.clone(),
            line: self.line(file, start + at),
        };
        let mut tables: Vec<(usize, String, bool)> = Vec::new();
        for (at, name, write) in self.touches(text) {
            match tables.iter_mut().find(|(_, known, _)| *known == name) {
                Some(known) => known.2 |= write,
                None => tables.push((at, name, write)),
            }
        }
        let mut calls = Vec::new();
        for whole in WORD.find_iter(text) {
            let name = whole.as_str();
            let after = text[whole.end()..].trim_start();
            let mut back = whole.start().saturating_sub(80);
            while !text.is_char_boundary(back) {
                back += 1;
            }
            let before = BEFORE.captures(&text[back..whole.start()]);
            let receiver = before
                .as_ref()
                .map_or("", |found| found.get(1).expect("a name").as_str());
            let route = depth == 0;
            if !after.starts_with('(') && !route || name.len() < 2 {
                continue;
            }
            if let Some(ix) = self.resolve(receiver, name, (file, owner)) {
                let inside = &self.functions[ix];
                if inside.file != file || !inside.range.contains(&(start + whole.start())) {
                    calls.push((whole.start(), ix));
                }
            }
        }
        let mut events: Vec<(usize, Result<usize, (String, bool)>)> = tables
            .into_iter()
            .map(|(at, name, write)| (at, Err((name, write))))
            .chain(calls.into_iter().map(|(at, ix)| (at, Ok(ix))))
            .collect();
        events.sort_by_key(|(at, _)| *at);
        for (at, event) in events {
            if out.0.len() >= MANY {
                return;
            }
            match event {
                Err((name, write)) => out.0.push(step(What::Table(name, write), at)),
                Ok(ix) => self.enter(ix, depth, out),
            }
        }
    }

    fn enter(&self, ix: usize, depth: usize, out: &mut (Vec<Step>, HashSet<usize>)) {
        if depth >= DEEP || !out.1.insert(ix) {
            return;
        }
        let function = &self.functions[ix];
        let name = if function.owner.is_empty() {
            function.name.clone()
        } else {
            format!("{}.{}", function.owner, function.name)
        };
        out.0.push(Step {
            what: What::Function(name),
            depth,
            path: self.files[function.file].path.clone(),
            line: self.line(function.file, function.range.start),
        });
        let range = function.range.clone();
        self.follow(function.file, range, &function.owner, depth + 1, out);
    }

    pub fn trace(&self, route: &Route) -> Vec<Step> {
        let mut out = (Vec::new(), HashSet::new());
        if let Some(function) = route.function {
            self.enter(function, 0, &mut out);
        } else if route.method == "RESOURCE" {
            let text = &self.files[route.file].text[route.range.clone()];
            let class = WORD.find(text).map_or("", |word| word.as_str());
            for name in ["index", "store", "show", "update", "destroy"] {
                if let Some(ix) = self.resolve(class, name, (route.file, "")) {
                    self.enter(ix, 0, &mut out);
                }
            }
        } else {
            self.follow(route.file, route.range.clone(), "", 0, &mut out);
        }
        out.0
    }

    pub fn find(&self, method: &str, url: &str) -> Option<&Route> {
        let path = url.split(['?', '#']).next().unwrap_or_default();
        let path = path.split_once("://").map_or(path, |(_, rest)| rest);
        let path = path.replace("{{", "").replace("}}", "");
        let wanted: Vec<_> = path.split('/').filter(|part| !part.is_empty()).collect();
        let fits = |route: &&Route| {
            let parts: Vec<_> = route
                .path
                .split('/')
                .filter(|part| !part.is_empty())
                .collect();
            let open = |part: &str| part.starts_with([':', '{', '<', '[', '*']);
            let same = [method, "ANY", "RESOURCE"].contains(&route.method.as_str());
            let extra = usize::from(route.method == "RESOURCE" && !wanted.ends_with(&parts));
            let end = wanted.len().saturating_sub(extra);
            same && !parts.is_empty()
                && parts.len() <= end
                && parts
                    .iter()
                    .zip(&wanted[end - parts.len()..end])
                    .all(|(part, have)| open(part) || part == have)
        };
        let fixed = |route: &&Route| {
            let parts = route.path.split('/').filter(|part| !part.is_empty());
            let (mut all, mut open) = (0, 0);
            for part in parts {
                all += 1;
                open += usize::from(part.starts_with([':', '{', '<', '[', '*']));
            }
            (all, std::cmp::Reverse(open))
        };
        self.routes.iter().filter(fits).max_by_key(fixed)
    }
}

impl Workspace {
    pub fn trace_route(
        &mut self,
        wanted: Option<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.root.clone() else {
            return self.toast("Open a project first", false, cx);
        };
        let hidden = search::excluded(&root, &settings::of(&root, "exclude", cx));
        self.toast("Reading the routes of the project…", false, cx);
        let work = git::query(cx, move || Arc::new(Code::read(&root, hidden)));
        cx.spawn_in(window, async move |this, cx| {
            let code = work.await;
            this.update_in(cx, |this, window, cx| {
                if code.routes.is_empty() {
                    let text = "No routes found. It reads Laravel, Express, Nest, Next, FastAPI, Flask, Django, Rails, Spring, Go and similar.";
                    return this.toast(text, true, cx);
                }
                let found = wanted.as_ref().and_then(|(method, url)| code.find(method, url));
                if let Some(route) = found {
                    return this.show_trace(&code, route, window, cx);
                }
                if let Some((method, url)) = &wanted {
                    this.toast(format!("No route fits {method} {url}. Choose it."), false, cx);
                }
                let entries = code.routes.iter().map(|route| {
                    let (path, line) = code.place(route);
                    let (code, own) = (code.clone(), route.clone());
                    Entry::new(
                        IconName::Link,
                        format!("{} {}", route.method, route.path),
                        format!("{}:{line}", this.shown(&path)),
                        move |this, window, cx| this.show_trace(&code, &own, window, cx),
                    )
                });
                let entries = entries.collect();
                this.pick("Follow which route to the database?".into(), entries, window, cx);
            })
            .ok();
        })
        .detach();
    }

    fn show_trace(
        &mut self,
        code: &Code,
        route: &Route,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let steps = code.trace(route);
        let (path, line) = code.place(route);
        let spots: Vec<_> = std::iter::once((path, line))
            .chain(steps.iter().map(|step| (step.path.clone(), step.line)))
            .map(|(path, line)| (path, Target::Line(line, 1)))
            .collect();
        let mut tables: Vec<(String, bool)> = Vec::new();
        let title = format!("{} {}", route.method, route.path);
        let labels = std::iter::once((IconName::Link, Color::Accent, title.clone())).chain(
            steps.iter().map(|step| {
                let space = "\u{2003}".repeat(step.depth + 1);
                match &step.what {
                    What::Function(name) => {
                        (IconName::Function, Color::Muted, format!("{space}{name}"))
                    }
                    What::Table(name, write) => {
                        match tables.iter_mut().find(|(known, _)| known == name) {
                            Some(known) => known.1 |= write,
                            None => tables.push((name.clone(), *write)),
                        }
                        let (verb, color) = if *write {
                            ("writes", Color::Warning)
                        } else {
                            ("reads", Color::Success)
                        };
                        (IconName::Table, color, format!("{space}{verb} {name}"))
                    }
                }
            }),
        );
        let mut entries: Vec<_> = labels
            .enumerate()
            .map(|(at, (icon, color, title))| {
                let (path, target) = &spots[at];
                let Target::Line(line, _) = target else {
                    unreachable!()
                };
                let detail = format!("{}:{line}", self.shown(path));
                let spots = spots.clone();
                let mut entry = Entry::new(icon, title, detail, move |this, window, cx| {
                    this.visit(spots.clone(), at, false, window, cx)
                });
                entry.color = color;
                entry
            })
            .collect();
        entries.extend(tables.iter().map(|(name, _)| {
            let table = name.clone();
            Entry::new(
                IconName::Database,
                format!("See the table {name} in Cryo"),
                "Columns, keys and indexes",
                move |this, window, cx| cryo::describe(table.clone(), this, window, cx),
            )
        }));
        let label = if tables.is_empty() {
            format!("{title} reaches no table that can be seen in the code")
        } else {
            format!("{title}, tables: {}", tables.len())
        };
        self.pick(label, entries, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(name: &str, files: &[(&str, &str)], method: &str, url: &str) -> String {
        let root = std::env::temp_dir().join(format!("editar-trace-{name}-{}", std::process::id()));
        for (path, text) in files {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let code = Code::read(&root, Gitignore::empty());
        std::fs::remove_dir_all(&root).unwrap();
        let Some(route) = code.find(method, url) else {
            return format!("none of {:?}", code.routes);
        };
        let steps = code.trace(route).into_iter().map(|step| match step.what {
            What::Function(name) => format!("{}{name}", step.depth),
            What::Table(name, write) => {
                format!("{}{}{name}", step.depth, if write { "!" } else { "?" })
            }
        });
        format!("{} {}", route.path, steps.collect::<Vec<_>>().join(" "))
    }

    #[test]
    fn follows_laravel() {
        let files = [
            (
                "routes/api.php",
                "<?php\nRoute::get('/orders/{id}', [OrderController::class, 'show'])->name('orders.show');\nRoute::post('orders', 'OrderController@store');\nRoute::prefix('admin')->middleware('auth')->group(function () {\n    // don't\n    Route::group(['prefix' => 'v1'], function () {\n        Route::get('/', [UserController::class, 'index']);\n    });\n});\nRoute::apiResource('users', UserController::class);\n",
            ),
            (
                "app/Http/Controllers/OrderController.php",
                "<?php\nclass OrderController extends Controller\n{\n    public function __construct(private OrderService $orders) {}\n    public function show(int $id)\n    {\n        return $this->orders->find($id);\n    }\n    public function store(Request $request)\n    {\n        return Order::create($request->all());\n    }\n}\n",
            ),
            (
                "app/Http/Controllers/UserController.php",
                "<?php\nclass UserController extends Controller\n{\n    public function index() { return DB::table('people')->get(); }\n}\n",
            ),
            (
                "app/Services/OrderService.php",
                "<?php\nclass OrderService\n{\n    public function find($id)\n    {\n        $lines = DB::select('select * from order_lines where order_id = ?', [$id]);\n        return Order::where('id', $id)->first();\n    }\n}\n",
            ),
            (
                "app/Models/Order.php",
                "<?php\nclass Order extends Model\n{\n    protected $table = 'shop_orders';\n}\n",
            ),
        ];
        assert_eq!(
            seen("l1", &files, "GET", "{{base}}/api/orders/7?x=1"),
            "/orders/{id} 0OrderController.show 1OrderService.find 2?order_lines 2?shop_orders"
        );
        assert_eq!(
            seen("l2", &files, "POST", "http://x.test/api/orders"),
            "/orders 0OrderController.store 1!shop_orders"
        );
        assert_eq!(
            seen("l4", &files, "GET", "/api/admin/v1"),
            "/admin/v1 0UserController.index 1?people"
        );
        assert_eq!(
            seen("l3", &files, "GET", "/api/users"),
            "/users 0UserController.index 1?people"
        );
    }

    #[test]
    fn follows_javascript() {
        let files = [
            (
                "src/app.js",
                "const db = require('./db')\nasync function load(id) {\n  return db.query(`\n    SELECT * FROM carts JOIN items ON 1 = 1`, [id])\n}\nrouter.get('/carts/:id', auth, async (req, res) => {\n  res.json(await load(req.params.id))\n})\nrouter.delete('/carts/:id', remove)\nconst remove = async (req) => { await prisma.cart.delete({ where: {} }) }\n// app.get('/old', load)\nfetch.get('https://x.test/a', load)\n",
            ),
            (
                "app/api/pay/[id]/route.ts",
                "export async function POST() {\n  await db.insert(x).into('payments')\n}\n",
            ),
        ];
        assert_eq!(
            seen("j1", &files, "GET", "localhost:3000/carts/1"),
            "/carts/:id 0load 1?carts 1?items"
        );
        assert_eq!(
            seen("j2", &files, "DELETE", "/carts/1"),
            "/carts/:id 0remove 1!cart"
        );
        assert_eq!(
            seen("j3", &files, "POST", "/api/pay/3"),
            "/api/pay/[id] 0POST 1!payments"
        );
        assert!(seen("j4", &files, "GET", "/old").starts_with("none"));
    }

    #[test]
    fn follows_others() {
        let nest = [
            (
                "users.controller.ts",
                "@Controller('users')\nexport class UsersController {\n  constructor(private users: UsersService) {}\n  @Get(':id')\n  one(@Param('id') id: string) {\n    return this.users.one(id)\n  }\n}\n",
            ),
            (
                "users.service.ts",
                "export class UsersService {\n  one(id: string) {\n    return this.usersRepository.findOne(id)\n  }\n}\n",
            ),
            (
                "user.entity.ts",
                "@Entity('app_users')\nexport class User {\n  id: number\n}\n",
            ),
        ];
        assert_eq!(
            seen("n", &nest, "GET", "/users/4"),
            "/users/:id 0UsersController.one 1UsersService.one 2?app_users"
        );
        let python = [(
            "main.py",
            "class Item(Base):\n    __tablename__ = \"stock\"\n\n@app.get(\"/items/{id}\")\ndef item(id):\n    return find(id)\n\n@app.post(\"/items\")\ndef add():\n    session.execute(\"INSERT INTO log SELECT * FROM old\")\n\ndef find(id):\n    return session.query(Item).get(id)\n",
        )];
        assert_eq!(
            seen("p1", &python, "GET", "/items/4"),
            "/items/{id} 0item 1find 2?stock"
        );
        assert_eq!(
            seen("p2", &python, "POST", "/items"),
            "/items 0add 1!log 1?old"
        );
        let go = [
            (
                "main.go",
                "package main\n\nfunc main() {\n\tr.GET(\"/pets\", ListPets)\n}\n",
            ),
            (
                "pets.go",
                "package main\n\nfunc ListPets(c *gin.Context) {\n\trows := db.Query(\"SELECT id FROM pets\")\n}\n",
            ),
        ];
        assert_eq!(seen("g", &go, "GET", "/pets"), "/pets 0ListPets 1?pets");
    }
}
