use std::{
    io::Write,
    path::{Path, PathBuf},
    process::Stdio,
};

use gpui::App;
use serde_json::Value;

use crate::{actions, guard, language::lsp, language::store, settings};

pub struct Tool {
    pub name: &'static str,
    pub title: &'static str,
    pub lint: bool,
    local: &'static str,
    args: &'static [&'static str],
    pub flags: &'static [(&'static str, &'static str)],
    pub languages: &'static [&'static str],
}

const WEB: &[&str] = &[
    "javascript",
    "javascriptreact",
    "typescript",
    "typescriptreact",
    "css",
    "scss",
    "less",
    "html",
    "vue",
    "json",
    "yaml",
    "markdown",
    "graphql",
];

pub const TOOLS: [Tool; 15] = [
    Tool {
        name: "prettier",
        title: "Prettier",
        lint: false,
        local: "node_modules/.bin/prettier",
        args: &[
            "--config-precedence=prefer-file",
            "--stdin-filepath",
            "{file}",
        ],
        flags: &[
            ("printWidth", "--print-width"),
            ("semi", "--semi"),
            ("singleQuote", "--single-quote"),
            ("jsxSingleQuote", "--jsx-single-quote"),
            ("quoteProps", "--quote-props"),
            ("trailingComma", "--trailing-comma"),
            ("bracketSpacing", "--bracket-spacing"),
            ("bracketSameLine", "--bracket-same-line"),
            ("arrowParens", "--arrow-parens"),
            ("proseWrap", "--prose-wrap"),
            ("htmlWhitespaceSensitivity", "--html-whitespace-sensitivity"),
            ("endOfLine", "--end-of-line"),
            ("vueIndentScriptAndStyle", "--vue-indent-script-and-style"),
            ("singleAttributePerLine", "--single-attribute-per-line"),
        ],
        languages: WEB,
    },
    Tool {
        name: "blade-formatter",
        title: "Blade Formatter",
        lint: false,
        local: "node_modules/.bin/blade-formatter",
        args: &["--stdin"],
        flags: &[
            ("indentSize", "--indent-size"),
            ("wrapLineLength", "--wrap-line-length"),
            ("wrapAttributes", "--wrap-attributes"),
            ("sortTailwindcssClasses", "--sort-tailwindcss-classes"),
        ],
        languages: &["blade"],
    },
    Tool {
        name: "pint",
        title: "Laravel Pint",
        lint: false,
        local: "vendor/bin/pint",
        args: &["--quiet", "{copy}"],
        flags: &[("preset", "--preset")],
        languages: &["php"],
    },
    Tool {
        name: "php-cs-fixer",
        title: "PHP CS Fixer",
        lint: false,
        local: "vendor/bin/php-cs-fixer",
        args: &["fix", "--quiet", "{copy}"],
        flags: &[("rules", "--rules")],
        languages: &["php"],
    },
    Tool {
        name: "phpcbf",
        title: "PHP Code Beautifier",
        lint: false,
        local: "vendor/bin/phpcbf",
        args: &["-q", "--stdin-path={file}", "-"],
        flags: &[("standard", "--standard")],
        languages: &["php"],
    },
    Tool {
        name: "black",
        title: "Black",
        lint: false,
        local: ".venv/bin/black",
        args: &["-q", "--stdin-filename", "{file}", "-"],
        flags: &[],
        languages: &["python"],
    },
    Tool {
        name: "autopep8",
        title: "autopep8",
        lint: false,
        local: ".venv/bin/autopep8",
        args: &["-"],
        flags: &[],
        languages: &["python"],
    },
    Tool {
        name: "stylua",
        title: "StyLua",
        lint: false,
        local: "",
        args: &[
            "--search-parent-directories",
            "--stdin-filepath",
            "{file}",
            "-",
        ],
        flags: &[],
        languages: &["lua"],
    },
    Tool {
        name: "shfmt",
        title: "shfmt",
        lint: false,
        local: "",
        args: &["-filename", "{file}"],
        flags: &[],
        languages: &["shellscript"],
    },
    Tool {
        name: "rustfmt",
        title: "rustfmt",
        lint: false,
        local: "",
        args: &["--emit=stdout", "--edition={edition}"],
        flags: &[],
        languages: &["rust"],
    },
    Tool {
        name: "gofmt",
        title: "gofmt",
        lint: false,
        local: "",
        args: &[],
        flags: &[],
        languages: &["go"],
    },
    Tool {
        name: "clang-format",
        title: "clang-format",
        lint: false,
        local: "",
        args: &["--assume-filename={file}"],
        flags: &[("style", "--style")],
        languages: &["c", "cpp", "java", "csharp", "proto"],
    },
    Tool {
        name: "sql-formatter",
        title: "SQL Formatter",
        lint: false,
        local: "node_modules/.bin/sql-formatter",
        args: &[],
        flags: &[("language", "--language")],
        languages: &["sql"],
    },
    Tool {
        name: "phpstan",
        title: "PHPStan",
        lint: true,
        local: "vendor/bin/phpstan",
        args: &[
            "analyse",
            "--error-format=json",
            "--no-progress",
            "--no-interaction",
            "{file}",
        ],
        flags: &[
            ("level", "--level"),
            ("memoryLimit", "--memory-limit"),
            ("configuration", "--configuration"),
        ],
        languages: &["php"],
    },
    Tool {
        name: "phpcs",
        title: "PHP_CodeSniffer",
        lint: true,
        local: "vendor/bin/phpcs",
        args: &["-q", "--report=json", "{file}"],
        flags: &[("standard", "--standard")],
        languages: &["php"],
    },
];

pub fn named(name: &str) -> Option<&'static Tool> {
    TOOLS.iter().find(|tool| tool.name == name)
}

pub fn chosen(root: Option<&Path>, language: &str, cx: &App) -> Vec<String> {
    let all = root.map_or_else(
        || settings::get("tools", cx),
        |root| settings::of(root, "tools", cx),
    );
    let wanted = all.as_object().into_iter().flatten();
    wanted
        .filter(|(_, languages)| {
            lsp::strings(languages).is_some_and(|all| all.iter().any(|id| id == language))
        })
        .map(|(name, _)| name.clone())
        .collect()
}

pub struct Job {
    pub tool: &'static Tool,
    pub root: PathBuf,
    pub file: PathBuf,
    pub text: String,
    pub indent: String,
    pub options: Value,
}

pub struct Problem {
    pub line: u64,
    pub column: Option<u64>,
    pub severity: u64,
    pub message: String,
}

impl Tool {
    fn command(&self, root: &Path, file: &Path) -> Option<Vec<String>> {
        let mut folders = file
            .ancestors()
            .skip(1)
            .take_while(|folder| folder.starts_with(root));
        let local = folders.find_map(|folder| {
            crate::os::runnable(folder.join(self.local)).filter(|_| !self.local.is_empty())
        });
        let own = local.map(|path| vec![path.to_string_lossy().into_owned()]);
        own.or_else(|| {
            Some(
                store::command_of(self.name)?
                    .into_iter()
                    .filter(|part| !part.starts_with('-'))
                    .collect(),
            )
        })
        .or_else(|| Some(vec![lsp::locate(self.name)?.to_string_lossy().into_owned()]))
    }

    pub fn config(&self, root: &Path) -> Option<&'static str> {
        let names: &[&'static str] = match self.name {
            "phpstan" => &["phpstan.neon", "phpstan.neon.dist", "phpstan.dist.neon"],
            "phpcs" | "phpcbf" => &[
                ".phpcs.xml",
                "phpcs.xml",
                ".phpcs.xml.dist",
                "phpcs.xml.dist",
            ],
            "pint" => &["pint.json"],
            "php-cs-fixer" => &[".php-cs-fixer.php", ".php-cs-fixer.dist.php"],
            "prettier" => &[
                ".prettierrc",
                ".prettierrc.json",
                ".prettierrc.yml",
                ".prettierrc.yaml",
                ".prettierrc.js",
                ".prettierrc.mjs",
                ".prettierrc.cjs",
                "prettier.config.js",
                "prettier.config.mjs",
                "prettier.config.cjs",
                ".prettierrc.toml",
            ],
            "blade-formatter" => &[".bladeformatterrc", ".bladeformatterrc.json"],
            "black" => &["pyproject.toml"],
            "stylua" => &["stylua.toml", ".stylua.toml"],
            "rustfmt" => &["rustfmt.toml", ".rustfmt.toml"],
            "clang-format" => &[".clang-format", "_clang-format"],
            "sql-formatter" => &[".sql-formatter.json"],
            _ => &[],
        };
        names.iter().find(|name| root.join(name).is_file()).copied()
    }

    pub fn is_ready_for(&self, root: &Path, file: &Path) -> bool {
        self.command(root, file).is_some()
    }

    pub fn is_ready(&self, root: Option<&Path>) -> bool {
        let root = root.unwrap_or("/nowhere".as_ref());
        self.command(root, &root.join("a")).is_some()
    }

    pub fn project_commands(&'static self, root: &Path, cx: &App) -> Vec<(&'static str, String)> {
        let Some(program) = self.command(root, &root.join("a")) else {
            return Vec::new();
        };
        let start = program
            .iter()
            .map(|part| actions::quote(&part.replacen(&format!("{}/", root.display()), "", 1)))
            .collect::<Vec<_>>()
            .join(" ");
        let options = Job::new(self, root, &root.join("a"), String::new(), "    ", cx).options;
        let options: String = self
            .options(&options, "    ", true)
            .iter()
            .map(|option| format!(" {}", actions::quote(option)))
            .collect();
        let folders: String = ["app", "src", "lib", "tests"]
            .iter()
            .filter(|folder| root.join(folder).is_dir())
            .map(|folder| format!(" {folder}"))
            .collect();
        let places = if self.config(root).is_some() {
            Some(String::new())
        } else {
            Some(folders).filter(|folders| !folders.is_empty())
        };
        let all: Vec<(&str, Option<String>)> = match self.name {
            "phpstan" => vec![(
                "Check the whole project",
                places.map(|places| format!(" analyse{options}{places}")),
            )],
            "phpcs" => vec![(
                "Check the whole project",
                places.map(|places| format!("{options}{places}")),
            )],
            "phpcbf" => vec![(
                "Fix the whole project",
                places.map(|places| format!("{options}{places}")),
            )],
            "pint" => vec![
                ("Format changed files", Some(format!(" --dirty{options}"))),
                ("Format the whole project", Some(options.clone())),
                (
                    "Check the whole project, without changes",
                    Some(format!(" --test{options}")),
                ),
            ],
            "php-cs-fixer" => vec![
                (
                    "Format the whole project",
                    places
                        .clone()
                        .map(|places| format!(" fix{options}{places}")),
                ),
                (
                    "Check the whole project, without changes",
                    places.map(|places| format!(" fix --dry-run --diff{options}{places}")),
                ),
            ],
            "prettier" | "black" | "stylua" => {
                let write = if self.name == "prettier" {
                    " --write ."
                } else {
                    " ."
                };
                vec![
                    ("Format the whole project", Some(write.into())),
                    (
                        "Check the whole project, without changes",
                        Some(" --check .".into()),
                    ),
                ]
            }
            "gofmt" | "shfmt" => vec![("Format the whole project", Some(" -l -w .".into()))],
            "rustfmt" if root.join("Cargo.toml").is_file() => {
                return vec![
                    ("Format the whole project", "cargo fmt".into()),
                    (
                        "Check the whole project, without changes",
                        "cargo fmt --check".into(),
                    ),
                ];
            }
            _ => Vec::new(),
        };
        all.into_iter()
            .filter_map(|(label, rest)| Some((label, format!("{start}{}", rest?))))
            .collect()
    }

    fn options(&self, options: &Value, indent: &str, styled: bool) -> Vec<String> {
        let mut out: Vec<String> = self
            .flags
            .iter()
            .filter_map(|(key, flag)| match &options[*key] {
                Value::Bool(true) => Some(flag.to_string()),
                Value::Bool(false) if ["semi", "bracketSpacing"].contains(key) => {
                    Some(flag.replacen("--", "--no-", 1))
                }
                Value::Number(number) => Some(format!("{flag}={number}")),
                Value::String(text) if !text.is_empty() => Some(format!("{flag}={text}")),
                _ => None,
            })
            .collect();
        if self.name == "shfmt" && indent != "\t" && !styled {
            out.push(format!("-i={}", indent.len()));
        }
        if self.name == "prettier" {
            let width = options["tabWidth"].as_u64().unwrap_or(if indent == "\t" {
                4
            } else {
                indent.len() as u64
            });
            out.push(format!("--tab-width={width}"));
            out.extend(
                (options["useTabs"].as_bool().unwrap_or(indent == "\t"))
                    .then(|| "--use-tabs".to_string()),
            );
        }
        out
    }
}

impl Job {
    pub fn new(
        tool: &'static Tool,
        root: &Path,
        file: &Path,
        text: String,
        indent: &str,
        cx: &App,
    ) -> Self {
        let mut options = settings::of(root, "server_settings", cx)[tool.name].clone();
        if options.is_object() && tool.config(root).is_some() {
            for key in ["level", "configuration", "standard", "preset", "rules"] {
                options[key] = Value::Null;
            }
        }
        if options["configuration"]
            .as_str()
            .is_some_and(|file| !root.join(file).is_file())
        {
            options["configuration"] = Value::Null;
        }
        Self {
            tool,
            root: root.into(),
            file: file.into(),
            text,
            indent: indent.into(),
            options,
        }
    }

    fn run(&self, file: &Path, input: bool) -> Result<(Option<i32>, String, String), String> {
        if !crate::trust::allows(&self.root) {
            return Err(crate::trust::BLOCKED.into());
        }
        let title = self.tool.title;
        let command = self.tool.command(&self.root, &self.file).ok_or_else(|| {
            format!("{title} is not installed. Install it in Settings › Language servers.")
        })?;
        let path = file.to_string_lossy();
        let manifests = self
            .file
            .ancestors()
            .filter_map(|folder| std::fs::read_to_string(folder.join("Cargo.toml")).ok());
        let edition = if self.tool.name == "rustfmt" {
            manifests
                .filter_map(|text| {
                    text.split("edition")
                        .nth(1)?
                        .split('"')
                        .nth(1)
                        .filter(|year| year.len() == 4)
                        .map(str::to_string)
                })
                .next()
        } else {
            None
        }
        .unwrap_or("2021".into());
        let start = if self.tool.lint {
            guard::gentle(&command[0])
        } else {
            guard::command(&command[0])
        };
        let mut child = { start }
            .args(&command[1..])
            .args(
                self.tool
                    .args
                    .iter()
                    .take(if self.tool.lint { 1 } else { 0 }),
            )
            .args(
                self.tool.options(
                    &self.options,
                    &self.indent,
                    self.file
                        .ancestors()
                        .any(|folder| folder.join(".editorconfig").is_file()),
                ),
            )
            .args(
                self.tool
                    .args
                    .iter()
                    .skip(if self.tool.lint { 1 } else { 0 })
                    .map(|arg| {
                        arg.replace("{file}", &path)
                            .replace("{copy}", &path)
                            .replace("{edition}", &edition)
                    }),
            )
            .current_dir(&self.root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("{title}: {error}"))?;
        let stdin = child.stdin.take();
        let text = if input {
            self.text.clone()
        } else {
            String::new()
        };
        let writer =
            std::thread::spawn(move || stdin.map(|mut stdin| stdin.write_all(text.as_bytes())));
        let output = child
            .wait_with_output()
            .map_err(|error| format!("{title}: {error}"))?;
        let _ = writer.join();
        Ok((
            output.status.code(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ))
    }

    fn complaint(&self, errors: &str, out: &str) -> String {
        let line = errors
            .lines()
            .chain(out.lines())
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("it stopped without a message");
        format!(
            "{}: {}",
            self.tool.title,
            line.chars().take(240).collect::<String>()
        )
    }

    pub fn format(&self) -> Result<String, String> {
        if !self.tool.args.contains(&"{copy}") {
            let (code, out, errors) = self.run(&self.file, true)?;
            let done = code == Some(0) || self.tool.name == "phpcbf" && matches!(code, Some(1 | 2));
            return if done && (!out.is_empty() || self.text.trim().is_empty()) {
                Ok(out)
            } else {
                Err(self.complaint(&errors, &out))
            };
        }
        let folder = settings::cache_dir().join(format!(
            "format-{}-{:x}",
            std::process::id(),
            self as *const Self as usize
        ));
        let copy = folder.join(self.file.file_name().unwrap_or_default());
        let outcome = std::fs::create_dir_all(&folder)
            .and_then(|_| std::fs::write(&copy, &self.text))
            .map_err(|error| error.to_string())
            .and_then(|_| {
                let (code, out, errors) = self.run(&copy, false)?;
                if code != Some(0) {
                    return Err(self.complaint(&errors, &out));
                }
                std::fs::read_to_string(&copy).map_err(|error| error.to_string())
            });
        let _ = std::fs::remove_dir_all(&folder);
        outcome
    }

    pub fn lint(&self) -> Result<Vec<Problem>, String> {
        let (_, out, errors) = self.run(&self.file, false)?;
        let start = out.find('{').ok_or_else(|| self.complaint(&errors, &out))?;
        let found: Value =
            serde_json::from_str(out[start..].trim()).map_err(|_| self.complaint(&errors, &out))?;
        if let Some(error) = found["errors"]
            .as_array()
            .and_then(|all| all.first()?.as_str())
        {
            return Err(self.complaint(error, ""));
        }
        Ok(problems(&found))
    }
}

fn problems(found: &Value) -> Vec<Problem> {
    let files = found["files"].as_object().into_iter().flatten();
    files
        .flat_map(|(_, file)| file["messages"].as_array().into_iter().flatten())
        .map(|item| {
            let tip = item["tip"]
                .as_str()
                .map(|tip| format!("\n{tip}"))
                .unwrap_or_default();
            Problem {
                line: item["line"].as_u64().unwrap_or(1).max(1),
                column: item["column"].as_u64(),
                severity: if item["type"] == "WARNING" { 2 } else { 1 },
                message: format!("{}{tip}", item["message"].as_str().unwrap_or_default()),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_reports() {
        let stan = json!({ "files": { "/a.php": { "messages": [{ "message": "Undefined", "line": 3, "tip": "Check" }, { "message": "File", "line": null }] } }, "errors": [] });
        let found = problems(&stan);
        assert_eq!(
            (found[0].line, found[0].message.as_str(), found[1].line),
            (3, "Undefined\nCheck", 1)
        );
        let sniffer = json!({ "files": { "/a.php": { "messages": [{ "message": "Tabs", "line": 2, "column": 5, "type": "WARNING" }] } } });
        assert_eq!(
            (problems(&sniffer)[0].severity, problems(&sniffer)[0].column),
            (2, Some(5))
        );
    }

    #[test]
    fn builds_flags() {
        let prettier = named("prettier").unwrap();
        let flags = prettier.options(&json!({ "semi": false, "singleQuote": true, "jsxSingleQuote": false, "printWidth": 100 }), "  ", false);
        assert_eq!(
            flags,
            [
                "--print-width=100",
                "--no-semi",
                "--single-quote",
                "--tab-width=2"
            ]
        );
        assert_eq!(
            prettier.options(&json!({}), "\t", false),
            ["--tab-width=4", "--use-tabs"]
        );
    }
}
