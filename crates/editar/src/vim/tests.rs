use super::*;
use crate::editor::syntax::Lang;

pub fn open(text: &str, name: &str) -> Buffer {
    let mut buffer = Buffer::new(text, Lang::for_path(name.as_ref()));
    buffer.indent = "  ".into();
    buffer.syntax = crate::editor::syntax::Syntax::parse(&buffer.rope, buffer.lang, None);
    buffer
}

struct Outcome {
    text: String,
    line: usize,
    column: usize,
    mode: Mode,
}

fn play(text: &str, keys: &str, name: &str) -> Outcome {
    play_after(text, &[keys.to_string()], name, false)
}

fn play_after(text: &str, keys: &[String], name: &str, changed: bool) -> Outcome {
    let mut buffer = open(text, name);
    let mut shared = Shared::default();
    let mut vim = Vim::default();
    if changed {
        for name in ['"', '0'] {
            shared.registers.insert(
                name,
                Register {
                    parts: vec!["Qq".into()],
                    shape: Shape::Chars,
                },
            );
        }
        shared.last = Some(Repeat {
            keys: vec!["x".into()],
            typed: None,
            extent: None,
        });
    }
    let count = last_line(&buffer);
    let hunks = [Range { start: 1, end: 2 }];
    let mut view = View {
        shown: 0..count,
        page: 20,
        hunks: &hunks,
        clip: None,
        clipboard: Clipboard::Never,
        readonly: false,
        smartcase: true,
        path: None,
        buffer: &mut buffer,
        shared: &mut shared,
    };
    for keys in keys {
        vim.feed(&split_keys(keys), &mut view, 0);
    }
    let head = vim.cursors(view.buffer)[0];
    let line = view.buffer.line_of(head);
    Outcome {
        line: line + 1,
        column: head - view.buffer.line_start(line),
        mode: vim.mode,
        text: buffer.rope.to_string(),
    }
}

fn check(text: &str, keys: &str, expected: &str) {
    checked("a.txt", text, keys, expected);
}

fn checked(name: &str, text: &str, keys: &str, expected: &str) {
    let found = play(text, keys, name);
    let at = text_at(&found);
    let shown = format!("{}|{}", &found.text[..at], &found.text[at..]);
    assert_eq!(shown, expected, "{keys}");
}

fn text_at(found: &Outcome) -> usize {
    found
        .text
        .split_inclusive('\n')
        .take(found.line - 1)
        .map(str::len)
        .sum::<usize>()
        + found.column
}

#[test]
fn reads_keys() {
    assert_eq!(
        split_keys("d<C-v>a <lt><Esc><leader>x<M-j>"),
        [
            "d", "<C-v>", "a", "<Space>", "<lt>", "<Esc>", "<Leader>", "x", "<A-j>"
        ]
    );
    assert_eq!(split_keys("a < b"), ["a", "<Space>", "<", "<Space>", "b"]);
}

#[test]
fn dollars_and_carets() {
    let finds = |pattern: &str, text: &str| {
        compile(pattern, true)
            .unwrap()
            .find(text)
            .map(|found| found.range())
    };
    assert_eq!(finds("$signature", "  $signature = 1"), Some(2..12));
    assert_eq!(finds("a$", "ab a"), Some(3..4));
    assert_eq!(finds("a$\\|b", "xb"), Some(1..2));
    assert_eq!(finds("^a", "ba\na"), Some(3..4));
    assert_eq!(finds("x^2", "x^2"), Some(0..3));
    assert_eq!(finds("\\(^a\\)", "a"), Some(0..1));
    assert_eq!(finds("$this->name", "$this->name"), Some(0..11));
    check("a $b\n$b\n", "/$b<CR>", "a |$b\n$b\n");
    check("$a = $a;\n", ":s/$a/$b/g<CR>", "|$b = $b;\n");
    check("a $b\n$b\n", "w*", "a $b\n$|b\n");
}

#[test]
fn surrounds() {
    check("one two\n", "ysiw\"", "|\"one\" two\n");
    check("one two\n", "ysiw(", "|( one ) two\n");
    check("one two\n", "yss)", "|(one two)\n");
    check("one two\n", "wysiw<b>", "one |<b>two</b>\n");
    check("say(\"hi\")\n", "fhcs\"'", "say(|'hi')\n");
    check("say(\"hi\")\n", "fhds\"", "say(|hi)\n");
    check("( a )\n", "fads(", "|a\n");
    check("<b>x</b>\n", "fxcst<i>", "|<i>x</i>\n");
    check("one two\n", "wviwS]", "one |[two]\n");
    check("a b\n", "ysiw\"W.", "\"a\" |\"b\"\n");
}

#[test]
fn objects_of_code() {
    let code = "fn add(first: u32, second: u32) -> u32 {\n  first + second\n}\n\nfn main() {\n  add(1, two(3));\n}\n";
    checked(
        "a.rs",
        code,
        "fsdia",
        &code.replace("first: u32, second", "|, second"),
    );
    checked(
        "a.rs",
        code,
        "ffdaa",
        &code.replacen("first: u32, ", "|", 1),
    );
    checked(
        "a.rs",
        code,
        "jdif",
        &code.replacen("  first + second\n", "|", 1),
    );
    checked(
        "a.rs",
        code,
        "jdaf",
        &format!("|{}", &code[code.find("\nfn main").unwrap()..]),
    );
    checked("a.py", "if a:\n    b\n    c\nd\n", "jdii", "if a:\n|d\n");
    check("a\nb\nc\n", "dih", "|a\nb\nc\n");
    check("a\nb\nc\n", "jdig", "a\n|c\n");
}

#[test]
fn bumps() {
    check("a -5 b\n", "10<C-a>", "a |5 b\n");
    check("0x0f\n", "<C-a>", "0x1|0\n");
    check("on = true\n", "ft<C-a>", "on = fals|e\n");
    check("v: 0\nv: 0\nv: 0\n", "VGg<C-a>", "|v: 1\nv: 2\nv: 3\n");
}

#[test]
fn ex_commands() {
    check("a\nb\nc\nd\n", ":2,3d<CR>", "a\n|d\n");
    check("a\nb\nc\nd\n", ":1m$<CR>", "b\nc\nd\n|a\n");
    check("a\nb\nc\nd\n", ":t.<CR>", "a\n|a\nb\nc\nd\n");
    check("foo bar foo\nfoo\n", ":%s/foo/x/g<CR>", "x bar x\n|x\n");
    check(
        "foo bar\n",
        ":s/\\(\\w\\+\\) \\(\\w\\+\\)/\\2 \\u\\1/<CR>",
        "|bar Foo\n",
    );
    check("a1\nb\na2\n", ":g/a/d<CR>", "|b\n");
    check("a1\nb\na2\n", ":v/a/d<CR>", "a1\n|a2\n");
    check("a\nb\n", ":%norm A;<CR>", "a;\nb|;\n");
    check("c\na\nb\na\n", ":sort u<CR>", "|a\nb\nc\n");
    check("a\nb\nc\n", "VjY:2<CR>", "a\n|b\nc\n");
    check("a b\na b\n", ":s/b/x/<CR>j&", "a x\n|a x\n");
}

#[test]
fn macros_and_repeats() {
    check("a\nb\nc\nd\n", "qqA;<Esc>jq2@q", "a;\nb;\nc;\n|d\n");
    check("a\nb\nc\n", "qqA;<Esc>jq10@q", "a;\nb;\nc|;\n");
    check("one two three\n", "cwx<Esc>w.w.", "x x |x\n");
    check("a\nb\nc\nd\n", "VjdP.", "|a\nb\na\nb\nc\nd\n");
    check("ab\nab\nab\n", "<C-v>jjIx<Esc>", "|xab\nxab\nxab\n");
    check("ab\nabc\na\n", "<C-v>jj$Ax<Esc>", "ab|x\nabcx\nax\n");
    check("a\n", "3ob<Esc>", "a\nb\nb\n|b\n");
    check("a b\n", "wvr-", "a |-\n");
}

#[test]
fn modes_survive() {
    assert_eq!(play("abc\n", "v", "a.txt").mode, Mode::Visual);
    assert_eq!(play("abc\n", "i", "a.txt").mode, Mode::Insert);
    assert_eq!(play("", "ddxpJvd<C-v>jjdGgg", "a.txt").text.trim(), "");
    assert_eq!(play("é😀x\n", "xx", "a.txt").text, "x\n");
}

fn random(seed: &mut u64) -> usize {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    (*seed >> 8) as usize
}

#[test]
fn survives_anything() {
    let rounds: usize = std::env::var("ROUNDS")
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(1500);
    let mut seed: u64 = std::env::var("SEED")
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(987654321);
    let texts = [
        "",
        "\n",
        "a",
        "é😀 ñandú\n\t日本語 x\n\n  (ö [1] \"ü\") <b>í</b>\n",
        "fn f(a: i32, b: &str) -> X {\n\tlet á = [1, 2];\n}\n",
        "a.b? C!\n\n\nd",
    ];
    let keys: Vec<String> =
        "hjklwbeWBE0^$fFtT;,%{}()[]GgHMLnN*#+-_|dcyp><=xXrRsSiIaAoOuU~JvVqQzZmK.&@'`\"123:/? éñ😀<"
            .chars()
            .map(|c| split_keys(&c.to_string())[0].clone())
            .chain(
                [
                    "<Esc>", "<Esc>", "<Esc>", "<CR>", "<CR>", "<BS>", "<Del>", "<Tab>", "<C-v>",
                    "<C-a>", "<C-x>", "<C-r>", "<C-w>", "<C-u>", "<C-o>", "<C-d>", "<C-f>",
                    "<C-e>", "<C-c>", "<Up>", "<Down>", "<Left>", "<Right>", "<Home>", "<End>",
                ]
                .map(String::from),
            )
            .collect();
    let words = [
        "iw",
        "a(",
        "it",
        "ip",
        "as",
        "if",
        "ia",
        "ii",
        "ig",
        ":s/a/b/g<CR>",
        ":%s/\\(.\\)/\\u\\1x/<CR>",
        ":g/./norm Ax<CR>",
        ":2,$m0<CR>",
        ":t.<CR>",
        ":sort!<CR>",
        ":%j<CR>",
        ":d 3<CR>",
        ":v/a/d<CR>",
        "/.<CR>",
        "?$<CR>",
        "qaxq",
        "3@a",
        "ysiw)",
        "cs([",
        "dst",
        "VS<p>",
        "gqip",
        "=G",
        "gUiw",
        "gcc",
        "<C-v>G$Aé<Esc>",
        "gv",
        "]p",
        "\"A",
        "gn",
        "cgn",
    ];
    for round in 0..rounds {
        let text = texts[random(&mut seed) % texts.len()];
        let mut typed: Vec<String> = Vec::new();
        for _ in 0..random(&mut seed) % 40 + 3 {
            if random(&mut seed).is_multiple_of(4) {
                typed.extend(split_keys(words[random(&mut seed) % words.len()]))
            } else {
                typed.push(keys[random(&mut seed) % keys.len()].clone())
            }
        }
        let shown = typed.concat();
        let name = if round.is_multiple_of(2) {
            "a.rs"
        } else {
            "a.html"
        };
        let parts: Vec<String> = typed.chunks(3).map(|part| part.concat()).collect();
        let done = std::panic::catch_unwind(|| play_after(text, &parts, name, false));
        assert!(done.is_ok(), "{shown} on {text:?}");
    }
}
