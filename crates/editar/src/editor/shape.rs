use std::ops::Range;

type Comment = (&'static str, &'static str);

const OPERATORS: [&str; 26] = [
    "===", "!==", "<<=", ">>=", "...", "?->", "->", "=>", "::", "==", "!=", "<=", ">=", "&&", "||",
    "+=", "-=", "*=", "/=", "??", "?.", "..", "++", "--", "**", ":=",
];
const LONGEST: usize = 5_000;
const EFFORT: usize = 50_000;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Sort {
    Word,
    Text,
    Open,
    Close,
    Sign,
    One(usize),
    Any,
}

#[derive(Clone, Debug)]
struct Token {
    range: Range<usize>,
    sort: Sort,
    pair: usize,
}

pub struct Shape {
    source: String,
    tokens: Vec<Token>,
    word: String,
}

type Held = Vec<(Sort, Range<usize>)>;

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$' || c == '@'
}

fn quoted(rest: &str) -> Option<usize> {
    let quote = rest.chars().next().filter(|c| "\"'`".contains(*c))?;
    let triple = quote.to_string().repeat(3);
    if quote != '`' && rest.starts_with(&triple) {
        return rest[3..].find(&triple).map(|at| at + 6);
    }
    let mut chars = rest.char_indices().skip(1);
    while let Some((at, c)) = chars.next() {
        match c {
            '\\' => drop(chars.next()),
            '\n' if quote == '\'' => return None,
            _ if c == quote => return Some(at + 1),
            _ => {}
        }
    }
    None
}

fn read(text: &str, comment: Comment, holes: bool) -> Vec<Token> {
    let mut out: Vec<Token> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    let mut at = 0;
    while let Some(c) = text[at..].chars().next() {
        let rest = &text[at..];
        let until = |end: &str| rest.find(end).map_or(rest.len(), |ix| ix + end.len());
        let lifetime = c == '\''
            && {
                let mut next = rest.chars().skip(1);
                next.next().is_some_and(char::is_alphabetic) && next.next() != Some('\'')
            }
            && comment.0 == "//"
            && !quoted(rest).is_some_and(|size| {
                rest[size..]
                    .chars()
                    .next()
                    .is_none_or(|c| ",);]}.: \n\r".contains(c))
            });
        let digits = rest.bytes().skip(1).take_while(u8::is_ascii_digit);
        let digits = if c == '$' { digits.count() } else { 0 };
        let (sort, size) = if c.is_whitespace() {
            at += c.len_utf8();
            continue;
        } else if !comment.0.is_empty() && rest.starts_with(comment.0) {
            at += until(if comment.1.is_empty() {
                "\n"
            } else {
                comment.1
            });
            continue;
        } else if comment.0 == "//" && rest.starts_with("/*") {
            at += until("*/");
            continue;
        } else if holes && digits > 0 {
            (Sort::One(rest[1..=digits].parse().unwrap_or(0)), 1 + digits)
        } else if holes && rest.starts_with("$*") {
            (Sort::Any, 2)
        } else if let Some(size) = quoted(rest).filter(|_| !lifetime) {
            (Sort::Text, size)
        } else if is_word(c) {
            let size = rest.find(|c| !is_word(c)).unwrap_or(rest.len());
            (Sort::Word, size)
        } else if "([{".contains(c) {
            open.push(out.len());
            (Sort::Open, 1)
        } else if ")]}".contains(c) {
            (Sort::Close, 1)
        } else {
            let known = OPERATORS.iter().find(|known| rest.starts_with(**known));
            (Sort::Sign, known.map_or(c.len_utf8(), |known| known.len()))
        };
        let ix = out.len();
        let mut pair = usize::MAX;
        if sort == Sort::Close {
            let fits = |from: &usize| {
                let from = &text[out[*from].range.clone()];
                matches!((from, c), ("(", ')') | ("[", ']') | ("{", '}'))
            };
            if let Some(depth) = open.iter().rposition(fits) {
                pair = open[depth];
                open.truncate(depth);
                out[pair].pair = ix;
            }
        }
        out.push(Token {
            range: at..at + size,
            sort,
            pair,
        });
        at += size;
    }
    out
}

struct Search<'a> {
    shape: &'a Shape,
    text: &'a str,
    tokens: &'a [Token],
    effort: usize,
}

impl Search<'_> {
    fn word(&self, ix: usize) -> &str {
        self.tokens
            .get(ix)
            .map_or("", |token| &self.text[token.range.clone()])
    }

    fn same(&self, wanted: usize, ix: usize) -> bool {
        let wanted = &self.shape.source[self.shape.tokens[wanted].range.clone()];
        ix < self.tokens.len() && self.word(ix) == wanted
    }

    fn hold(&self, sort: Sort, range: Range<usize>, held: &mut Held) -> bool {
        let known = held.iter().find(|(other, _)| *other == sort);
        let text = |range: &Range<usize>| -> String {
            self.text[range.clone()].split_whitespace().collect()
        };
        if known.is_some_and(|(_, other)| text(other) != text(&range)) {
            return false;
        }
        held.push((sort, range));
        true
    }

    fn ends_line(&self, ix: usize) -> bool {
        let (Some(last), Some(next)) = (self.tokens.get(ix - 1), self.tokens.get(ix)) else {
            return true;
        };
        self.text[last.range.end..next.range.start].contains('\n')
            && !matches!(
                self.word(ix),
                "." | "?." | "->" | "?->" | "::" | "&&" | "||" | "+" | "?"
            )
    }

    fn fit(&mut self, wanted: usize, ix: usize, held: &mut Held) -> Option<usize> {
        let Some(token) = self.shape.tokens.get(wanted) else {
            return Some(ix);
        };
        self.effort = self.effort.checked_sub(1)?;
        let sort = token.sort;
        if !matches!(sort, Sort::One(_) | Sort::Any) {
            let comma = sort == Sort::Close && self.word(ix) == ",";
            let ix = if comma { ix + 1 } else { ix };
            return self
                .same(wanted, ix)
                .then(|| self.fit(wanted + 1, ix + 1, held))?;
        }
        let last = wanted + 1 == self.shape.tokens.len();
        if sort == Sort::Any
            && !last
            && let Some(end) = self.fit(wanted + 1, ix, held)
        {
            let at = self.tokens[ix].range.start;
            held.push((sort, at..at));
            return Some(end);
        }
        let mut end = ix;
        loop {
            let stop = match self.tokens.get(end) {
                None => true,
                Some(token) if token.sort == Sort::Close => true,
                Some(_) => {
                    (sort != Sort::Any && matches!(self.word(end), "," | ";"))
                        || last && end > ix && self.ends_line(end)
                }
            };
            if stop {
                if !last || end == ix {
                    return None;
                }
            } else {
                let token = &self.tokens[end];
                end = match token.sort {
                    Sort::Open if token.pair != usize::MAX => token.pair + 1,
                    _ => end + 1,
                };
                if end - ix > LONGEST {
                    return None;
                }
            }
            if last && !stop {
                continue;
            }
            let range = self.tokens[ix].range.start..self.tokens[end - 1].range.end;
            let before = held.len();
            if self.hold(sort, range, held)
                && let Some(end) = self.fit(wanted + 1, end, held)
            {
                return Some(end);
            }
            held.truncate(before);
            if stop {
                return None;
            }
        }
    }

    fn back(&self, end: usize) -> usize {
        let mut at = end;
        while at > 0 {
            let token = &self.tokens[at - 1];
            let glue = matches!(self.word(at - 1), "." | "?." | "->" | "?->" | "::" | "?");
            let joined = at == end || matches!(self.tokens[at].sort, Sort::Sign | Sort::Open);
            at = match token.sort {
                Sort::Sign if glue && at != end => at - 1,
                Sort::Close if joined && token.pair != usize::MAX => token.pair,
                Sort::Word if joined => {
                    let word = self.word(at - 1);
                    if [
                        "return", "if", "in", "await", "match", "while", "case", "else", "new",
                    ]
                    .contains(&word)
                    {
                        break;
                    }
                    at - 1
                }
                Sort::Text if joined => at - 1,
                _ => break,
            };
        }
        at
    }
}

impl Shape {
    pub fn new(source: &str) -> Option<Self> {
        let tokens = read(source, ("", ""), true);
        let solid = |token: &&Token| !matches!(token.sort, Sort::One(_) | Sort::Any);
        let words = tokens.iter().filter(solid);
        let word = words
            .map(|token| &source[token.range.clone()])
            .max_by_key(|word| word.len())?
            .to_string();
        let holes = |pair: &[Token]| pair.iter().filter(|token| !solid(token)).count() == 2;
        if tokens.windows(2).any(holes) {
            return None;
        }
        Some(Self {
            source: source.to_string(),
            tokens,
            word,
        })
    }

    fn search(&self, text: &str, comment: Comment) -> Vec<(Range<usize>, Held)> {
        let mut out = Vec::new();
        if !text.contains(&self.word) {
            return out;
        }
        let tokens = read(text, comment, false);
        let leads = matches!(self.tokens[0].sort, Sort::One(_) | Sort::Any);
        let mut search = Search {
            shape: self,
            text,
            tokens: &tokens,
            effort: 0,
        };
        let (mut at, mut free) = (0, 0);
        while at < tokens.len() {
            let first = leads as usize;
            if !search.same(first, at) {
                at += 1;
                continue;
            }
            let mut held = Vec::new();
            let mut start = at;
            if leads {
                start = search.back(at).max(free);
                if start >= at {
                    at += 1;
                    continue;
                }
                let range = tokens[start].range.start..tokens[at - 1].range.end;
                held.push((self.tokens[0].sort, range));
            }
            search.effort = EFFORT;
            match search.fit(first, at, &mut held) {
                Some(end) => {
                    out.push((tokens[start].range.start..tokens[end - 1].range.end, held));
                    (at, free) = (end, end);
                }
                None => at += 1,
            }
        }
        out
    }

    pub fn find(&self, text: &str, comment: Comment) -> Vec<Range<usize>> {
        let found = self.search(text, comment).into_iter();
        found.map(|(range, _)| range).collect()
    }

    pub fn rewrite(&self, text: &str, comment: Comment, with: &str) -> String {
        let mut out = String::new();
        let mut last = 0;
        for (range, held) in self.search(text, comment) {
            out.push_str(&text[last..range.start]);
            last = range.end;
            let mut from = 0;
            for token in read(with, ("", ""), true) {
                let Some((_, hole)) = held.iter().find(|(sort, _)| *sort == token.sort) else {
                    continue;
                };
                out.push_str(&with[from..token.range.start]);
                from = token.range.end;
                let inner = &text[hole.clone()];
                if *hole == range {
                    out.push_str(inner);
                } else {
                    out.push_str(&self.rewrite(inner, comment, with));
                }
            }
            out.push_str(&with[from..]);
        }
        out.push_str(&text[last..]);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SLASH: Comment = ("//", "");

    fn change(shape: &str, with: &str, text: &str) -> String {
        Shape::new(shape).unwrap().rewrite(text, SLASH, with)
    }

    #[test]
    fn swaps_arguments_whatever_they_hold() {
        let to = |text: &str| change("old($1, $2)", "new($2, $1)", text);
        assert_eq!(to("x = old(a, b);"), "x = new(b, a);");
        assert_eq!(to("old(f(1, 2), [3, 4])"), "new([3, 4], f(1, 2))");
        assert_eq!(to("old(\n    \"a, b)\",\n    c,\n)"), "new(c, \"a, b)\")");
        assert_eq!(to("old(old(a, b), c)"), "new(c, new(b, a))");
        assert_eq!(to("old(a, b, c); older(a, b)"), "old(a, b, c); older(a, b)");
        assert_eq!(to("// old(a, b)\n'old(a, b)'"), "// old(a, b)\n'old(a, b)'");
        assert_eq!(to("old(a, |x| { x; y })"), "new(|x| { x; y }, a)");
    }

    #[test]
    fn holes_at_the_edges() {
        let to = |text: &str| change("$1.unwrap()", "$1?", text);
        assert_eq!(to("let a = b.c(1).unwrap();"), "let a = b.c(1)?;");
        assert_eq!(to("return a::b().unwrap()"), "return a::b()?");
        assert_eq!(to("f(x, y.unwrap().z.unwrap())"), "f(x, y?.z?)");
        assert_eq!(
            change("var $1 = $2", "let $1 = $2", "var a = b(\n1)\nvar c = 2;"),
            "let a = b(\n1)\nlet c = 2;"
        );
        assert_eq!(
            change("array($*)", "[$*]", "array() array(1, 'b' => array(2))"),
            "[] [1, 'b' => [2]]"
        );
        assert_eq!(
            change("if ($1) { $* }", "when($1) { $* }", "if (a == b) { c; d; }"),
            "when(a == b) { c; d; }"
        );
        assert_eq!(change("$1 == $1", "true", "a == a, a == b"), "true, a == b");
        assert_eq!(
            change("isset($x) ? $x : $1", "$x ?? $1", "isset($x) ? $x : 'n';"),
            "$x ?? 'n';"
        );
        assert_eq!(
            change("f($1)", "g($1)", "fn a<'a>(b: &'a str) { f('ñ') }"),
            "fn a<'a>(b: &'a str) { g('ñ') }"
        );
        assert_eq!(
            change("$1 = $2", "$2 = $1", "a == b; ñ = c"),
            "a == b; c = ñ"
        );
    }

    #[test]
    fn odd_patterns_and_texts() {
        assert!(Shape::new("").is_none() && Shape::new("$1").is_none());
        assert!(Shape::new("f($1 $2)").is_none());
        for text in [
            "((((", "))))", "'", "\"", "$", "f(", "f(\"", "/*", "ñ'ñ", "f(}",
        ] {
            assert_eq!(change("f($1)", "g", text), text);
        }
        let deep = "f(".repeat(3000);
        assert_eq!(change("f($1, $2)", "g", &deep), deep);
        let long = "f(a b c d, ".repeat(20_000);
        assert_eq!(change("f($1 b $2 d $3)", "g", &long).len(), long.len());
    }
}
