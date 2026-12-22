use std::{collections::HashMap, path::Path};

use regex::Regex;

#[derive(Default, Debug, PartialEq, Clone)]
pub struct Style {
    pub indent: Option<String>,
    pub crlf: Option<bool>,
    pub trim: Option<bool>,
    pub newline: Option<bool>,
}

fn pattern(glob: &str) -> Option<Regex> {
    let mut out = String::from(if glob.trim_start_matches('/').contains('/') {
        "^"
    } else {
        "^(?:.*/)?"
    });
    let mut chars = glob.trim_start_matches('/').chars().peekable();
    let mut depth = 0;
    let closes = glob.matches('}').count();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.push_str(&regex::escape(&chars.next()?.to_string())),
            '*' if chars.next_if_eq(&'*').is_some() => {
                let slash = chars.next_if_eq(&'/').is_some();
                out.push_str(if slash { "(?:.*/)?" } else { ".*" });
            }
            '*' => out.push_str("[^/]*"),
            '?' => out.push_str("[^/]"),
            '[' => {
                out.push('[');
                if chars.next_if_eq(&'!').is_some() {
                    out.push('^');
                }
                for c in chars.by_ref() {
                    out.push(c);
                    if c == ']' {
                        break;
                    }
                }
            }
            '{' if closes > 0 => {
                let rest: String = chars.clone().take_while(|c| *c != '}').collect();
                let range = rest.split_once("..").and_then(|(from, to)| {
                    Some((from.parse::<i64>().ok()?, to.parse::<i64>().ok()?))
                });
                if let Some((from, to)) = range.filter(|(from, to)| to - from < 1000) {
                    out.push_str(&format!(
                        "(?:{})",
                        (from..=to)
                            .map(|number| number.to_string())
                            .collect::<Vec<_>>()
                            .join("|")
                    ));
                    chars.nth(rest.chars().count());
                } else if !rest.contains([',', '{']) {
                    out.push_str(&regex::escape(&format!("{{{rest}}}")));
                    chars.nth(rest.chars().count());
                } else {
                    depth += 1;
                    out.push_str("(?:");
                }
            }
            '}' if depth > 0 => {
                depth -= 1;
                out.push(')');
            }
            ',' if depth > 0 => out.push('|'),
            c => out.push_str(&regex::escape(&c.to_string())),
        }
    }
    Regex::new(&format!("{out}$")).ok()
}

fn apply(text: &str, name: &str, found: &mut HashMap<String, String>) -> bool {
    let (mut inside, mut root, mut started) = (false, false, false);
    for line in text
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with(['#', ';']))
    {
        if let Some(glob) = line
            .strip_prefix('[')
            .and_then(|line| line.strip_suffix(']'))
        {
            started = true;
            inside = pattern(glob).is_some_and(|pattern| pattern.is_match(name));
        } else if let Some((key, value)) = line.split_once('=') {
            let (key, value) = (
                key.trim().to_lowercase(),
                value
                    .split([';', '#'])
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_lowercase(),
            );
            if !started && key == "root" {
                root = value == "true";
            } else if inside {
                found.insert(key, value);
            }
        }
    }
    root
}

pub fn style(path: &Path) -> Style {
    let mut files = Vec::new();
    for folder in path.ancestors().skip(1) {
        if let Ok(text) = std::fs::read_to_string(folder.join(".editorconfig")) {
            let name = path
                .strip_prefix(folder)
                .unwrap_or(path)
                .to_string_lossy()
                .replace('\\', "/");
            let mut own = HashMap::new();
            let root = apply(&text, &name, &mut own);
            files.push(own);
            if root {
                break;
            }
        }
    }
    let mut all: HashMap<String, String> = HashMap::new();
    files.into_iter().rev().for_each(|own| all.extend(own));
    all.retain(|_, value| value != "unset");
    let get = |key: &str| all.get(key).map(String::as_str);
    let size = get("indent_size")
        .filter(|size| *size != "tab")
        .or(get("tab_width"))
        .and_then(|size| size.parse::<usize>().ok())
        .filter(|size| (1..=16).contains(size));
    let flag = |key: &str| get(key).and_then(|value| value.parse().ok());
    Style {
        indent: match (get("indent_style"), size) {
            (Some("tab"), _) => Some("\t".into()),
            (_, Some(size)) => Some(" ".repeat(size)),
            (Some("space"), None) => Some("    ".into()),
            _ => None,
        },
        crlf: match get("end_of_line") {
            Some("crlf") => Some(true),
            Some("lf") => Some(false),
            _ => None,
        },
        trim: flag("trim_trailing_whitespace"),
        newline: flag("insert_final_newline"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs() {
        let hit = |glob: &str, name: &str| pattern(glob).unwrap().is_match(name);
        assert!(hit("*", "a/b.php") && hit("*.php", "a/b.php") && !hit("*.php", "a.js"));
        assert!(
            hit("*.{js,ts}", "x/a.ts")
                && !hit("*.{js,ts}", "a.tsx")
                && hit("{package.json,*.yml}", "ci/a.yml")
        );
        assert!(
            hit("src/**.rs", "src/a/b.rs")
                && !hit("src/*.rs", "src/a/b.rs")
                && hit("/a.txt", "a.txt")
                && hit("**/x.md", "x.md")
        );
        assert!(
            hit("a{1..3}.c", "a2.c")
                && !hit("a{1..3}.c", "a4.c")
                && hit("[!a]b", "cb")
                && !hit("[!a]b", "ab")
                && hit("{single}", "{single}")
        );
    }

    #[test]
    fn nearest_file_wins() {
        let root = std::env::temp_dir().join(format!("editar-config-{}", std::process::id()));
        std::fs::create_dir_all(root.join("sub")).unwrap();
        let laravel = "root = true\n\n[*]\ncharset = utf-8\nend_of_line = lf\nindent_size = 4\nindent_style = space\ninsert_final_newline = true\ntrim_trailing_whitespace = true\n\n[*.md]\ntrim_trailing_whitespace = false\n\n[*.{yml,yaml}]\nindent_size = 2\n";
        std::fs::write(root.join(".editorconfig"), laravel).unwrap();
        std::fs::write(
            root.join("sub/.editorconfig"),
            "[Makefile]\nindent_style=tab\n[*.php]\ninsert_final_newline = unset\n",
        )
        .unwrap();
        let full = style(&root.join("a.php"));
        assert_eq!(
            full,
            Style {
                indent: Some("    ".into()),
                crlf: Some(false),
                trim: Some(true),
                newline: Some(true)
            }
        );
        assert_eq!(
            (
                style(&root.join("x/c.yml")).indent.as_deref(),
                style(&root.join("r.md")).trim
            ),
            (Some("  "), Some(false))
        );
        assert_eq!(
            (
                style(&root.join("sub/Makefile")).indent.as_deref(),
                style(&root.join("sub/b.php")).newline
            ),
            (Some("\t"), None)
        );
        std::fs::remove_dir_all(&root).unwrap();
    }
}
