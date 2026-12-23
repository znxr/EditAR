use std::{
    collections::HashSet,
    ops::Range,
    path::Path,
    sync::{OnceLock, RwLock},
};

use regex::Regex;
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
            "keyword" | "tag" | "include" | "conditional" | "repeat" | "exception" | "preproc"
            | "storageclass" | "import" => Self::Keyword,
            "function" | "method" => Self::Function,
            "type" | "constructor" | "attribute" | "module" | "namespace" => Self::Type,
            "string" | "character" => Self::String,
            "number" | "float" => Self::Number,
            "comment" => Self::Comment,
            "operator" | "property" | "label" | "field" => Self::Operator,
            "punctuation" | "delimiter" => Self::Punctuation,
            "constant" | "boolean" | "escape" => Self::Constant,
            "variable" if name == "variable.builtin" => Self::Constant,
            "text" if name == "text.title" => Self::Keyword,
            "text" if name == "text.literal" => Self::String,
            "text" => Self::Operator,
            "variable" | "embedded" | "none" | "parameter" => Self::Plain,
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

struct Words {
    block: &'static str,
    quotes: &'static str,
    fold: bool,
    list: &'static str,
    compiled: OnceLock<(Regex, HashSet<&'static str>)>,
}

type Compiled = (Language, Query, Vec<Option<Kind>>);

pub struct Lang {
    pub name: &'static str,
    pub id: &'static str,
    files: &'static [&'static str],
    pub comment: (&'static str, &'static str),
    grammar: Option<fn() -> Language>,
    queries: &'static [&'static str],
    words: Option<Words>,
    compiled: OnceLock<Option<Compiled>>,
}

macro_rules! lang {
    ($name:literal, $id:literal, [$($file:literal),*], $open:literal, $close:literal) => {
        Lang { name: $name, id: $id, files: &[$($file),*], comment: ($open, $close), grammar: None, queries: &[], words: None, compiled: OnceLock::new() }
    };
    ($name:literal, $id:literal, [$($file:literal),*], $open:literal, $close:literal, $grammar:expr, [$($query:expr),*]) => {
        Lang { name: $name, id: $id, files: &[$($file),*], comment: ($open, $close), grammar: Some(|| $grammar.into()), queries: &[$($query),*], words: None, compiled: OnceLock::new() }
    };
    ($name:literal, $id:literal, [$($file:literal),*], $open:literal, $close:literal, $block:literal, $quotes:literal, $fold:literal, $list:literal) => {
        Lang {
            words: Some(Words { block: $block, quotes: $quotes, fold: $fold, list: $list, compiled: OnceLock::new() }),
            name: $name, id: $id, files: &[$($file),*], comment: ($open, $close), grammar: None, queries: &[], compiled: OnceLock::new(),
        }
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
    [".html", ".htm", ".svg"],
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

static OTHERS: [Lang; 90] = [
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
        [".c"],
        "//",
        "",
        tree_sitter_c::LANGUAGE,
        [tree_sitter_c::HIGHLIGHT_QUERY]
    ),
    lang!(
        "C++",
        "cpp",
        [
            ".cpp", ".cc", ".cxx", ".c++", ".hpp", ".hh", ".hxx", ".h", ".ipp", ".ino", ".cu"
        ],
        "//",
        "",
        tree_sitter_cpp::LANGUAGE,
        [
            tree_sitter_c::HIGHLIGHT_QUERY,
            tree_sitter_cpp::HIGHLIGHT_QUERY
        ]
    ),
    lang!(
        "C#",
        "csharp",
        [".cs", ".csx"],
        "//",
        "",
        tree_sitter_c_sharp::LANGUAGE,
        [tree_sitter_c_sharp::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "Ruby",
        "ruby",
        [
            ".rb",
            ".rake",
            ".gemspec",
            ".ru",
            "Gemfile",
            "Rakefile",
            "Podfile",
            "Vagrantfile"
        ],
        "#",
        "",
        tree_sitter_ruby::LANGUAGE,
        [tree_sitter_ruby::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "Lua",
        "lua",
        [".lua", ".luau", ".rockspec"],
        "--",
        "",
        tree_sitter_lua::LANGUAGE,
        [tree_sitter_lua::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "Kotlin",
        "kotlin",
        [".kt", ".kts"],
        "//",
        "",
        tree_sitter_kotlin_ng::LANGUAGE,
        [include_str!("queries/kotlin.scm")]
    ),
    lang!(
        "Swift",
        "swift",
        [".swift"],
        "//",
        "",
        tree_sitter_swift::LANGUAGE,
        [tree_sitter_swift::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "Dart",
        "dart",
        [".dart"],
        "//",
        "",
        tree_sitter_dart::LANGUAGE,
        [tree_sitter_dart::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "Elixir",
        "elixir",
        [".ex", ".exs"],
        "#",
        "",
        tree_sitter_elixir::LANGUAGE,
        [tree_sitter_elixir::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "Erlang",
        "erlang",
        [".erl", ".hrl"],
        "%",
        "",
        tree_sitter_erlang::LANGUAGE,
        [tree_sitter_erlang::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "Zig",
        "zig",
        [".zig", ".zon"],
        "//",
        "",
        tree_sitter_zig::LANGUAGE,
        [tree_sitter_zig::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "Odin",
        "odin",
        [".odin"],
        "//",
        "",
        tree_sitter_odin::LANGUAGE,
        [tree_sitter_odin::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "Haskell",
        "haskell",
        [".hs"],
        "--",
        "",
        tree_sitter_haskell::LANGUAGE,
        [tree_sitter_haskell::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "Scala",
        "scala",
        [".scala", ".sc", ".sbt"],
        "//",
        "",
        tree_sitter_scala::LANGUAGE,
        [tree_sitter_scala::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "Groovy",
        "groovy",
        [".groovy", ".gradle", "Jenkinsfile"],
        "//",
        "",
        tree_sitter_groovy::LANGUAGE,
        [include_str!("queries/groovy.scm")]
    ),
    lang!(
        "Clojure",
        "clojure",
        [".clj", ".cljs", ".cljc", ".edn"],
        "; ",
        "",
        tree_sitter_clojure_orchard::LANGUAGE,
        [tree_sitter_clojure_orchard::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "Perl",
        "perl",
        [".pl", ".pm"],
        "#",
        "",
        ts_parser_perl::LANGUAGE,
        [ts_parser_perl::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "R",
        "r",
        [".r", ".R"],
        "#",
        "",
        tree_sitter_r::LANGUAGE,
        [tree_sitter_r::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "PowerShell",
        "powershell",
        [".ps1", ".psm1", ".psd1"],
        "#",
        "",
        tree_sitter_powershell::LANGUAGE,
        [tree_sitter_powershell::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "Solidity",
        "solidity",
        [".sol"],
        "//",
        "",
        tree_sitter_solidity::LANGUAGE,
        [tree_sitter_solidity::HIGHLIGHT_QUERY]
    ),
    lang!(
        "GDScript",
        "gdscript",
        [".gd"],
        "#",
        "",
        tree_sitter_gdscript::LANGUAGE,
        [include_str!("queries/gdscript.scm")]
    ),
    lang!(
        "Dockerfile",
        "dockerfile",
        ["Dockerfile", ".dockerfile", "Containerfile"],
        "#",
        "",
        tree_sitter_containerfile::LANGUAGE,
        [tree_sitter_containerfile::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "Makefile",
        "makefile",
        ["Makefile", "makefile", ".mk"],
        "#",
        "",
        tree_sitter_make::LANGUAGE,
        [tree_sitter_make::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "CMake",
        "cmake",
        ["CMakeLists.txt", ".cmake"],
        "#",
        "",
        tree_sitter_cmake::LANGUAGE,
        [tree_sitter_cmake::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "Terraform",
        "terraform",
        [".tf", ".tfvars", ".hcl"],
        "#",
        "",
        tree_sitter_hcl::LANGUAGE,
        [include_str!("queries/hcl.scm")]
    ),
    lang!(
        "Nix",
        "nix",
        [".nix"],
        "#",
        "",
        tree_sitter_nix::LANGUAGE,
        [tree_sitter_nix::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "GraphQL",
        "graphql",
        [".graphql", ".gql"],
        "#",
        "",
        tree_sitter_graphql::LANGUAGE,
        [include_str!("queries/graphql.scm")]
    ),
    lang!(
        "Prisma",
        "prisma",
        [".prisma"],
        "//",
        "",
        tree_sitter_prisma_io::LANGUAGE,
        [include_str!("queries/prisma.scm")]
    ),
    lang!(
        "Protobuf",
        "proto",
        [".proto"],
        "//",
        "",
        tree_sitter_proto::LANGUAGE,
        [tree_sitter_proto::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "INI",
        "ini",
        [
            ".ini",
            ".conf",
            ".cfg",
            ".properties",
            ".editorconfig",
            ".gitconfig",
            ".desktop",
            ".service"
        ],
        "#",
        "",
        tree_sitter_ini::LANGUAGE,
        [tree_sitter_ini::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "XML",
        "xml",
        [
            ".xml", ".xsd", ".xsl", ".xslt", ".plist", ".xaml", ".csproj", ".fsproj", ".vbproj",
            ".props", ".resx"
        ],
        "<!--",
        "-->",
        tree_sitter_xml::LANGUAGE_XML,
        [tree_sitter_xml::XML_HIGHLIGHT_QUERY]
    ),
    lang!(
        "Astro",
        "astro",
        [".astro"],
        "<!--",
        "-->",
        tree_sitter_html::LANGUAGE,
        [tree_sitter_html::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "Twig",
        "twig",
        [".twig", ".jinja", ".jinja2", ".j2"],
        "{#",
        "#}",
        tree_sitter_html::LANGUAGE,
        [tree_sitter_html::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "Handlebars",
        "handlebars",
        [".hbs", ".handlebars", ".mustache"],
        "{{!--",
        "--}}",
        tree_sitter_html::LANGUAGE,
        [tree_sitter_html::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "EJS",
        "ejs",
        [".ejs"],
        "<%#",
        "%>",
        tree_sitter_html::LANGUAGE,
        [tree_sitter_html::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "ERB",
        "erb",
        [".erb"],
        "<%#",
        "%>",
        tree_sitter_html::LANGUAGE,
        [tree_sitter_html::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "Razor",
        "razor",
        [".cshtml", ".razor"],
        "@*",
        "*@",
        tree_sitter_html::LANGUAGE,
        [tree_sitter_html::HIGHLIGHTS_QUERY]
    ),
    lang!(
        "SQL",
        "sql",
        [".sql", ".psql", ".pgsql"],
        "--",
        "",
        "/* */",
        "'\"`",
        true,
        "select from where insert into values update set delete create table view index unique primary key foreign references constraint default not null and or in is like ilike between exists case when then else end as on join inner left right full outer cross natural using group by order having limit offset fetch union all distinct alter add drop column rename to truncate begin commit rollback transaction savepoint grant revoke trigger function procedure returns return declare if elsif loop while for each row before after execute with recursive materialized schema database use show explain analyze cascade restrict check asc desc nulls first last over partition window rows range int integer bigint smallint tinyint serial bigserial numeric decimal real float double precision char varchar nvarchar text boolean bool date time timestamp timestamptz datetime interval json jsonb uuid blob bytea enum array true false auto_increment engine charset collate language replace temporary temp conflict do nothing returning call go exec top print cast"
    ),
    lang!(
        "LaTeX",
        "latex",
        [".tex", ".bib", ".sty", ".cls"],
        "%",
        "",
        "",
        "",
        false,
        ""
    ),
    lang!(
        "Julia",
        "julia",
        [".jl"],
        "#",
        "",
        "#= =#",
        "\"`",
        false,
        "abstract baremodule begin break catch const continue do else elseif end export finally for function global if import in isa let local macro module mutable primitive quote return struct try type using where while true false nothing missing"
    ),
    lang!(
        "OCaml",
        "ocaml",
        [".ml", ".mli", ".mll", ".mly"],
        "(*",
        "*)",
        "",
        "\"",
        false,
        "and as assert begin class constraint do done downto else end exception external false for fun function functor if in include inherit initializer lazy let match method module mutable new nonrec object of open or private rec sig struct then to true try type val virtual when while with"
    ),
    lang!(
        "F#",
        "fsharp",
        [".fs", ".fsi", ".fsx"],
        "//",
        "",
        "(* *)",
        "\"",
        false,
        "and as assert begin class constraint do done downto else end exception external false for fun function functor if in include inherit initializer lazy let match method module mutable new nonrec object of open or private rec sig struct then to true try type val virtual when while with abstract default delegate elif extern finally global inline interface internal member namespace null override public return static upcast use void yield async task"
    ),
    lang!(
        "Objective-C",
        "objective-c",
        [".m", ".mm"],
        "//",
        "",
        "/* */",
        "'\"",
        false,
        "auto break case char const continue default do double else enum extern float for goto if inline int long register return short signed sizeof static struct switch typedef union unsigned void volatile while bool true false id self super nil Nil NULL YES NO BOOL instancetype nonatomic strong weak copy assign readonly readwrite atomic nullable nonnull in"
    ),
    lang!(
        "GLSL",
        "glsl",
        [
            ".glsl", ".vert", ".frag", ".comp", ".geom", ".tesc", ".tese"
        ],
        "//",
        "",
        "/* */",
        "\"",
        false,
        "auto break case char const continue default do double else enum extern float for goto if inline int long register return short signed sizeof static struct switch typedef union unsigned void volatile while bool true false in out inout uniform varying attribute layout precision highp mediump lowp discard vec2 vec3 vec4 ivec2 ivec3 ivec4 mat2 mat3 mat4 sampler2D samplerCube buffer shared"
    ),
    lang!(
        "HLSL",
        "hlsl",
        [".hlsl", ".fx", ".cginc", ".compute", ".shader"],
        "//",
        "",
        "/* */",
        "\"",
        false,
        "auto break case char const continue default do double else enum extern float for goto if inline int long register return short signed sizeof static struct switch typedef union unsigned void volatile while bool true false in out inout uniform cbuffer register discard float2 float3 float4 float3x3 float4x4 half half2 half3 half4 int2 int3 int4 uint uint2 uint3 uint4 matrix Texture2D SamplerState groupshared"
    ),
    lang!(
        "WGSL",
        "wgsl",
        [".wgsl"],
        "//",
        "",
        "/* */",
        "\"",
        false,
        "alias break case const const_assert continue continuing default diagnostic discard else enable fn for if let loop override requires return struct switch var while true false bool f16 f32 i32 u32 vec2 vec3 vec4 vec2f vec3f vec4f mat2x2 mat3x3 mat4x4 array atomic ptr sampler texture_2d"
    ),
    lang!(
        "Fortran",
        "fortran",
        [".f90", ".f95", ".f03", ".f08", ".f", ".for"],
        "!",
        "",
        "",
        "'\"",
        true,
        "program end module use implicit none integer real complex logical character parameter dimension allocatable allocate deallocate pointer target intent in out inout subroutine function call return contains interface type class procedure do while if then else elseif endif enddo select case default where forall exit cycle stop print read write open close format result pure elemental recursive only public private save data"
    ),
    lang!(
        "Pascal",
        "pascal",
        [".pas", ".pp", ".dpr", ".lpr"],
        "//",
        "",
        "{ }",
        "'",
        true,
        "program unit uses interface implementation initialization finalization begin end var const type array of record class object inherited constructor destructor procedure function property read write if then else case for to downto do while repeat until with try except finally raise nil not and or xor div mod in is as private protected public published virtual override string integer boolean real char true false"
    ),
    lang!(
        "Ada",
        "ada",
        [".adb", ".ads"],
        "--",
        "",
        "",
        "\"",
        true,
        "abort abs accept access all and array at begin body case constant declare delay delta digits do else elsif end entry exception exit for function generic goto if in is limited loop mod new not null of or others out package pragma private procedure protected raise range record rem renames return reverse select separate subtype task terminate then type until use when while with xor"
    ),
    lang!(
        "Nim",
        "nim",
        [".nim", ".nims", ".nimble"],
        "#",
        "",
        "#[ ]#",
        "\"",
        false,
        "addr and as asm bind block break case cast concept const continue converter defer discard distinct div do elif else end enum except export finally for from func if import in include interface is isnot iterator let macro method mixin mod nil not notin object of or out proc ptr raise ref return shl shr static template try tuple type using var when while xor yield true false int float string bool seq echo"
    ),
    lang!(
        "D",
        "d",
        [".d", ".di"],
        "//",
        "",
        "/* */",
        "'\"`",
        false,
        "auto break case char const continue default do double else enum extern float for goto if inline int long register return short signed sizeof static struct switch typedef union unsigned void volatile while bool true false abstract alias align asm assert body cast catch class debug delegate delete deprecated export final finally foreach foreach_reverse function immutable import in interface invariant is lazy mixin module new nothrow null out override package private protected public pure ref scope shared super synchronized template this throw try typeof uint ulong unittest version with string"
    ),
    lang!(
        "Crystal",
        "crystal",
        [".cr"],
        "#",
        "",
        "",
        "\"`",
        false,
        "abstract alias annotation as asm begin break case class def do else elsif end ensure enum extend false for fun if in include instance_sizeof lib macro module next nil of out pointerof private protected require rescue return select self sizeof struct super then true type typeof uninitialized union unless until verbatim when while with yield property getter setter"
    ),
    lang!(
        "V",
        "v",
        [".v", ".vsh"],
        "//",
        "",
        "/* */",
        "'\"`",
        false,
        "as asm assert atomic break const continue defer else enum false fn for global go goto if import in interface is isreftype lock match module mut none or pub return rlock select shared sizeof spawn static struct true type typeof union unsafe volatile int string bool f32 f64 i64 u8 u16 u32 u64"
    ),
    lang!(
        "Verilog",
        "verilog",
        [".sv", ".svh", ".vh"],
        "//",
        "",
        "/* */",
        "\"",
        false,
        "module endmodule input output inout wire reg logic assign always always_ff always_comb always_latch initial begin end if else case casez casex endcase default for while repeat forever function endfunction task endtask parameter localparam generate endgenerate genvar posedge negedge integer real time signed unsigned typedef struct enum packed interface endinterface modport class endclass package endpackage import export return int bit byte"
    ),
    lang!(
        "VHDL",
        "vhdl",
        [".vhd", ".vhdl"],
        "--",
        "",
        "",
        "\"",
        true,
        "library use entity is port generic in out inout buffer end architecture of signal variable constant type subtype array record begin process if then elsif else case when others for loop generate while wait until after component map function procedure return package body and or not xor nand nor rising_edge falling_edge std_logic std_logic_vector integer boolean downto to"
    ),
    lang!(
        "Assembly",
        "asm",
        [".asm", ".s", ".S", ".nasm"],
        ";",
        "",
        "/* */",
        "'\"",
        true,
        "mov movq movl lea push pop add sub mul imul div idiv inc dec neg not and or xor shl shr sar cmp test jmp je jne jz jnz jg jge jl jle ja jb call ret syscall int nop section segment global extern db dw dd dq resb resw resd resq equ byte word dword qword ptr ldr str b bl bx beq bne svc rax rbx rcx rdx rsi rdi rsp rbp r8 r9 r10 r11 r12 r13 r14 r15 eax ebx ecx edx esi edi esp ebp"
    ),
    lang!(
        "Visual Basic",
        "vb",
        [".vb", ".vbs", ".bas"],
        "'",
        "",
        "",
        "\"",
        true,
        "addhandler and andalso as boolean byref byval call case catch class const date decimal dim do double each else elseif end enum event exit false finally for friend function get handles if implements imports in inherits integer interface is isnot let lib like long loop me mod module mustinherit mustoverride mybase namespace new next not nothing object of on option optional or orelse overloads overridable overrides partial private property protected public raiseevent readonly redim rem return select set shared single static step stop string structure sub then throw to true try until using wend when while with xor"
    ),
    lang!(
        "Batch",
        "bat",
        [".bat", ".cmd"],
        "::",
        "",
        "",
        "\"",
        true,
        "rem echo set setlocal endlocal enabledelayedexpansion if else exist not defined errorlevel equ neq lss leq gtr geq for in do goto call exit off on pause shift start cd copy del move mkdir rmdir ren type cls title"
    ),
    lang!(
        "Fish",
        "fish",
        [".fish"],
        "#",
        "",
        "",
        "'\"",
        false,
        "and begin break builtin case command continue else end exec false for function if in not or return set source status string switch test true while abbr alias bind echo eval read"
    ),
    lang!(
        "Tcl",
        "tcl",
        [".tcl"],
        "#",
        "",
        "",
        "\"",
        false,
        "after append array break catch close continue default else elseif error eval exec exit expr file for foreach format global if incr info lappend lindex list llength namespace open package proc puts regexp regsub rename return set source split string switch then throw try unset uplevel upvar variable while"
    ),
    lang!(
        "Lisp",
        "lisp",
        [".lisp", ".lsp", ".cl", ".el", ".scm", ".ss", ".rkt"],
        ";",
        "",
        "#| |#",
        "\"",
        false,
        "and begin case cond define defconstant defmacro defparameter defstruct defun defvar defclass defmethod defgeneric defpackage do dolist dotimes else flet format if in-package lambda let let* letrec loop nil not or progn provide quote require return set! setf setq struct t unless values when"
    ),
    lang!(
        "Elm",
        "elm",
        [".elm"],
        "--",
        "",
        "{- -}",
        "\"",
        false,
        "alias as case else exposing if import in infix let module of port then type where"
    ),
    lang!(
        "Gleam",
        "gleam",
        [".gleam"],
        "//",
        "",
        "",
        "\"",
        false,
        "as assert auto case const delegate derive echo else fn if implement import let macro opaque panic pub test todo type use"
    ),
    lang!(
        "Haxe",
        "haxe",
        [".hx"],
        "//",
        "",
        "/* */",
        "'\"",
        false,
        "abstract break case cast catch class continue default do dynamic else enum extends extern false final for function if implements import in inline interface macro new null operator overload override package private public return static super switch this throw trace true try typedef untyped using var while"
    ),
    lang!(
        "CoffeeScript",
        "coffeescript",
        [".coffee"],
        "#",
        "",
        "### ###",
        "'\"`",
        false,
        "and break by catch class continue delete do else extends false finally for if in instanceof is isnt loop new no not null of off on or return super switch then this throw true try typeof undefined unless until when while yes yield async await import export from"
    ),
    lang!(
        "Vim script",
        "viml",
        [".vim", ".vimrc"],
        "\"",
        "",
        "",
        "'",
        false,
        "augroup autocmd break call catch command const continue echo echom else elseif endfor endfunction endif endtry endwhile execute filetype finally for function highlight if in inoremap let map nmap nnoremap noremap normal on off return set setlocal silent source syntax try unlet vmap vnoremap while"
    ),
    lang!(
        "Just",
        "just",
        [".just", "justfile", "Justfile"],
        "#",
        "",
        "",
        "'\"`",
        false,
        "alias export if else import mod set true false"
    ),
    lang!(
        "HTTP",
        "http",
        [".http", ".rest"],
        "#",
        "",
        "",
        "\"",
        false,
        "GET POST PUT PATCH DELETE HEAD OPTIONS TRACE CONNECT HTTP"
    ),
    lang!(
        "Diff",
        "diff",
        [".diff", ".patch"],
        "#",
        "",
        tree_sitter_diff::LANGUAGE,
        [include_str!("queries/diff.scm")]
    ),
    lang!(
        "reStructuredText",
        "restructuredtext",
        [".rst"],
        "..",
        "",
        tree_sitter_rst::LANGUAGE,
        [include_str!("queries/rst.scm")]
    ),
    lang!(
        "Pug",
        "pug",
        [".pug", ".jade"],
        "//",
        "",
        "",
        "'\"`",
        false,
        "html head title base link meta style body article section nav aside h1 h2 h3 h4 h5 h6 header footer address p hr pre blockquote ol ul menu li dl dt dd figure figcaption main div a em strong small code span br img iframe video audio source canvas svg table caption tbody thead tfoot tr td th form label input button select option textarea fieldset legend details summary dialog script template block extends include mixin if else unless each while case when default in doctype append prepend"
    ),
    lang!(
        "Raku",
        "raku",
        [".raku", ".rakumod", ".rakutest", ".p6", ".pm6"],
        "#",
        "",
        "",
        "'\"",
        false,
        "my our has is does role class grammar module package method submethod sub multi proto token rule regex returns return if elsif else unless with without for while until loop repeat given when default do gather take try CATCH die say put print use need require import export constant enum subset where and or not xor True False Nil self augment supersede last next redo BEGIN END Int Str Num Bool Array Hash List"
    ),
    lang!(
        "Log",
        "log",
        [".log"],
        "#",
        "",
        "",
        "\"",
        true,
        "error errors err fatal critical crit emergency alert panic exception failed failure fail warning warn notice info debug trace true false null"
    ),
    lang!(
        "Ignore file",
        "ignore",
        ["ignore"],
        "#",
        "",
        "",
        "",
        false,
        ""
    ),
];

type Own = (serde_json::Value, Vec<&'static Lang>);

static OWN: RwLock<Own> = RwLock::new((serde_json::Value::Null, Vec::new()));

pub fn learn(wanted: &serde_json::Value) {
    if OWN.read().is_ok_and(|own| own.0 == *wanted) {
        return;
    }
    let keep = |text: &str| -> &'static str { Box::leak(text.to_string().into_boxed_str()) };
    let made = wanted
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, spec)| {
            let text = |key: &str| keep(spec[key].as_str().unwrap_or_default());
            let like =
                Lang::built_in().find(|lang| lang.grammar.is_some() && spec["like"] == lang.name);
            let files = spec["files"].as_array().into_iter().flatten();
            let files: Vec<_> = files.filter_map(|file| file.as_str().map(keep)).collect();
            let comment = match text("comment") {
                "" => like.map_or(("", ""), |like| like.comment),
                comment => comment.split_once(' ').unwrap_or((comment, "")),
            };
            let words = like.is_none().then(|| Words {
                block: "",
                quotes: "\"",
                fold: false,
                list: text("keywords"),
                compiled: OnceLock::new(),
            });
            let lang: &'static Lang = Box::leak(Box::new(Lang {
                name: keep(name),
                id: keep(&crate::tickets::slug("", name)),
                files: Box::leak(files.into_boxed_slice()),
                comment,
                grammar: like.and_then(|like| like.grammar),
                queries: like.map_or(&[], |like| like.queries),
                words,
                compiled: OnceLock::new(),
            }));
            lang
        });
    let made = made.collect();
    if let Ok(mut own) = OWN.write() {
        *own = (wanted.clone(), made);
    }
}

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
        let own = OWN.read().map(|own| own.1.clone()).unwrap_or_default();
        own.into_iter().chain(Self::built_in())
    }

    pub fn grown() -> impl Iterator<Item = &'static str> {
        let mut names: Vec<_> = Self::built_in()
            .filter(|lang| lang.grammar.is_some())
            .map(|lang| lang.name)
            .collect();
        names.sort();
        names.dedup();
        names.into_iter()
    }

    fn built_in() -> impl Iterator<Item = &'static Lang> {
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
                let mut query = self.queries.join("\n");
                if !query.contains("@keyword") {
                    let words = (1..language.node_kind_count() as u16)
                        .filter(|id| {
                            !language.node_kind_is_named(*id) && language.node_kind_is_visible(*id)
                        })
                        .filter_map(|id| language.node_kind_for_id(id))
                        .filter(|word| {
                            word.len() > 1 && word.bytes().all(|byte| byte.is_ascii_lowercase())
                        })
                        .map(|word| format!("{word:?} @keyword\n"));
                    query.insert_str(0, &words.collect::<String>());
                }
                let query = query
                    .replace("#lua-match?", "#match?")
                    .replace("%u", "A-Z")
                    .replace("%d", "0-9")
                    .replace("@type .))", "@type))");
                let query = Query::new(&language, &query)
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

impl Words {
    fn marks(&self, lang: &Lang, text: &str) -> Vec<(Range<usize>, Kind)> {
        let (pattern, known) = self.compiled.get_or_init(|| {
            let pair = |open: &str, close: &str| {
                format!(
                    r"{}(?s:.*?)(?:{}|\z)",
                    regex::escape(open),
                    regex::escape(close)
                )
            };
            let (open, close) = lang.comment;
            let mut comments = vec![if open.is_empty() {
                r"\z.".into()
            } else if close.is_empty() {
                format!(r"{}[^\n]*", regex::escape(open))
            } else {
                pair(open, close)
            }];
            if let Some((open, close)) = self.block.split_once(' ') {
                comments.insert(0, pair(open, close));
            }
            let strings: String = self
                .quotes
                .chars()
                .map(|quote| format!(r"{quote}(?:[^{quote}\\\n]|\\.)*{quote}?|"))
                .collect();
            let pattern = format!(
                r"({})|({strings}'(?:\\.|[^'\\\n])')|(\b[0-9][\w.]*)|([\\@#]?[\p{{L}}_][\w*!?]*)|\\.",
                comments.join("|")
            );
            (
                Regex::new(&pattern).expect("valid pattern"),
                self.list.split(' ').collect(),
            )
        });
        let mut out = Vec::new();
        for found in pattern.captures_iter(text) {
            let Some((group, hit)) = (1..5).find_map(|ix| Some((ix, found.get(ix)?))) else {
                continue;
            };
            let word = hit.as_str();
            let kind = match group {
                1 => Kind::Comment,
                2 => Kind::String,
                3 => Kind::Number,
                _ if word.starts_with(['\\', '@', '#']) => Kind::Keyword,
                _ if known.contains(word)
                    || self.fold && known.contains(word.to_lowercase().as_str()) =>
                {
                    Kind::Keyword
                }
                _ if self.list.is_empty() => continue,
                _ if text[hit.end()..].starts_with('(') => Kind::Function,
                _ if !self.fold && word.starts_with(char::is_uppercase) => Kind::Type,
                _ => continue,
            };
            out.push((hit.range(), kind));
        }
        out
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
    pub until: usize,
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
        "method" | "singleton_method" | "class" => named("name")?,
        _ if declares => {
            let odin = ["procedure", "struct", "enum", "union"]
                .iter()
                .any(|start| kind.strip_suffix("_declaration") == Some(start));
            let first = || {
                let mut cursor = node.walk();
                let mut children = node.named_children(&mut cursor);
                children.find(|child| child.kind() == "expression" || child.kind() == "identifier")
            };
            let mut inner = named("name")
                .or(named("declarator"))
                .or_else(|| first().filter(|_| odin))?;
            while let Some(next) = inner.child_by_field_name("declarator") {
                inner = next;
            }
            inner
        }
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
    let function = kind == "variable_declarator"
        || ["function", "method", "procedure"]
            .iter()
            .any(|word| kind.contains(word));
    (!name_text.is_empty()).then(|| Symbol {
        name: name_text,
        function,
        at: name.start_byte(),
        until: node.end_byte(),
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
                    until: 0,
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
        } else if let Some(words) = &lang.words {
            this.marks = words.marks(lang, &rope.to_string());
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
        if let Some(html) = this.layers.iter().position(|layer| {
            [
                "html",
                "vue",
                "svelte",
                "astro",
                "twig",
                "handlebars",
                "ejs",
                "erb",
                "razor",
            ]
            .contains(&layer.lang.id)
        }) {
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
        let from = if self.layers.is_empty() {
            self.marks
                .partition_point(|(span, _)| span.end <= range.start)
        } else {
            0
        };
        for (span, kind) in &self.marks[from..] {
            if span.start >= range.end {
                break;
            }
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
    static TAGS: OnceLock<Regex> = OnceLock::new();
    let tags = TAGS.get_or_init(|| Regex::new(r"\b(TODO|FIXME|BUG|HACK|XXX|WARN(?:ING)?|OPTIMIZE|NOTE|INFO|REVIEW)\b(?:\([^)\n]*\))?:?").expect("valid pattern"));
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
    fn every_language_has_colors() {
        for (path, text, expected) in [
            (
                "a.cpp",
                "class Item : Base { int f() { return 1; } }; // x",
                "k class,t Item,k return,n 1,c //",
            ),
            (
                "a.cs",
                "class Item { string F() { return \"a\"; } }",
                "k class,t Item,f F,k return,s \"a",
            ),
            (
                "a.rb",
                "class Item\n  def total\n    return 1 # x\n  end\nend",
                "k class,k def,f total,n 1,c #",
            ),
            (
                "a.lua",
                "local a = 1 -- x\nprint('b')",
                "k local,n 1,c --,f print,s 'b",
            ),
            (
                "a.kt",
                "class Item { fun total(): Int { return 1 } } // x",
                "k class,t Item,k fun,f total,t Int,k return,n 1,c //",
            ),
            (
                "a.swift",
                "class Item { func total() -> Int { return 1 } }",
                "k class,k func,f total,t Int,k return,n 1",
            ),
            (
                "a.dart",
                "class Item { int total() { return 1; } }",
                "k class,t Item,k return,n 1",
            ),
            (
                "a.ex",
                "defmodule A do\n  # x\n  def go(a), do: 1\nend",
                "k defmodule,c #,k def,n 1",
            ),
            (
                "a.zig",
                "const a: u8 = 1; // x\nfn go() void {}",
                "k const,t u8,n 1,c //,k fn,f go",
            ),
            (
                "a.gradle",
                "def total(int a) { return 1 } // x",
                "k def,f total,t int,k return,n 1,c //",
            ),
            ("a.pl", "my $a = 1; # x\nprint \"b\";", "k my,n 1,c #,s \"b"),
            (
                "a.ps1",
                "function Go { return 1 } # x",
                "k function,f Go,k return,c #",
            ),
            (
                "a.gd",
                "extends Node\nfunc go():\n\treturn 1 # x\n",
                "k extends,k func,f go,k return,n 1,c #",
            ),
            ("Dockerfile", "FROM a:1\nRUN ls\n# x\n", "k FROM,k RUN,c #"),
            (
                "a.tf",
                "resource \"a\" \"b\" {\n  size = 1 # x\n}\n",
                "k resource,s \"a,o size,n 1,c #",
            ),
            (
                "a.graphql",
                "type Item { name: String } # x",
                "k type,t Item,o name,t String,c #",
            ),
            (
                "a.prisma",
                "model Item {\n  id Int @id\n}\n",
                "k model,t Item,o id,t Int,t @",
            ),
            (
                "a.proto",
                "message Item { string name = 1; }",
                "k message,t Item,t string,n 1",
            ),
            ("a.xml", "<!-- x --><a b=\"c\"/>", "c <!--,k a,s c"),
            (
                "a.sql",
                "SELECT Name, count(*) FROM a WHERE b = 'x' AND c = 12 /* y\nz */ -- w",
                "k SELECT,p Name,f count,k FROM,s 'x,n 12,c z,c --",
            ),
            (
                "a.tex",
                "\\section{Hello} 50\\% more % x",
                "k \\section,p Hello,p more,c % x",
            ),
            (
                "a.ml",
                "let f (a : 'a) = Some \"b\" (* x\ny *)",
                "k let,t Some,s \"b,c y",
            ),
            (
                "a.m",
                "#import <A.h>\n@interface Item : NSObject // x",
                "k #import,k @interface,t Item,c //",
            ),
            (
                "a.vb",
                "Dim a As Integer = 1 ' x",
                "k Dim,k Integer,n 1,c '",
            ),
        ] {
            for pair in expected.split(',') {
                let (letter, needle) = pair.split_once(' ').unwrap();
                let kind = match letter {
                    "k" => Kind::Keyword,
                    "t" => Kind::Type,
                    "f" => Kind::Function,
                    "s" => Kind::String,
                    "n" => Kind::Number,
                    "c" => Kind::Comment,
                    "o" => Kind::Operator,
                    "x" => Kind::Constant,
                    _ => Kind::Plain,
                };
                assert_eq!(kind_at(path, text, needle), kind, "{path}: {needle}");
            }
        }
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
