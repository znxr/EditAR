use std::ops::Range;

const VOID: [&str; 14] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];
const LANGUAGES: [&str; 7] = [
    "html",
    "vue",
    "svelte",
    "blade",
    "php",
    "javascriptreact",
    "typescriptreact",
];

pub fn has_tags(language: &str) -> bool {
    LANGUAGES.contains(&language)
}

pub fn is_void(name: &str) -> bool {
    VOID.contains(&name)
}

pub fn in_name(c: char) -> bool {
    c.is_alphanumeric() || "-_:.".contains(c)
}

fn closes(text: &str, from: usize) -> Option<(usize, bool)> {
    let (mut quote, mut deep) = (None, 0usize);
    let mut last = ' ';
    for (at, c) in text[from..].char_indices() {
        match (quote, c) {
            (Some(open), _) if open == c => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'' | '`') => quote = Some(c),
            (None, '{') => deep += 1,
            (None, '}') => deep = deep.saturating_sub(1),
            (None, '>') if deep == 0 && last != '=' && last != '-' => {
                return Some((from + at + 1, last == '/'));
            }
            (None, '<') if deep == 0 => return None,
            _ => {}
        }
        last = c;
    }
    None
}

pub fn twin(text: &str, at: usize) -> Option<(Range<usize>, Range<usize>)> {
    let mut open: Vec<(&str, Range<usize>)> = Vec::new();
    let mut from = 0;
    while let Some(found) = text[from..].find('<') {
        let start = from + found + 1;
        from = start;
        if text[start..].starts_with("!--") {
            from = text[start..].find("-->").map(|end| start + end + 3)?;
            continue;
        }
        let ending = text[start..].starts_with('/');
        let begin = start + usize::from(ending);
        let size = text[begin..]
            .find(|c: char| !in_name(c))
            .unwrap_or(text.len() - begin);
        let name = &text[begin..begin + size];
        let word = text[..start - 1].chars().next_back();
        if !name.starts_with(|c: char| c.is_alphabetic())
            || !ending && word.is_some_and(char::is_alphanumeric)
        {
            continue;
        }
        let range = begin..begin + size;
        if ending {
            let Some(ix) = open.iter().rposition(|(one, _)| *one == name) else {
                continue;
            };
            let (_, first) = open.swap_remove(ix);
            open.truncate(ix);
            let touches = |range: &Range<usize>| range.start <= at && at <= range.end;
            if touches(&range) {
                return Some((range, first));
            }
            if touches(&first) {
                return Some((first, range));
            }
            continue;
        }
        let Some((end, alone)) = closes(text, range.end) else {
            continue;
        };
        from = end;
        if !alone && !is_void(name) {
            open.push((name, range));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(marked: &str) -> Option<String> {
        let at = marked.find('|').unwrap();
        let text = marked.replacen('|', "", 1);
        let (own, other) = twin(&text, at)?;
        assert_eq!(text[own], text[other.clone()]);
        Some(format!("{}@{}", &text[other.clone()], other.start))
    }

    #[test]
    fn finds_the_other_tag() {
        assert_eq!(pair("<d|iv></div>").as_deref(), Some("div@7"));
        assert_eq!(pair("<div><div></div></div|>").as_deref(), Some("div@1"));
        assert_eq!(pair("<div|><div></div></div>").as_deref(), Some("div@18"));
        assert_eq!(
            pair("<ul|><br><li a='>'/><!-- </ul> --></ul>").as_deref(),
            Some("ul@35")
        );
        assert_eq!(
            pair("<App.Bar| on={() => a > b}>x</App.Bar>").as_deref(),
            Some("App.Bar@29")
        );
    }

    #[test]
    fn leaves_the_rest_alone() {
        assert_eq!(pair("<d|iv>"), None);
        assert_eq!(pair("<b|r></br>"), None);
        assert_eq!(pair("<div cl|ass='a'></div>"), None);
        assert_eq!(pair("let a: Array<T|> = b</T>"), None);
        assert_eq!(pair("<p>te|xt</p>"), None);
    }
}
