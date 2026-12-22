use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
};

use ignore::gitignore::Gitignore;
use regex::Regex;

use crate::{
    editor::syntax::{Contract, Lang},
    search,
};

const MANY: usize = 400;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Shift {
    Removed,
    Renamed,
    Changed,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Change {
    pub name: String,
    pub shift: Shift,
    pub before: String,
    pub after: String,
    pub literal: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Usage {
    pub path: PathBuf,
    pub line: usize,
    pub text: String,
}

impl Change {
    pub fn label(&self) -> String {
        match self.shift {
            Shift::Removed => format!("Removing {}", self.name),
            Shift::Renamed => format!("Renaming {}", self.name),
            Shift::Changed => format!("Changing {}", self.name),
        }
    }
}

fn similar(a: &str, b: &str) -> bool {
    similar::TextDiff::from_chars(a, b).ratio() > 0.6
}

pub fn changes(old: &[Contract], new: &[Contract]) -> Vec<Change> {
    let place = |all: &[Contract], ix: usize| {
        let one = &all[ix];
        let nth = all[..ix]
            .iter()
            .filter(|other| (&other.owner, &other.name) == (&one.owner, &one.name))
            .count();
        (one.owner.clone(), one.name.clone(), nth)
    };
    let known: Vec<_> = (0..new.len()).map(|ix| place(new, ix)).collect();
    let before: Vec<_> = (0..old.len()).map(|ix| place(old, ix)).collect();
    let mut fresh: Vec<usize> = (0..new.len())
        .filter(|ix| !before.contains(&known[*ix]))
        .collect();
    let mut out: Vec<Change> = Vec::new();
    for (ix, one) in old.iter().enumerate() {
        let name = if ["new", "__construct", "constructor", "__init__"].contains(&one.name.as_str())
            && !one.owner.is_empty()
        {
            one.owner.clone()
        } else {
            one.name.clone()
        };
        if let Some(at) = known.iter().position(|other| *other == before[ix]) {
            if new[at].header != one.header {
                out.push(Change {
                    name,
                    shift: Shift::Changed,
                    before: one.header.clone(),
                    after: new[at].header.clone(),
                    literal: false,
                });
            }
            continue;
        }
        let twin = fresh.iter().position(|at| {
            new[*at].owner == one.owner
                && similar(
                    &new[*at].header.replace(&new[*at].name, "_"),
                    &one.header.replace(&one.name, "_"),
                )
        });
        let after = twin.map(|at| new[fresh.remove(at)].header.clone());
        out.push(Change {
            name,
            shift: if after.is_some() {
                Shift::Renamed
            } else {
                Shift::Removed
            },
            before: one.header.clone(),
            after: after.unwrap_or_default(),
            literal: false,
        });
    }
    out.dedup_by(|a, b| a.name == b.name && a.shift == b.shift);
    out
}

fn named(text: &str, path: &Path) -> Vec<(String, String)> {
    static NAME: OnceLock<Regex> = OnceLock::new();
    static PLACE: OnceLock<Regex> = OnceLock::new();
    let name = NAME.get_or_init(|| {
        Regex::new(r#"["'`]([A-Za-z_][\w]*(?:[:./-]+[\w-]+)*)(?:["'`\s{?]|$)"#).expect("valid")
    });
    let place = PLACE.get_or_init(|| Regex::new(r"(?i)signature|\bname|[^a-z](?:table|alias|queue|channel|event|topic|key|slug|type|route|connection|tag|middleware)\w*\b|\bconst\b|\bcase\b|define|register|bind|singleton|subscribe|listen|macro|component|directive|gate").expect("valid"));
    let parts: Vec<_> = path
        .components()
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
        .collect();
    let config = parts
        .iter()
        .rev()
        .nth(1)
        .is_some_and(|folder| folder == "config")
        && path.extension().is_some_and(|end| end == "php");
    let stem = path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("//") || trimmed.starts_with('#') || trimmed.starts_with('*') {
            continue;
        }
        for found in name.captures_iter(line) {
            let (whole, word) = (found.get(0).expect("a match"), found[1].to_string());
            let key = line[whole.end()..].trim_start().starts_with("=>")
                || line[whole.end()..].trim_start().starts_with(':');
            let rich = word.contains([':', '.', '/', '-', '_']);
            if config && key && line.len() - trimmed.len() <= 4 {
                out.push((format!("{stem}.{word}"), line.trim().to_string()));
            } else if rich && (key || place.is_match(line))
                || line.contains("signature")
                || line.contains("->name(")
            {
                out.push((word, line.trim().to_string()));
            }
        }
    }
    out
}

pub fn literals(old: &str, new: &str, path: &Path) -> Vec<Change> {
    let (before, after) = (named(old, path), named(new, path));
    let mut fresh: Vec<_> = after
        .iter()
        .filter(|(name, _)| !before.iter().any(|(other, _)| other == name))
        .collect();
    let mut out: Vec<Change> = Vec::new();
    for (name, line) in &before {
        if name.len() < 3
            || after.iter().any(|(other, _)| other == name)
            || out.iter().any(|change| change.name == *name)
        {
            continue;
        }
        let twin = fresh.iter().position(|(other, next)| {
            similar(
                &next.replace(other.as_str(), "_"),
                &line.replace(name.as_str(), "_"),
            )
        });
        let next = twin.map(|at| fresh.remove(at).1.clone());
        out.push(Change {
            name: name.clone(),
            shift: if next.is_some() {
                Shift::Renamed
            } else {
                Shift::Removed
            },
            before: line.clone(),
            after: next.unwrap_or_default(),
            literal: true,
        });
    }
    out
}

pub fn is_public(change: &Change, language: &str, text: &str) -> bool {
    if change.literal {
        return true;
    }
    let header = format!(" {}", change.before);
    let top = !text.lines().any(|line| {
        line.starts_with([' ', '\t'])
            && line.contains(&change.name)
            && line.trim_start().starts_with(
                change
                    .before
                    .split(&change.name)
                    .next()
                    .unwrap_or_default()
                    .trim_start_matches("export ")
                    .trim(),
            )
    });
    match family(language) {
        _ if header.contains(" private ") || header.contains(" #") => false,
        "rust" => {
            header.contains(" pub ") || header.contains(" pub(") || header.contains(" trait ")
        }
        "web" => {
            !top || header.contains(" export ")
                || text.contains("export {")
                || text.contains("module.exports")
        }
        "python" => !change.name.starts_with('_') || change.name.ends_with('_'),
        "go" => true,
        _ => true,
    }
}

fn family(id: &str) -> &str {
    match id {
        "javascript" | "javascriptreact" | "typescript" | "typescriptreact" | "vue" | "svelte"
        | "astro" => "web",
        "php" | "blade" => "php",
        "c" | "cpp" => "c",
        id => id,
    }
}

pub fn usages(root: &Path, hidden: Gitignore, changes: &[Change], from: &Path) -> Vec<Usage> {
    let join = |literal: bool| {
        let names: Vec<_> = changes
            .iter()
            .filter(|change| change.literal == literal && change.name.chars().count() > 2)
            .map(|change| regex::escape(&change.name))
            .collect();
        (!names.is_empty()).then(|| names.join("|"))
    };
    let code = join(false).and_then(|names| Regex::new(&format!(r"\b(?:{names})\b")).ok());
    let texts = join(true).and_then(|names| {
        Regex::new(&format!(r#"(?:^|["'`\s=])(?:{names})(?:["'`\s{{?,;.]|$)"#)).ok()
    });
    let own = family(Lang::for_path(from).id).to_string();
    let mut out = Vec::new();
    if code.is_none() && texts.is_none() {
        return out;
    }
    for entry in search::walker(root, hidden).build().flatten() {
        let path = entry.path();
        let kind = family(Lang::for_path(path).id);
        let (code, texts) = (
            code.as_ref().filter(|_| kind == own),
            texts.as_ref().filter(|_| {
                !["plaintext", "markdown"].contains(&kind)
                    && path.extension().is_none_or(|end| end != "lock")
            }),
        );
        if path == from
            || !entry.file_type().is_some_and(|kind| kind.is_file())
            || code.is_none() && texts.is_none()
            || entry.metadata().is_ok_and(|meta| meta.len() > 1_000_000)
        {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        for (line, text) in text.lines().enumerate().filter(|(_, line)| {
            code.is_some_and(|code| code.is_match(line))
                || texts.is_some_and(|texts| texts.is_match(line))
        }) {
            out.push(Usage {
                path: path.to_path_buf(),
                line: line + 1,
                text: text.trim().chars().take(200).collect(),
            });
        }
        if out.len() > MANY {
            return Vec::new();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::syntax::Syntax;

    fn read(name: &str, text: &str) -> Vec<Contract> {
        let rope = ropey::Rope::from_str(text);
        Syntax::parse(&rope, Lang::for_path(name.as_ref()), None).contracts(&rope)
    }

    fn found(name: &str, old: &str, new: &str) -> Vec<(String, Shift)> {
        changes(&read(name, old), &read(name, new))
            .into_iter()
            .map(|change| (change.name, change.shift))
            .collect()
    }

    #[test]
    fn only_contracts_count() {
        assert!(
            found(
                "a.ts",
                "export function total(a: number) {\n  return a\n}",
                "export function total(a: number) {\n  // hi\n  return a * 2\n}"
            )
            .is_empty()
        );
        assert!(
            found(
                "a.ts",
                "export function total(a: number) {\n  return a\n}",
                "export function   total(a: number)\n{\n  return a\n}"
            )
            .is_empty()
        );
        assert_eq!(
            found(
                "a.ts",
                "export function total(a: number) { return a }",
                "export function total(a: number, b: number) { return a }"
            ),
            [("total".into(), Shift::Changed)]
        );
        assert_eq!(
            found(
                "a.ts",
                "export function total(a: number) { return a }",
                "export function sum(a: number) { return a }"
            ),
            [("total".into(), Shift::Renamed)]
        );
        assert_eq!(
            found(
                "a.ts",
                "const x = 1\nexport function total(a: number) { return a }",
                "const x = 1"
            ),
            [("total".into(), Shift::Removed)]
        );
        assert_eq!(
            found(
                "a.ts",
                "interface User { name: string }",
                "interface User { name: string; age: number }"
            ),
            [("User".into(), Shift::Changed)]
        );
        assert_eq!(
            found(
                "a.php",
                "<?php\nclass Cart {\n  public function __construct(int $a) {}\n  public function total(): int { return 1; }\n}",
                "<?php\nclass Cart {\n  public function __construct(int $a, int $b) {}\n  public function total(): float { return 1; }\n}"
            ),
            [
                ("Cart".into(), Shift::Changed),
                ("total".into(), Shift::Changed)
            ]
        );
        assert_eq!(
            found(
                "a.rs",
                "pub struct A { x: u8 }\nimpl A {\n    pub fn size(&self) -> u8 { 1 }\n}",
                "pub struct A { x: u8 }\nimpl A {\n    pub fn size(&self) -> u16 { 1 }\n}"
            ),
            [("size".into(), Shift::Changed)]
        );
        assert_eq!(
            found(
                "a.rs",
                "pub const A: u8 = 1;\nimpl Foo<T> { pub fn new() {} }",
                "pub const A: u8 = 2;\nimpl Foo<T> { pub fn new(a: u8) {} }"
            ),
            [("Foo".into(), Shift::Changed)]
        );
        assert_eq!(
            found(
                "a.go",
                "package a\n\ntype B struct{ X int }\nfunc (b *B) String() string { return \"\" }\n",
                "package a\n\ntype A struct{}\nfunc (a *A) String() int { return 1 }\ntype B struct{ X int; Y int }\nfunc (b *B) String() string { return \"\" }\n"
            ),
            [("B".into(), Shift::Changed)]
        );
        let seen = |name: &str, old: &str, new: &str| {
            changes(&read(name, old), &read(name, new))
                .into_iter()
                .filter(|change| is_public(change, Lang::for_path(name.as_ref()).id, old))
                .count()
        };
        assert_eq!(
            (
                seen(
                    "a.ts",
                    "export const total = (a: number) => {\n  return a\n}",
                    "export const total = (a: number, b: number) => {\n  return a\n}"
                ),
                seen(
                    "a.ts",
                    "function total(a: number) {}",
                    "function total(a: string) {}"
                )
            ),
            (1, 0)
        );
        assert_eq!(
            (
                seen(
                    "a.rs",
                    "impl A {\n    fn helper(&self) {}\n}",
                    "impl A {\n    fn helper(&self, a: u8) {}\n}"
                ),
                seen(
                    "a.rs",
                    "trait A {\n    fn helper(&self);\n}",
                    "trait A {\n    fn helper(&self, a: u8);\n}"
                )
            ),
            (0, 1)
        );
        assert_eq!(
            seen(
                "a.vue",
                "<script setup lang=\"ts\">\nexport function a(b: number) {}\n</script>",
                "<script setup lang=\"ts\">\nexport function a(b: string) {}\n</script>"
            ),
            1
        );
        assert_eq!(
            found(
                "a.py",
                "class A:\n    def run(self, a):\n        return a\n",
                "class A:\n    def run(self, a, b):\n        return a\n"
            ),
            [("run".into(), Shift::Changed)]
        );
        assert_eq!(
            found(
                "a.go",
                "package a\n\nfunc Total(a int) int { return a }\n",
                "package a\n\nfunc Total(a int, b int) int { return a }\n"
            ),
            [("Total".into(), Shift::Changed)]
        );
        assert!(
            found(
                "a.ts",
                "export function a(): void {}\nexport function b(): void {}",
                "export function b(): void {}\nexport function a(): void {}"
            )
            .is_empty()
        );
    }

    #[test]
    fn names_written_as_text() {
        let root = std::env::temp_dir().join(format!("editar-names-{}", std::process::id()));
        std::fs::create_dir_all(root.join("app")).unwrap();
        let file = root.join("app/NotifyOpenJobs.php");
        let old = "<?php\nclass NotifyOpenJobs extends Command\n{\n    protected $signature = 'notify:open-jobs {database?}';\n    protected $description = 'Sends it';\n}\n";
        let new = old.replace("notify:open-jobs", "notify:jobs-open");
        let changes = literals(old, &new, &file);
        assert_eq!(
            changes
                .iter()
                .map(|one| (one.name.as_str(), one.shift))
                .collect::<Vec<_>>(),
            [("notify:open-jobs", Shift::Renamed)]
        );
        std::fs::write(root.join("app/Kernel.php"), "$schedule->command('notify:open-jobs' . $database)->daily();\n$schedule->command('notify:open-jobs-late');\n").unwrap();
        std::fs::write(root.join("cron.sh"), "php artisan notify:open-jobs --all\n").unwrap();
        let mut found: Vec<_> = usages(&root, Gitignore::empty(), &changes, &file)
            .into_iter()
            .map(|one| {
                (
                    one.path.file_name().unwrap().to_string_lossy().into_owned(),
                    one.line,
                )
            })
            .collect();
        found.sort();
        assert_eq!(
            found,
            [("Kernel.php".to_string(), 1), ("cron.sh".to_string(), 1)]
        );
        std::fs::remove_dir_all(&root).unwrap();
        let names = |name: &str, old: &str, new: &str| {
            literals(old, new, name.as_ref())
                .into_iter()
                .map(|one| one.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(
                "app/I.php",
                "protected $signature = 'inspire';",
                "protected $signature = 'cheer';"
            ),
            ["inspire"]
        );
        assert_eq!(
            names(
                "routes/web.php",
                "Route::get('/a', A::class)->name('users.index');",
                "Route::get('/a', A::class)->name('users.list');"
            ),
            ["users.index"]
        );
        assert_eq!(
            names(
                "config/app.php",
                "    'timezone' => 'UTC',",
                "    'zone' => 'UTC',"
            ),
            ["app.timezone"]
        );
        assert!(
            names(
                "a.php",
                "$message = 'hello-world';",
                "$message = 'bye-world';"
            )
            .is_empty()
        );
        assert!(names("a.php", "// signature 'a:b'", "").is_empty());
    }

    #[test]
    fn members_count() {
        assert_eq!(
            found(
                "a.php",
                "<?php\nclass A {\n  const LIMIT = 5;\n  public int $size = 1;\n}",
                "<?php\nclass A {\n  const TOP = 5;\n  public int $length = 1;\n}"
            ),
            [
                ("LIMIT".into(), Shift::Renamed),
                ("size".into(), Shift::Renamed)
            ]
        );
        assert!(
            found(
                "a.php",
                "<?php\nclass A {\n  const LIMIT = 5;\n  public int $size = 1;\n}",
                "<?php\nclass A {\n  const LIMIT = 6;\n  public int $size = 2;\n}"
            )
            .is_empty()
        );
        assert_eq!(
            found(
                "a.php",
                "<?php\nenum A: string {\n  case Open = 'open';\n}",
                "<?php\nenum A: string {\n  case Opened = 'open';\n}"
            ),
            [
                ("A".into(), Shift::Changed),
                ("Open".into(), Shift::Renamed)
            ]
        );
        assert_eq!(
            found("a.ts", "export const LIMIT = 5", "export const TOP = 5"),
            [("LIMIT".into(), Shift::Renamed)]
        );
        assert!(
            found(
                "a.ts",
                "export const LIMIT = 5\nconst a = 1",
                "export const LIMIT = 6\nconst b = 1"
            )
            .is_empty()
        );
    }

    #[test]
    fn finds_usages() {
        let root = std::env::temp_dir().join(format!("editar-impact-{}", std::process::id()));
        std::fs::create_dir_all(root.join("src")).unwrap();
        for (name, text) in [
            ("src/a.ts", "export function total() {}"),
            (
                "src/b.tsx",
                "import { total } from './a'\nsubtotal()\ntotal()",
            ),
            ("c.py", "total()"),
            ("d.md", "total"),
        ] {
            std::fs::write(root.join(name), text).unwrap();
        }
        let change = Change {
            name: "total".into(),
            shift: Shift::Changed,
            before: String::new(),
            after: String::new(),
            literal: false,
        };
        let found = usages(&root, Gitignore::empty(), &[change], &root.join("src/a.ts"));
        assert_eq!(found.iter().map(|one| one.line).collect::<Vec<_>>(), [1, 3]);
        assert!(found.iter().all(|one| one.path.ends_with("b.tsx")));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
