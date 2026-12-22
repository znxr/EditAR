use std::{
    ops::Range,
    path::Path,
    sync::{OnceLock, RwLock},
};

use ropey::Rope;
use tree_sitter::{
    Language, Node, Parser, Point, Query, QueryCursor, StreamingIterator, TextProvider, Tree,
};

use gpui::Hsla;
use theme::SyntaxColors;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Plain,
    Keyword,
    Function,
    Type,
    String,
    Number,
    Comment,
    Operator,
    Punctuation,
    Constant,
    Bracket(u8),
    Tag(u8),
    Note(u8),
}

impl Kind {
    fn from_capture(name: &str) -> Option<Self> {
        Some(match name.split('.').next().unwrap_or(name) {
            "keyword" | "tag" | "include" | "conditional" | "repeat" => Self::Keyword,
            "function" | "method" => Self::Function,
            "type" | "constructor" | "attribute" | "module" | "namespace" => Self::Type,
            "string" | "character" => Self::String,
            "number" | "float" => Self::Number,
            "comment" => Self::Comment,
            "operator" | "property" | "label" => Self::Operator,
            "punctuation" | "delimiter" => Self::Punctuation,
            "constant" | "boolean" | "escape" => Self::Constant,
            "variable" if name == "variable.builtin" => Self::Constant,
            "text" if name == "text.title" => Self::Keyword,
            "text" if name == "text.literal" => Self::String,
            "text" => Self::Operator,
            "variable" | "embedded" | "none" => Self::Plain,
            _ => return None,
        })
    }

    pub fn color(self, colors: &SyntaxColors) -> Hsla {
        match self {
            Self::Plain => colors.identifier,
            Self::Keyword => colors.keyword,
            Self::Function => colors.function,
            Self::Type => colors.type_name,
            Self::String => colors.string,
            Self::Number => colors.number,
            Self::Comment => colors.comment,
            Self::Operator => colors.operator,
            Self::Punctuation => colors.punctuation,
            Self::Constant => colors.constant,
            Self::Bracket(depth) => [
                colors.type_name,
                colors.keyword,
                colors.function,
                colors.string,
                colors.number,
                colors.operator,
            ][depth as usize % 6],
            Self::Tag(tone) | Self::Note(tone) => [
                colors.type_name,
                colors.constant,
                colors.number,
                colors.function,
            ][tone as usize % 4],
        }
    }
}

type Compiled = (Language, Query, Vec<Option<Kind>>);

pub struct Lang {
    pub name: &'static str,
    pub id: &'static str,
    files: &'static [&'static str],
    pub comment: (&'static str, &'static str),
    grammar: Option<fn() -> Language>,
    queries: &'static [&'static str],
    compiled: OnceLock<Option<Compiled>>,
}

macro_rules! lang {
    ($name:literal, $id:literal, [$($file:literal),*], $open:literal, $close:literal) => {
        Lang { name: $name, id: $id, files: &[$($file),*], comment: ($open, $close), grammar: None, queries: &[], compiled: OnceLock::new() }
    };
    ($name:literal, $id:literal, [$($file:literal),*], $open:literal, $close:literal, $grammar:expr, [$($query:expr),*]) => {
        Lang { name: $name, id: $id, files: &[$($file),*], comment: ($open, $close), grammar: Some(|| $grammar.into()), queries: &[$($query),*], compiled: OnceLock::new() }
    };
}

use tree_sitter_javascript as js;
use tree_sitter_typescript as ts;

static PLAIN: Lang = lang!("Plain Text", "plaintext", [], "", "");
static PHP_ONLY: Lang = lang!(
    "PHP",
    "php",
    [],
    "//",
    "",
    tree_sitter_php::LANGUAGE_PHP_ONLY,
    [tree_sitter_php::HIGHLIGHTS_QUERY]
);
static BLADE: Lang = lang!("Blade", "blade", [".blade.php"], "{{--", "--}}");
static HTML: Lang = lang!(
    "HTML",
    "html",
    [".html", ".htm", ".svg", ".xml"],
    "<!--",
    "-->",
    tree_sitter_html::LANGUAGE,
    [tree_sitter_html::HIGHLIGHTS_QUERY]
);
static JAVASCRIPT: Lang = lang!(
    "JavaScript",
    "javascript",
    [".js", ".mjs", ".cjs"],
    "//",
    "",
    js::LANGUAGE,
    [js::HIGHLIGHT_QUERY, js::JSX_HIGHLIGHT_QUERY]
);
static CSS: Lang = lang!(
    "CSS",
    "css",
    [".css", ".pcss"],
    "/*",
    "*/",
    tree_sitter_css::LANGUAGE,
    [tree_sitter_css::HIGHLIGHTS_QUERY]
);
static PHP: Lang = lang!(
    "PHP",
    "php",
    [".php", ".phtml"],
    "//",
    "",
    tree_sitter_php::LANGUAGE_PHP,
    [tree_sitter_php::HIGHLIGHTS_QUERY]
);

static OTHERS: [Lang; 41] = [
    lang!(
        "Vue",
        "vue",
        [".vue"],
        "<!--",
        "-->",
        tree_sitter_html::LANGUAGE,
        [tree_sitter_html::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "Svelte",
        "svelte",
        [".svelte"],
        "<!--",
        "-->",
        tree_sitter_html::LANGUAGE,
        [tree_sitter_html::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "JavaScript JSX",
        "javascriptreact",
        [".jsx"],
        "//",
        "",
        js::LANGUAGE,
        [js::HIGHLIGHT_QUERY, js::JSX_HIGHLIGHT_QUERY]
    ),
    lang!(
        "TypeScript",
        "typescript",
        [".ts", ".mts", ".cts"],
        "//",
        "",
        ts::LANGUAGE_TYPESCRIPT,
        [js::HIGHLIGHT_QUERY, ts::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "TypeScript JSX",
        "typescriptreact",
        [".tsx"],
        "//",
        "",
        ts::LANGUAGE_TSX,
        [
            js::HIGHLIGHT_QUERY,
            js::JSX_HIGHLIGHT_QUERY,
            ts::HIGHLIGHTS_QUERY
        ]
    ),
    lang!(
        "SCSS",
        "scss",
        [".scss"],
        "//",
        "",
        tree_sitter_css::LANGUAGE,
        [tree_sitter_css::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "Less",
        "less",
        [".less"],
        "//",
        "",
        tree_sitter_css::LANGUAGE,
        [tree_sitter_css::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "JSON",
        "json",
        [
            ".json",
            ".jsonc",
            ".webmanifest",
            ".prettierrc",
            ".eslintrc",
            "composer.lock"
        ],
        "//",
        "",
        tree_sitter_json::LANGUAGE,
        [tree_sitter_json::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "YAML",
        "yaml",
        [".yml", ".yaml"],
        "#",
        "",
        tree_sitter_yaml::LANGUAGE,
        [tree_sitter_yaml::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "TOML",
        "toml",
        [".toml", "Cargo.lock"],
        "#",
        "",
        tree_sitter_toml_ng::LANGUAGE,
        [tree_sitter_toml_ng::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "Markdown",
        "markdown",
        [".md", ".mdx", ".markdown"],
        "<!--",
        "-->",
        tree_sitter_md::LANGUAGE,
        [tree_sitter_md::HIGHLIGHT_QUERY_BLOCK]
    ),
    lang!(
        "Shell",
        "shellscript",
        [
            ".sh",
            ".bash",
            ".zsh",
            ".bashrc",
            ".zshrc",
            ".env",
            ".env.example",
            "artisan.sh"
        ],
        "#",
        "",
        tree_sitter_bash::LANGUAGE,
        [tree_sitter_bash::HIGHLIGHT_QUERY]
    ),
    lang!(
        "Python",
        "python",
        [".py"],
        "#",
        "",
        tree_sitter_python::LANGUAGE,
        [tree_sitter_python::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "Rust",
        "rust",
        [".rs"],
        "//",
        "",
        tree_sitter_rust::LANGUAGE,
        [tree_sitter_rust::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "Go",
        "go",
        [".go"],
        "//",
        "",
        tree_sitter_go::LANGUAGE,
        [tree_sitter_go::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "Java",
        "java",
        [".java"],
        "//",
        "",
        tree_sitter_java::LANGUAGE,
        [tree_sitter_java::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "C",
        "c",
        [".c", ".h"],
        "//",
        "",
        tree_sitter_c::LANGUAGE,
        [tree_sitter_c::HIGHLIGHT_QUERY]
    ),
    lang!("SQL", "sql", [".sql"], "--", ""),
    lang!(
        "Dockerfile",
        "dockerfile",
        ["Dockerfile", ".dockerfile"],
        "#",
        ""
    ),
    lang!("Ruby", "ruby", [".rb"], "#", ""),
    lang!("C++", "cpp", [".cpp", ".cc", ".hpp", ".cxx"], "//", ""),
    lang!("C#", "csharp", [".cs"], "//", ""),
    lang!("Lua", "lua", [".lua"], "--", ""),
    lang!("Kotlin", "kotlin", [".kt", ".kts"], "//", ""),
    lang!("Swift", "swift", [".swift"], "//", ""),
    lang!("Dart", "dart", [".dart"], "//", ""),
    lang!("Elixir", "elixir", [".ex", ".exs"], "#", ""),
    lang!("Zig", "zig", [".zig"], "//", ""),
    lang!("Haskell", "haskell", [".hs"], "--", ""),
    lang!("Scala", "scala", [".scala"], "//", ""),
    lang!("Perl", "perl", [".pl", ".pm"], "#", ""),
    lang!("R", "r", [".r", ".R"], "#", ""),
    lang!("Terraform", "terraform", [".tf", ".tfvars"], "#", ""),
    lang!("GraphQL", "graphql", [".graphql", ".gql"], "#", ""),
    lang!("Prisma", "prisma", [".prisma"], "//", ""),
    lang!("Protobuf", "proto", [".proto"], "//", ""),
    lang!("Nix", "nix", [".nix"], "#", ""),
    lang!("LaTeX", "latex", [".tex", ".bib"], "%", ""),
    lang!("Astro", "astro", [".astro"], "//", ""),
    lang!("Makefile", "makefile", ["Makefile", ".mk"], "#", ""),
    lang!("HTTP", "http", [".http", ".rest"], "#", ""),
];

static ASSOCIATED: RwLock<Vec<(String, &'static Lang)>> = RwLock::new(Vec::new());

pub fn associate(wanted: &serde_json::Value) {
    let found = wanted
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(pattern, id)| {
            let end = pattern.rsplit('/').next()?.trim_start_matches('*');
            let lang = Lang::all().find(|lang| Some(lang.id) == id.as_str())?;
            (!end.is_empty() && !end.contains(['*', '?', '{', '[']))
                .then(|| (end.to_string(), lang))
        });
    if let Ok(mut all) = ASSOCIATED.write() {
        *all = found.collect();
    }
}

pub fn name_of(id: &str) -> Option<&'static str> {
    Lang::all().find(|lang| lang.id == id).map(|lang| lang.name)
}

impl Lang {
    pub fn all() -> impl Iterator<Item = &'static Lang> {
        [&BLADE, &PHP, &HTML, &CSS, &JAVASCRIPT]
            .into_iter()
            .chain(&OTHERS)
            .chain([&PLAIN])
    }

    pub fn for_path(path: &Path) -> &'static Lang {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let name = if name.starts_with(".env") {
            ".env".into()
        } else {
            name
        };
        if let Some((_, lang)) = ASSOCIATED.read().ok().and_then(|all| {
            all.iter()
                .find(|(end, _)| name.ends_with(end.as_str()))
                .cloned()
        }) {
            return lang;
        }
        Self::all()
            .find(|lang| lang.files.iter().any(|file| name.ends_with(file)))
            .unwrap_or(&PLAIN)
    }

    pub fn tree(&self, text: &str) -> Option<Tree> {
        let mut parser = Parser::new();
        parser.set_language(&self.grammar?()).ok()?;
        parser.parse(text, None)
    }

    fn compiled(&self) -> Option<&Compiled> {
        self.compiled
            .get_or_init(|| {
                let language = self.grammar?();
                let query = Query::new(&language, &self.queries.join("\n"))
                    .inspect_err(|error| eprintln!("editar: {} highlights: {error}", self.name))
                    .ok()?;
                let kinds = query
                    .capture_names()
                    .iter()
                    .map(|name| Kind::from_capture(name))
                    .collect();
                Some((language, query, kinds))
            })
            .as_ref()
    }
}

struct Chunks<'a>(&'a Rope);

impl<'a> TextProvider<&'a [u8]> for Chunks<'a> {
    type I = std::iter::Map<ropey::iter::Chunks<'a>, fn(&'a str) -> &'a [u8]>;
    fn text(&mut self, node: Node) -> Self::I {
        let range = node.byte_range();
        let end = range.end.min(self.0.len_bytes());
        self.0
            .byte_slice(range.start.min(end)..end)
            .chunks()
            .map(str::as_bytes)
    }
}

pub fn point(rope: &Rope, byte: usize) -> Point {
    let row = rope.byte_to_line(byte);
    Point::new(row, byte - rope.line_to_byte(row))
}

#[derive(Clone)]
struct Layer {
    lang: &'static Lang,
    tree: Tree,
}

#[derive(Clone, Default)]
pub struct Syntax {
    layers: Vec<Layer>,
    marks: Vec<(Range<usize>, Kind)>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Scope {
    pub header: usize,
    pub end: usize,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Symbol {
    pub name: String,
    pub function: bool,
    pub at: usize,
    pub depth: usize,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Contract {
    pub name: String,
    pub owner: String,
    pub header: String,
}

fn line_indent(rope: &Rope, line: usize) -> Option<usize> {
    let mut width = 0;
    for c in rope.line(line).chars() {
        match c {
            ' ' => width += 1,
            '\t' => width += 4,
            c if c.is_whitespace() => return None,
            _ => return Some(width),
        }
    }
    None
}

fn symbol(rope: &Rope, node: Node, markup: bool) -> Option<Symbol> {
    let kind = node.kind();
    let declares = ["_declaration", "_definition", "_item"]
        .iter()
        .any(|end| kind.ends_with(end));
    let named = |field: &str| node.child_by_field_name(field);
    let name = match kind {
        "variable_declarator" => {
            let value = named("value")?.kind();
            named("name").filter(|_| value.contains("function"))?
        }
        "impl_item" => named("type")?,
        "internal_module" | "module" => named("name")?,
        "element" if markup => node.named_child(0)?.named_child(0)?,
        "rule_set" | "media_statement" if markup => node.named_child(0)?,
        "section" => node
            .named_child(0)
            .filter(|node| node.kind().ends_with("heading"))?
            .named_child(1)?,
        "pair" | "block_mapping_pair" if markup => named("key")?,
        _ if declares => named("name")?,
        _ => return None,
    };
    let text = rope
        .byte_slice(name.byte_range().start..name.byte_range().end.min(rope.len_bytes()))
        .to_string();
    let name_text: String = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_matches('"')
        .chars()
        .take(60)
        .collect();
    let function =
        kind == "variable_declarator" || kind.contains("function") || kind.contains("method");
    (!name_text.is_empty()).then(|| Symbol {
        name: name_text,
        function,
        at: name.start_byte(),
        depth: 0,
    })
}

fn ancestors(root: Node, at: usize) -> Vec<Node> {
    let mut out = Vec::new();
    let mut cursor = root.walk();
    while cursor.goto_first_child_for_byte(at).is_some() {
        let node = cursor.node();
        if node.start_byte() > at {
            break;
        }
        out.push(node);
    }
    out
}

impl Syntax {
    pub fn node(&self, range: &Range<usize>) -> Option<Node<'_>> {
        let nodes = self
            .layers
            .iter()
            .flat_map(|layer| ancestors(layer.tree.root_node(), range.start));
        nodes
            .filter(|node| node.start_byte() <= range.start && node.end_byte() >= range.end)
            .min_by_key(|node| node.byte_range().len())
    }

    pub fn functions(&self, rope: &Rope) -> Vec<usize> {
        let mut out = Vec::new();
        for layer in &self.layers {
            let mut cursor = layer.tree.walk();
            'tree: loop {
                if symbol(rope, cursor.node(), false).is_some_and(|found| found.function) {
                    out.push(cursor.node().start_byte());
                }
                if cursor.goto_first_child() {
                    continue;
                }
                while !cursor.goto_next_sibling() {
                    if !cursor.goto_parent() {
                        break 'tree;
                    }
                }
            }
        }
        out.sort();
        out.dedup();
        out
    }

    pub fn around(&self, range: &Range<usize>) -> Option<Range<usize>> {
        let nodes = self
            .layers
            .iter()
            .flat_map(|layer| ancestors(layer.tree.root_node(), range.start));
        nodes
            .map(|node| node.byte_range())
            .filter(|node| node.start <= range.start && node.end >= range.end && node != range)
            .min_by_key(|node| node.len())
    }

    pub fn scopes(&self, rope: &Rope, line: usize) -> Vec<Scope> {
        let start = rope.line_to_byte(line);
        let text = rope.line(line);
        let first = text.chars().position(|c| !c.is_whitespace()).unwrap_or(0);
        let at = start + text.char_to_byte(first);
        let closes = matches!(text.chars().nth(first), Some('}' | ')' | ']' | '<' | '@'));
        let mut found: Vec<Scope> = Vec::new();
        for layer in &self.layers {
            for node in ancestors(layer.tree.root_node(), at) {
                let (from, to) = (node.start_position(), node.end_position());
                let end = if to.column == 0 {
                    to.row.saturating_sub(1)
                } else {
                    to.row
                };
                if from.row >= line
                    || end < line
                    || node.named_child_count() == 0
                    || from.row >= rope.len_lines()
                {
                    continue;
                }
                let lead = rope
                    .line(from.row)
                    .chars()
                    .take_while(|c| *c == ' ' || *c == '\t')
                    .count();
                let header = node
                    .child_by_field_name("name")
                    .map_or(from.row, |name| name.start_position().row);
                let bare = rope
                    .line(header)
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .take(2)
                    .count()
                    < 2;
                if lead == from.column && header < line && !bare {
                    found.push(Scope {
                        header,
                        end: end.min(rope.len_lines() - 1),
                    });
                }
            }
        }
        found.sort_by_key(|scope| {
            (
                std::cmp::Reverse(scope.header),
                std::cmp::Reverse(scope.end),
            )
        });
        let own = (line..rope.len_lines())
            .take(20)
            .find_map(|line| line_indent(rope, line))
            .unwrap_or(usize::MAX);
        let mut room = if text.chars().all(char::is_whitespace) {
            own.max(1)
        } else {
            own
        };
        let mut out: Vec<Scope> = Vec::new();
        for scope in found {
            let width = line_indent(rope, scope.header).unwrap_or(0);
            if width < room || (out.is_empty() && closes && scope.end == line && width == room) {
                room = width;
                out.push(scope);
            }
        }
        out.reverse();
        out
    }

    pub fn path(&self, rope: &Rope, at: usize) -> Vec<Symbol> {
        let mut out: Vec<Symbol> = Vec::new();
        for layer in &self.layers {
            let root = layer.tree.root_node();
            let mut cursor = root.walk();
            let space = root
                .children(&mut cursor)
                .take_while(|node| node.start_byte() <= at)
                .filter(|node| node.kind() == "namespace_definition" && node.end_byte() < at)
                .last();
            out.extend(space.and_then(|node| symbol(rope, node, true)));
            out.extend(
                ancestors(root, at)
                    .into_iter()
                    .filter(|node| node.end_byte() > at)
                    .filter_map(|node| symbol(rope, node, true)),
            );
        }
        out.sort_by_key(|symbol| symbol.at);
        out.dedup_by_key(|symbol| symbol.at);
        out
    }

    pub fn is_broken(&self) -> bool {
        self.layers
            .iter()
            .any(|layer| layer.tree.root_node().has_error())
    }

    pub fn contracts(&self, rope: &Rope) -> Vec<Contract> {
        let mut out = Vec::new();
        for layer in &self.layers {
            let mut cursor = layer.tree.walk();
            let mut open: Vec<(usize, String)> = Vec::new();
            'tree: loop {
                let node = cursor.node();
                open.retain(|(end, _)| *end > node.start_byte());
                let exported = std::iter::successors(node.parent(), |node| node.parent())
                    .take(2)
                    .any(|parent| parent.kind() == "export_statement");
                let spec = match node.kind() {
                    "type_spec" | "enum_case" | "public_field_definition" => {
                        node.child_by_field_name("name")
                    }
                    "property_element" | "const_element" => node.named_child(0),
                    "variable_declarator" if exported => node.child_by_field_name("name"),
                    _ => None,
                };
                let spec = spec.map(|name| Symbol {
                    name: rope
                        .byte_slice(name.byte_range())
                        .to_string()
                        .trim_start_matches('$')
                        .to_string(),
                    function: false,
                    at: name.start_byte(),
                    depth: 0,
                });
                if let Some(mut found) = spec.or_else(|| symbol(rope, node, false)) {
                    found.name = found
                        .name
                        .split('<')
                        .next()
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    let holder = if node.kind() == "variable_declarator" {
                        node.child_by_field_name("value").unwrap_or(node)
                    } else {
                        node
                    };
                    let shape = [
                        "struct",
                        "enum",
                        "interface",
                        "type_alias",
                        "type_item",
                        "type_spec",
                        "union",
                    ]
                    .iter()
                    .any(|part| node.kind().contains(part));
                    let body = holder.child_by_field_name("body").filter(|_| !shape);
                    let member = [
                        "property_element",
                        "const_element",
                        "enum_case",
                        "variable_declarator",
                        "public_field_definition",
                    ]
                    .contains(&node.kind())
                        || node.kind().contains("const")
                        || node.kind().contains("static");
                    let value = holder
                        .child_by_field_name("value")
                        .or(holder.child_by_field_name("default_value"))
                        .filter(|_| member && body.is_none());
                    let whole = node
                        .parent()
                        .filter(|_| ["property_element", "const_element"].contains(&node.kind()))
                        .unwrap_or(node);
                    let end = body
                        .or(value)
                        .map_or(node.end_byte(), |body| body.start_byte())
                        .min(rope.len_bytes());
                    let end = if value.is_none() && member && body.is_none() {
                        (node.start_byte()..end)
                            .find(|at| rope.byte(*at) == b'=')
                            .unwrap_or(end)
                    } else {
                        end
                    };
                    let text = rope
                        .byte_slice(whole.start_byte()..end.max(whole.start_byte()))
                        .to_string();
                    let header = text
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                        .replace("( ", "(")
                        .replace(", )", ")")
                        .replace(",)", ")")
                        .replace(" )", ")");
                    let contract = std::iter::successors(node.parent(), |node| node.parent())
                        .find(|parent| {
                            parent.kind() == "trait_item" || parent.kind() == "impl_item"
                        })
                        .is_some_and(|parent| {
                            parent.kind() == "trait_item"
                                || parent.child_by_field_name("trait").is_some()
                        });
                    let start = if exported {
                        "export "
                    } else if contract {
                        "trait "
                    } else {
                        ""
                    };
                    let receiver = node.child_by_field_name("receiver").map(|part| {
                        rope.byte_slice(part.byte_range())
                            .to_string()
                            .split_whitespace()
                            .last()
                            .unwrap_or_default()
                            .trim_matches(['*', '(', ')'])
                            .to_string()
                    });
                    if node.kind() != "impl_item" && !node.kind().contains("namespace") {
                        out.push(Contract {
                            name: found.name.clone(),
                            owner: receiver
                                .or(open.last().map(|(_, name)| name.clone()))
                                .unwrap_or_default(),
                            header: format!(
                                "{start}{}",
                                header.chars().take(1500).collect::<String>()
                            ),
                        });
                    }
                    let inner = !node.kind().contains("function")
                        && !node.kind().contains("method")
                        && node.kind() != "variable_declarator";
                    if !inner {
                        while !cursor.goto_next_sibling() {
                            if !cursor.goto_parent() {
                                break 'tree;
                            }
                        }
                        continue;
                    }
                    open.push((node.end_byte(), found.name));
                }
                if cursor.goto_first_child() {
                    continue;
                }
                while !cursor.goto_next_sibling() {
                    if !cursor.goto_parent() {
                        break 'tree;
                    }
                }
            }
        }
        out
    }

    pub fn outline(&self, rope: &Rope) -> Vec<Symbol> {
        let mut out = Vec::new();
        for layer in &self.layers {
            let mut cursor = layer.tree.walk();
            let mut open: Vec<usize> = Vec::new();
            'tree: loop {
                let node = cursor.node();
                open.retain(|end| *end > node.start_byte());
                if let Some(found) = symbol(rope, node, false) {
                    out.push(Symbol {
                        depth: open.len(),
                        ..found
                    });
                    open.push(node.end_byte());
                }
                if cursor.goto_first_child() {
                    continue;
                }
                while !cursor.goto_next_sibling() {
                    if !cursor.goto_parent() {
                        break 'tree;
                    }
                }
            }
        }
        out.sort_by_key(|symbol| symbol.at);
        out
    }

    pub fn parse(rope: &Rope, lang: &'static Lang, old: Option<&Syntax>) -> Self {
        let mut this = Self::default();
        if std::ptr::eq(lang, &BLADE) {
            this.parse_blade(rope);
        } else {
            let old = old
                .and_then(|old| old.layers.first())
                .filter(|layer| std::ptr::eq(layer.lang, lang));
            this.push(rope, lang, &[], old.map(|layer| &layer.tree));
        }
        if std::ptr::eq(lang, &PHP) {
            let text = this.ranges(0, &["text"]);
            if !text.is_empty() {
                this.push(rope, &HTML, &text, None);
            }
        }
        if let Some(html) = this
            .layers
            .iter()
            .position(|layer| ["html", "vue", "svelte"].contains(&layer.lang.id))
        {
            let typed = this.layers[html].lang.id != "html"
                && rope.len_bytes() < 1_000_000
                && rope.to_string().contains("lang=\"ts\"");
            let script = if typed {
                Lang::for_path("a.ts".as_ref())
            } else {
                &JAVASCRIPT
            };
            for (element, lang) in [("script_element", script), ("style_element", &CSS)] {
                for range in this.ranges(html, &[element, "raw_text"]) {
                    this.push(rope, lang, &[range], None);
                }
            }
        }
        this
    }

    fn push(
        &mut self,
        rope: &Rope,
        lang: &'static Lang,
        ranges: &[Range<usize>],
        old: Option<&Tree>,
    ) {
        let Some((language, ..)) = lang.compiled() else {
            return;
        };
        let mut parser = Parser::new();
        let ranges: Vec<_> = ranges
            .iter()
            .map(|range| tree_sitter::Range {
                start_byte: range.start,
                end_byte: range.end,
                start_point: point(rope, range.start),
                end_point: point(rope, range.end),
            })
            .collect();
        if parser.set_language(language).is_err() || parser.set_included_ranges(&ranges).is_err() {
            return;
        }
        let mut read = |byte: usize, _: Point| {
            if byte >= rope.len_bytes() {
                return &[][..];
            }
            let (chunk, start, ..) = rope.chunk_at_byte(byte);
            &chunk.as_bytes()[byte - start..]
        };
        if let Some(tree) = parser.parse_with_options(&mut read, old, None) {
            self.layers.push(Layer { lang, tree });
        }
    }

    fn ranges(&self, layer: usize, path: &[&str]) -> Vec<Range<usize>> {
        let mut out = Vec::new();
        let mut cursor = self.layers[layer].tree.walk();
        loop {
            let node = cursor.node();
            let hit = node.kind() == path[path.len() - 1]
                && (path.len() == 1 || node.parent().is_some_and(|node| node.kind() == path[0]));
            if hit && !node.byte_range().is_empty() {
                out.push(node.byte_range());
            }
            if !hit && cursor.goto_first_child() {
                continue;
            }
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    return out;
                }
            }
        }
    }

    fn parse_blade(&mut self, rope: &Rope) {
        let text = rope.to_string();
        let mut html = Vec::new();
        let mut start = 0;
        for (outer, inner, kind) in blade_islands(&text) {
            if start < outer.start {
                html.push(start..outer.start);
            }
            start = outer.end;
            self.marks.push((outer, kind));
            if !inner.is_empty() {
                self.marks.push((inner.clone(), Kind::Plain));
                self.push(rope, &PHP_ONLY, &[inner], None);
            }
        }
        if start < text.len() || html.is_empty() {
            html.push(start..text.len());
        }
        self.push(rope, &HTML, &html, None);
    }

    pub fn edit(&mut self, edit: &tree_sitter::InputEdit) {
        for layer in &mut self.layers {
            layer.tree.edit(edit);
        }
        let shift = |byte: usize| {
            if byte >= edit.old_end_byte {
                byte - edit.old_end_byte + edit.new_end_byte
            } else {
                byte.min(edit.new_end_byte.max(edit.start_byte))
            }
        };
        for (range, _) in &mut self.marks {
            if range.end > edit.start_byte {
                let begin = if range.start > edit.start_byte {
                    shift(range.start)
                } else {
                    range.start
                };
                *range = begin..shift(range.end).max(begin);
            }
        }
    }

    pub fn brackets(&self, range: Range<usize>) -> Vec<(usize, u8)> {
        fn visit(
            cursor: &mut tree_sitter::TreeCursor,
            range: &Range<usize>,
            depth: usize,
            nested: usize,
            out: &mut Vec<(usize, u8)>,
        ) {
            let parent = cursor.node();
            let mut level = depth;
            if nested > 400 {
                return;
            }
            if parent.child_count() > 24 {
                let opened = (0..4).filter_map(|ix| parent.child(ix)).any(|child| {
                    matches!(child.kind(), "(" | "[" | "{") && child.end_byte() <= range.start
                });
                if cursor.goto_first_child_for_byte(range.start).is_none() {
                    return;
                }
                level += opened as usize;
            } else if !cursor.goto_first_child() {
                return;
            }
            loop {
                let node = cursor.node();
                if node.start_byte() >= range.end {
                    break;
                }
                match node.kind() {
                    "(" | "[" | "{" => {
                        out.push((node.start_byte(), (level % 6) as u8));
                        level += 1;
                    }
                    ")" | "]" | "}" => {
                        level = level.saturating_sub(1);
                        out.push((node.start_byte(), (level % 6) as u8));
                    }
                    _ if node.end_byte() > range.start => {
                        visit(cursor, range, level, nested + 1, out)
                    }
                    _ => {}
                }
                if !cursor.goto_next_sibling() {
                    break;
                }
            }
            cursor.goto_parent();
        }
        let mut out = Vec::new();
        for layer in &self.layers {
            visit(&mut layer.tree.walk(), &range, 0, 0, &mut out);
        }
        out.retain(|(at, _)| range.contains(at));
        out
    }

    pub fn highlight(&self, rope: &Rope, range: Range<usize>) -> Vec<Kind> {
        let mut out = vec![Kind::Plain; range.len()];
        let mut paint = |span: Range<usize>, kind: Kind| {
            let start = span.start.max(range.start);
            let end = span.end.min(range.end);
            if start < end {
                out[start - range.start..end - range.start].fill(kind);
            }
        };
        for (span, kind) in &self.marks {
            paint(span.clone(), *kind);
        }
        for layer in &self.layers {
            let Some((_, query, kinds)) = layer.lang.compiled() else {
                continue;
            };
            let root = layer.tree.root_node();
            if root.end_byte() <= range.start || root.start_byte() >= range.end {
                continue;
            }
            let mut spans = Vec::new();
            let mut cursor = QueryCursor::new();
            cursor.set_byte_range(range.clone());
            let mut matches = cursor.matches(query, root, Chunks(rope));
            while let Some(found) = matches.next() {
                for capture in found.captures() {
                    if let Some(kind) = kinds[capture.index as usize] {
                        let span = capture.node.byte_range();
                        spans.push((span.start, usize::MAX - span.end, found.pattern_index, kind));
                    }
                }
            }
            spans.sort_unstable_by_key(|(start, end, pattern, _)| (*start, *end, *pattern));
            for (start, end, _, kind) in spans {
                paint(start..usize::MAX - end, kind);
            }
        }
        out
    }
}

pub fn tag_comments(text: &str, kinds: &mut [Kind]) {
    static TAGS: OnceLock<regex::Regex> = OnceLock::new();
    let tags = TAGS.get_or_init(|| regex::Regex::new(r"\b(TODO|FIXME|BUG|HACK|XXX|WARN(?:ING)?|OPTIMIZE|NOTE|INFO|REVIEW)\b(?:\([^)\n]*\))?:?").expect("valid pattern"));
    for found in tags.captures_iter(text) {
        let (Some(whole), Some(word)) = (found.get(0), found.get(1)) else {
            continue;
        };
        if kinds[whole.start()] != Kind::Comment {
            continue;
        }
        let tone = match word.as_str() {
            "FIXME" | "BUG" => 1,
            "HACK" | "XXX" | "WARN" | "WARNING" => 2,
            "NOTE" | "INFO" | "REVIEW" => 3,
            _ => 0,
        };
        let line = text[whole.end()..]
            .find('\n')
            .map_or(text.len(), |end| whole.end() + end);
        let rest = &text[whole.end()..line];
        let end = ["*/", "--}}", "-->"]
            .iter()
            .filter_map(|close| rest.find(close))
            .min()
            .map_or(line, |at| whole.end() + at);
        for (ix, kind) in kinds[whole.start()..end].iter_mut().enumerate() {
            if *kind == Kind::Comment {
                *kind = if ix < whole.len() {
                    Kind::Tag(tone)
                } else {
                    Kind::Note(tone)
                };
            }
        }
    }
}

type Island = (Range<usize>, Range<usize>, Kind);

fn blade_islands(text: &str) -> Vec<Island> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(found) = text[at..].find(['{', '@', '<']) {
        let start = at + found;
        let rest = &text[start..];
        let wrapped = [
            ("{{--", "--}}", Kind::Comment),
            ("{{", "}}", Kind::Keyword),
            ("{!!", "!!}", Kind::Keyword),
            ("<?php", "?>", Kind::Keyword),
            ("@php\n", "@endphp", Kind::Keyword),
        ]
        .into_iter()
        .find(|(open, ..)| rest.starts_with(open));
        if let Some((open, close, kind)) = wrapped {
            let inner = start + open.len();
            let end = text[inner..]
                .find(close)
                .map_or(text.len(), |ix| inner + ix);
            at = (end + close.len()).min(text.len());
            let inner = if kind == Kind::Comment {
                end..end
            } else {
                inner..end
            };
            out.push((start..at, inner, kind));
            continue;
        }
        at = start + 1;
        let word = rest[1..]
            .find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap_or(rest.len() - 1);
        let glued =
            start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'@');
        if bytes[start] != b'@' || word == 0 || glued {
            continue;
        }
        at += word;
        let open = at + text[at..].bytes().take_while(|byte| *byte == b' ').count();
        let mut inner = at..at;
        if bytes.get(open) == Some(&b'(')
            && let Some(close) = closing_paren(&bytes[open..])
        {
            inner = open + 1..open + close;
            at = open + close + 1;
        }
        out.push((start..at, inner, Kind::Keyword));
    }
    out
}

fn closing_paren(bytes: &[u8]) -> Option<usize> {
    let (mut depth, mut quote, mut ix) = (0, None, 0);
    while ix < bytes.len() {
        match (quote, bytes[ix]) {
            (Some(_), b'\\') => ix += 1,
            (Some(open), byte) if open == byte => quote = None,
            (Some(_), _) => {}
            (None, byte @ (b'\'' | b'"')) => quote = Some(byte),
            (None, b'(') => depth += 1,
            (None, b')') => {
                depth -= 1;
                if depth == 0 {
                    return Some(ix);
                }
            }
            _ => {}
        }
        ix += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind_at(path: &str, text: &str, needle: &str) -> Kind {
        let rope = Rope::from_str(text);
        let syntax = Syntax::parse(&rope, Lang::for_path(Path::new(path)), None);
        syntax.highlight(&rope, 0..text.len())[text.find(needle).unwrap()]
    }

    #[test]
    fn brackets_and_tags() {
        let rope = Rope::from_str("f(a[{b: (1)}]); // TODO(ana): fix it\n");
        let syntax = Syntax::parse(&rope, Lang::for_path("a.js".as_ref()), None);
        assert_eq!(
            syntax.brackets(0..rope.len_bytes()),
            [
                (1, 0),
                (3, 1),
                (4, 2),
                (8, 3),
                (10, 3),
                (11, 2),
                (12, 1),
                (13, 0)
            ]
        );
        assert_eq!(syntax.brackets(8..11), [(8, 3), (10, 3)]);
        let text = rope.to_string();
        let mut kinds = syntax.highlight(&rope, 0..text.len());
        tag_comments(&text, &mut kinds);
        assert_eq!(kinds[text.find("TODO").unwrap()], Kind::Tag(0));
        assert_eq!(kinds[text.find("fix").unwrap()], Kind::Note(0));
        assert_eq!(kinds[text.find("//").unwrap()], Kind::Comment);
    }

    #[test]
    fn scopes_and_symbols() {
        let text = "<?php\n\nnamespace App\\Models;\n\nclass User extends Model\n{\n    public function name(\n        string $a,\n    ) {\n        foreach ($a as $b) {\n            if ($b) {\n                run();\n            }\n        }\n    }\n\n    public function other() {}\n}\n";
        let rope = Rope::from_str(text);
        let syntax = Syntax::parse(&rope, Lang::for_path("a.php".as_ref()), None);
        let headers = |line: usize| {
            syntax
                .scopes(&rope, line)
                .iter()
                .map(|scope| (scope.header, scope.end))
                .collect::<Vec<_>>()
        };
        assert_eq!(headers(11), [(4, 17), (6, 14), (9, 13), (10, 12)]);
        assert_eq!(headers(14), [(4, 17), (6, 14)]);
        assert_eq!(headers(15), [(4, 17)]);
        assert_eq!(headers(4), []);
        let names = |at: usize| {
            syntax
                .path(&rope, at)
                .into_iter()
                .map(|symbol| symbol.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(text.find("run").unwrap()),
            ["App\\Models", "User", "name"]
        );
        let outline: Vec<_> = syntax
            .outline(&rope)
            .into_iter()
            .map(|symbol| (symbol.name, symbol.depth))
            .collect();
        assert_eq!(
            outline[1..],
            [
                ("User".to_string(), 0),
                ("name".to_string(), 1),
                ("other".to_string(), 1)
            ]
        );

        let python = Rope::from_str(
            "class A:\n    def b(self):\n        x = 1\n        y = 2\n        z = 3\n",
        );
        let syntax = Syntax::parse(&python, Lang::for_path("a.py".as_ref()), None);
        assert_eq!(
            syntax
                .scopes(&python, 4)
                .iter()
                .map(|scope| scope.header)
                .collect::<Vec<_>>(),
            [0, 1]
        );
    }

    #[test]
    fn every_query_compiles() {
        for lang in Lang::all().chain([&PHP_ONLY]) {
            assert_eq!(
                lang.grammar.is_some(),
                lang.compiled().is_some(),
                "{}",
                lang.name
            );
        }
    }

    #[test]
    fn embedded_languages() {
        let html =
            "<p class=\"a\">x</p><script>const a = 1;</script><style>b { color: red }</style>";
        assert_eq!(kind_at("a.html", html, "const"), Kind::Keyword);
        assert_eq!(kind_at("a.html", html, "color"), Kind::Operator);
        let php = "<div id=\"a\"><?php function foo() { return 'x'; } ?></div>";
        assert_eq!(kind_at("a.php", php, "div"), Kind::Keyword);
        assert_eq!(kind_at("a.php", php, "return"), Kind::Keyword);
        assert_eq!(kind_at("a.php", php, "'x'"), Kind::String);
    }

    #[test]
    fn blade() {
        let text = "@if($user->is('a)'))\n<a href=\"{{ route('home') }}\">me@site.com</a>{{-- note --}}@endif";
        assert_eq!(kind_at("a.blade.php", text, "@if"), Kind::Keyword);
        assert_eq!(kind_at("a.blade.php", text, "'a)'"), Kind::String);
        assert_eq!(kind_at("a.blade.php", text, "'home'"), Kind::String);
        assert_eq!(kind_at("a.blade.php", text, "href"), Kind::Type);
        assert_eq!(kind_at("a.blade.php", text, "note"), Kind::Comment);
        assert_eq!(kind_at("a.blade.php", text, "@site"), Kind::Plain);
        assert_eq!(kind_at("a.blade.php", text, "@endif"), Kind::Keyword);
    }
}
