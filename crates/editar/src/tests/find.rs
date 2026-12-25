use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::OnceLock,
};

use regex::Regex;
use serde_json::{Value, json};

use crate::{
    debug::{Adapter, Launch},
    language::packages,
    os::runnable,
};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Runner {
    Cargo,
    Go,
    Pytest,
    Vitest,
    Jest,
    Playwright,
    Node,
    Pest,
    PhpUnit,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Unit {
    pub runner: Runner,
    pub dir: PathBuf,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub enum State {
    #[default]
    Idle,
    Waiting,
    Passed,
    Skipped,
    Failed,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Found {
    pub group: String,
    pub name: String,
    pub line: usize,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Outcome {
    pub file: Option<PathBuf>,
    pub group: String,
    pub name: String,
    pub line: Option<usize>,
    pub state: State,
    pub seconds: Option<f64>,
    pub message: String,
    pub detail: String,
}

pub struct Pick<'a> {
    pub path: &'a Path,
    pub tests: Vec<&'a Found>,
}

pub struct Order {
    pub command: Vec<String>,
    pub env: Vec<(&'static str, String)>,
}

macro_rules! pattern {
    ($text:expr) => {{
        static PATTERN: OnceLock<Regex> = OnceLock::new();
        PATTERN.get_or_init(|| Regex::new($text).expect("valid pattern"))
    }};
}

pub fn may_hold_tests(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    match path
        .extension()
        .and_then(|end| end.to_str())
        .unwrap_or_default()
    {
        "rs" => true,
        "go" => name.ends_with("_test.go"),
        "py" => name.starts_with("test_") || name.ends_with("_test.py"),
        "php" => name.ends_with("Test.php"),
        "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "mts" | "cts" => {
            name.contains(".test.")
                || name.contains(".spec.")
                || path
                    .components()
                    .any(|part| part.as_os_str() == "__tests__")
        }
        _ => false,
    }
}

pub fn uses(test: &Path, text: &str, changed: &Path) -> bool {
    if test == changed {
        return true;
    }
    let stem = |path: &Path| {
        path.file_stem()
            .map(|stem| stem.to_string_lossy().to_string())
    };
    let common = ["mod", "lib", "main", "index", "__init__"];
    let name = stem(changed).filter(|name| !common.contains(&name.as_str()));
    let Some(name) = name.or_else(|| stem(changed.parent()?)) else {
        return false;
    };
    let same = test.extension() == changed.extension();
    if same
        && changed.extension().is_some_and(|end| end == "go")
        && test.parent() == changed.parent()
    {
        return true;
    }
    let own = stem(test).unwrap_or_default().to_lowercase();
    let own = own.replace(".test", "").replace(".spec", "");
    let own = own.trim_start_matches("test_").trim_end_matches("_test");
    let lower = name.to_lowercase();
    if own == lower || own.strip_suffix("test") == Some(&lower) {
        return true;
    }
    let brings =
        pattern!(r"^\s*(use|pub use|mod|import|from|export|\}\s*from)\b|\brequire|\bimport\(");
    let mut lines = text.lines().filter(|line| brings.is_match(line));
    lines.any(|line| {
        line.split(|c: char| !c.is_alphanumeric() && !"_-.".contains(c))
            .flat_map(|word| {
                [
                    word,
                    word.rsplit('.').next().unwrap_or(word),
                    word.split('.').next().unwrap_or(word),
                ]
            })
            .any(|word| word == name)
    })
}

pub fn read(path: &Path, text: &str) -> Vec<Found> {
    if !may_hold_tests(path) {
        return Vec::new();
    }
    let end = path
        .extension()
        .and_then(|end| end.to_str())
        .unwrap_or_default();
    let mut out: Vec<Found> = Vec::new();
    let mut groups: Vec<(usize, String)> = Vec::new();
    let mut marked = false;
    for (line, text) in text.lines().enumerate() {
        let trimmed = text.trim_start();
        let depth = text.len() - trimmed.len();
        let mut add = |groups: &[(usize, String)], name: String| {
            let group: Vec<_> = groups.iter().map(|(_, name)| name.as_str()).collect();
            out.push(Found {
                group: group.join(" "),
                name,
                line,
            })
        };
        match end {
            "rs" => {
                if pattern!(r"^#\[(?:\w+::)*(?:test|rstest|test_case)\b").is_match(trimmed) {
                    marked = true;
                } else if marked
                    && let Some(found) = pattern!(r"^[^/]*\bfn\s+(\w+)").captures(trimmed)
                {
                    marked = false;
                    add(&[], found[1].into());
                }
            }
            "go" => {
                if let Some(found) = pattern!(r"^func (Test\w*)\(\w+ \*testing\.T\)").captures(text)
                {
                    add(&[], found[1].into());
                }
            }
            "py" => {
                if !trimmed.is_empty() && !trimmed.starts_with(['#', ')']) {
                    groups.retain(|(at, _)| *at < depth);
                }
                if let Some(found) = pattern!(r"^class (\w+)").captures(trimmed) {
                    groups.push((depth, found[1].into()));
                } else if let Some(found) =
                    pattern!(r"^(?:async )?def (test\w*)\(").captures(trimmed)
                {
                    add(&groups, found[1].into());
                }
            }
            "php" => {
                if pattern!(r"^#\[(?:\w+\\)*Test\b|@test\b").is_match(trimmed) {
                    marked = true;
                } else if let Some(found) = pattern!(r"^[\w ]*\bfunction (\w+)\(").captures(trimmed)
                {
                    if marked || found[1].starts_with("test") {
                        add(&[], found[1].into());
                    }
                    marked = false;
                } else if let Some(found) = pattern!(
                    r#"^(it|test|describe)\(\s*(?:'((?:[^'\\]|\\.)+)'|"((?:[^"\\]|\\.)+)")"#
                )
                .captures(trimmed)
                {
                    let name = title(&found);
                    groups.retain(|(at, _)| *at < depth);
                    match &found[1] {
                        "describe" => groups.push((depth, name)),
                        "it" => add(&groups, format!("it {name}")),
                        _ => add(&groups, name),
                    }
                }
            }
            _ => {
                let call = pattern!(
                    r#"^(it|test|describe|suite)(?:\.\w+)*(?:\([^"'`]*\))?\(\s*(?:'((?:[^'\\]|\\.)+)'|"((?:[^"\\]|\\.)+)"|`((?:[^`\\]|\\.)+)`)"#
                );
                if let Some(found) = call.captures(trimmed) {
                    let name = title(&found);
                    groups.retain(|(at, _)| *at < depth);
                    let group = matches!(&found[1], "describe" | "suite")
                        || trimmed.starts_with("test.describe");
                    if group {
                        groups.push((depth, name));
                    } else {
                        add(&groups, name);
                    }
                }
            }
        }
    }
    out
}

fn title(found: &regex::Captures) -> String {
    let text = (2..found.len()).find_map(|ix| found.get(ix));
    pattern!(r"\\(.)")
        .replace_all(text.map_or("", |text| text.as_str()), "$1")
        .into_owned()
}

fn nearest<'a>(path: &'a Path, root: &Path, wanted: &[&str]) -> Option<&'a Path> {
    path.ancestors()
        .skip(1)
        .take_while(|place| place.starts_with(root))
        .find(|place| wanted.iter().any(|name| place.join(name).is_file()))
}

pub fn unit_of(path: &Path, root: &Path, text: &str) -> Option<Unit> {
    let content = |path: PathBuf| std::fs::read_to_string(path).unwrap_or_default();
    let unit = |runner, dir: &Path| {
        Some(Unit {
            runner,
            dir: dir.into(),
        })
    };
    match path.extension()?.to_str()? {
        "rs" => {
            let near = nearest(path, root, &["Cargo.toml"])?;
            let whole = near
                .ancestors()
                .take_while(|place| place.starts_with(root))
                .find(|place| content(place.join("Cargo.toml")).contains("[workspace"));
            unit(Runner::Cargo, whole.unwrap_or(near))
        }
        "go" => unit(Runner::Go, nearest(path, root, &["go.mod"])?),
        "py" => {
            let known = ["pytest.ini", "pyproject.toml", "tox.ini", "setup.cfg"];
            unit(Runner::Pytest, nearest(path, root, &known).unwrap_or(root))
        }
        "php" => {
            let has = |name: &str| {
                path.ancestors()
                    .take_while(|place| place.starts_with(root))
                    .find(|place| place.join("vendor/bin").join(name).is_file())
            };
            match has("pest") {
                Some(place) => unit(Runner::Pest, place),
                None => unit(Runner::PhpUnit, has("phpunit")?),
            }
        }
        _ => {
            if text.contains("@playwright/test") {
                return unit(Runner::Playwright, nearest(path, root, &["package.json"])?);
            }
            if text.contains("node:test") {
                return unit(Runner::Node, nearest(path, root, &["package.json"])?);
            }
            path.ancestors()
                .take_while(|place| place.starts_with(root))
                .find_map(|place| {
                    let text = content(place.join("package.json"));
                    if text.contains("vitest") {
                        unit(Runner::Vitest, place)
                    } else if text.contains("jest") {
                        unit(Runner::Jest, place)
                    } else {
                        None
                    }
                })
        }
    }
}

fn package_of(path: &Path, dir: &Path) -> Option<String> {
    let place = nearest(path, dir, &["Cargo.toml"])?;
    let text = std::fs::read_to_string(place.join("Cargo.toml")).ok()?;
    pattern!(r#"(?s)\[package\].*?\nname\s*=\s*"([^"]+)""#)
        .captures(&text)
        .map(|found| found[1].to_string())
}

fn target_of(path: &Path, dir: &Path) -> Option<Vec<String>> {
    let place = nearest(path, dir, &["Cargo.toml"])?;
    let inside = path.strip_prefix(place).ok()?;
    let mut parts = inside.iter().map(|part| part.to_string_lossy());
    match parts.next()?.as_ref() {
        "tests" => {
            let name = parts.next()?;
            let name = name.trim_end_matches(".rs").to_string();
            Some(vec!["--test".into(), name])
        }
        _ if place.join("src/lib.rs").is_file() => Some(vec!["--lib".into()]),
        _ => Some(vec!["--bins".into()]),
    }
}

fn program(dir: &Path, name: &str) -> Vec<String> {
    let own = dir
        .ancestors()
        .find_map(|place| runnable(place.join("node_modules/.bin").join(name)));
    match own {
        Some(path) => vec![path.to_string_lossy().into_owned()],
        None => packages::run_once(name)
            .split(' ')
            .map(str::to_string)
            .collect(),
    }
}

fn full(test: &Found) -> String {
    format!("{} {}", test.group, test.name).trim().to_string()
}

pub fn wide(name: &str) -> String {
    pattern!(r"%[a-zA-Z#%]|\\\$\\\{.*?\\\}|\\\$[\w#]+(?:\\\.\w+)*")
        .replace_all(&regex::escape(name), ".*")
        .into_owned()
}

fn any_of(names: impl Iterator<Item = String>) -> String {
    let mut names: Vec<_> = names.map(|name| wide(&name)).collect();
    names.dedup();
    names.join("|")
}

fn shown(path: &Path, dir: &Path) -> String {
    crate::os::slashed(path.strip_prefix(dir).unwrap_or(path))
}

fn narrowed(picks: &[Pick]) -> Option<String> {
    (!picks.is_empty() && picks.iter().all(|pick| !pick.tests.is_empty())).then(|| {
        any_of(
            picks
                .iter()
                .flat_map(|pick| &pick.tests)
                .map(|test| full(test)),
        )
    })
}

pub fn order(unit: &Unit, picks: &[Pick], report: &Path, cover: Option<&Path>) -> Order {
    let text = |path: &Path| path.to_string_lossy().into_owned();
    let dir = &unit.dir;
    let paths = || picks.iter().map(|pick| shown(pick.path, dir));
    let mut env = vec![("NO_COLOR", "1".to_string()), ("FORCE_COLOR", "0".into())];
    let mut command: Vec<String>;
    macro_rules! add {
        ($($part:expr),* $(,)?) => { command.extend([$(String::from($part)),*]) };
    }
    match unit.runner {
        Runner::Cargo => {
            command = vec!["cargo".into()];
            match cover {
                Some(cover) => add![
                    "llvm-cov",
                    "--ignore-run-fail",
                    "--lcov",
                    "--output-path",
                    text(cover)
                ],
                None => add!["test", "--no-fail-fast"],
            }
            if picks.is_empty() {
                add!["--workspace"];
            }
            let mut targets: Vec<String> = Vec::new();
            for pick in picks {
                if let Some(name) = package_of(pick.path, dir)
                    && !command.contains(&name)
                {
                    add!["-p", name];
                }
                let target = target_of(pick.path, dir).unwrap_or_default();
                if !targets.ends_with(&target) {
                    targets.extend(target);
                }
            }
            if picks.len() == 1 {
                command.extend(targets);
            }
            if !picks.is_empty() {
                add!["--"];
                for pick in picks {
                    command.extend(pick.tests.iter().map(|test| test.name.clone()));
                }
            }
        }
        Runner::Go => {
            command = vec!["go".into(), "test".into(), "-json".into()];
            if let Some(cover) = cover {
                add![format!("-coverprofile={}", text(cover)), "-coverpkg=./..."];
            }
            if !picks.is_empty() {
                let tests = picks.iter().flat_map(|pick| &pick.tests);
                let names = any_of(tests.map(|test| test.name.clone()));
                if !names.is_empty() {
                    add!["-run", format!("^({names})$")];
                }
            }
            let mut folders: Vec<_> = picks
                .iter()
                .filter_map(|pick| pick.path.parent())
                .map(|folder| format!("./{}", shown(folder, dir)))
                .collect();
            folders.dedup();
            if folders.is_empty() {
                folders.push("./...".into());
            }
            command.extend(folders);
        }
        Runner::Pytest => {
            let python = crate::actions::python(dir, dir)
                .trim_matches('\'')
                .to_string();
            command = vec![python];
            add![
                "-m",
                "pytest",
                "-q",
                format!("--junitxml={}", text(report)),
                "-o",
                "junit_family=xunit1"
            ];
            if let Some(cover) = cover {
                add!["--cov", format!("--cov-report=lcov:{}", text(cover))];
            }
            for pick in picks {
                if pick.tests.is_empty() {
                    add![shown(pick.path, dir)];
                }
                for test in &pick.tests {
                    let place = shown(pick.path, dir);
                    let owner = test.group.replace(' ', "::");
                    add![if owner.is_empty() {
                        format!("{place}::{}", test.name)
                    } else {
                        format!("{place}::{owner}::{}", test.name)
                    }];
                }
            }
        }
        Runner::Vitest | Runner::Jest => {
            let vitest = unit.runner == Runner::Vitest;
            command = program(dir, if vitest { "vitest" } else { "jest" });
            if vitest {
                add![
                    "run",
                    "--reporter=json",
                    format!("--outputFile={}", text(report))
                ];
            } else {
                add![
                    "--json",
                    format!("--outputFile={}", text(report)),
                    "--testLocationInResults"
                ];
            }
            if let Some(cover) = cover.and_then(Path::parent).map(text) {
                if vitest {
                    add![
                        "--coverage.enabled",
                        "--coverage.reporter=lcov",
                        "--coverage.reportOnFailure=true",
                        format!("--coverage.reportsDirectory={cover}")
                    ];
                } else {
                    add![
                        "--coverage",
                        "--coverageReporters=lcovonly",
                        format!("--coverageDirectory={cover}")
                    ];
                }
            }
            if let Some(names) = narrowed(picks) {
                add!["-t", format!("^({})$", names.replace(' ', "( | > )"))];
            }
            if !vitest && !picks.is_empty() {
                add!["--runTestsByPath"];
            }
            command.extend(paths());
        }
        Runner::Playwright => {
            command = program(dir, "playwright");
            add!["test", "--reporter=json"];
            env.push(("PLAYWRIGHT_JSON_OUTPUT_FILE", text(report)));
            env.push(("PLAYWRIGHT_JSON_OUTPUT_NAME", text(report)));
            if let Some(names) = narrowed(picks) {
                add!["-g", format!("({names})$")];
            }
            command.extend(paths());
        }
        Runner::Node => {
            command = vec!["node".into(), "--test".into()];
            add![
                "--test-reporter=junit",
                format!("--test-reporter-destination={}", text(report))
            ];
            if let Some(cover) = cover {
                add![
                    "--experimental-test-coverage",
                    "--test-reporter=lcov",
                    format!("--test-reporter-destination={}", text(cover))
                ];
            }
            if narrowed(picks).is_some() {
                let tests = picks.iter().flat_map(|pick| &pick.tests);
                let names = any_of(tests.map(|test| test.name.clone()));
                add![format!("--test-name-pattern=(^| )({names})$")];
            }
            command.extend(paths());
        }
        Runner::Pest | Runner::PhpUnit => {
            let name = if unit.runner == Runner::Pest {
                "pest"
            } else {
                "phpunit"
            };
            command = vec!["php".into(), text(&dir.join("vendor/bin").join(name))];
            add!["--log-junit", text(report)];
            match cover {
                Some(cover) => {
                    add!["--coverage-clover", text(cover)];
                    env.push(("XDEBUG_MODE", "coverage".into()));
                }
                None => env.push(("XDEBUG_MODE", "off".into())),
            }
            let tests = picks.iter().flat_map(|pick| &pick.tests);
            let names = tests.map(|test| match test.name.strip_prefix("it ") {
                Some(rest) => rest.to_string(),
                None => test.name.clone(),
            });
            if narrowed(picks).is_some() {
                add![
                    "--filter",
                    format!("({})( with data set.*)?$", any_of(names))
                ];
            } else if picks.len() > 1 {
                let stems = picks.iter().filter_map(|pick| pick.path.file_stem());
                add![
                    "--filter",
                    format!(
                        "({})",
                        any_of(stems.map(|stem| stem.to_string_lossy().into_owned()))
                    )
                ];
            }
            if picks.len() == 1 {
                command.extend(paths());
            }
        }
    }
    Order { command, env }
}

pub fn plainly(unit: &Unit, path: &Path, test: &Found) -> String {
    let pick = Pick {
        path,
        tests: vec![test],
    };
    let report = Path::new("editar-report");
    let extra = [
        "--log-junit",
        "--reporter=json",
        "--json",
        "-json",
        "--testLocationInResults",
        "--test-reporter=junit",
    ];
    let dir = unit.dir.to_string_lossy();
    let parts = order(unit, &[pick], report, None).command;
    let parts = parts
        .iter()
        .filter(|part| !part.contains("editar-report") && !extra.contains(&part.as_str()))
        .map(|part| crate::actions::quote(&part.replace(dir.as_ref(), ".")));
    parts.collect::<Vec<_>>().join(" ")
}

pub fn missing_coverage(unit: &Unit) -> Option<&'static str> {
    let has = |name: &str| {
        unit.dir
            .ancestors()
            .any(|place| place.join("node_modules").join(name).is_dir())
    };
    let answers = |program: &str, args: &[&str], wanted: &str| {
        crate::os::command(program)
            .args(args)
            .current_dir(&unit.dir)
            .output()
            .is_ok_and(|out| {
                out.status.success() && String::from_utf8_lossy(&out.stdout).contains(wanted)
            })
    };
    match unit.runner {
        Runner::Cargo => (!crate::os::on_path("cargo-llvm-cov").is_some())
            .then_some("cargo install cargo-llvm-cov"),
        Runner::Vitest => (!has("@vitest/coverage-v8") && !has("@vitest/coverage-istanbul"))
            .then_some("npm install -D @vitest/coverage-v8"),
        Runner::Pytest => {
            let python = crate::actions::python(&unit.dir, &unit.dir);
            (!answers(
                python.trim_matches('\''),
                &["-c", "import pytest_cov; print('yes')"],
                "yes",
            ))
            .then_some("pip install pytest-cov")
        }
        Runner::Pest | Runner::PhpUnit => (!answers(
            "php",
            &[
                "-r",
                "echo extension_loaded('xdebug') || extension_loaded('pcov') ? 'yes' : '';",
            ],
            "yes",
        ))
        .then_some("pecl install pcov"),
        _ => None,
    }
}

pub fn launch(unit: &Unit, path: &Path, test: &Found) -> Option<Launch> {
    let dir = &unit.dir;
    let file = shown(path, dir);
    let pick = Pick {
        path,
        tests: vec![test],
    };
    let only = narrowed(&[pick]).map(|names| format!("^({})$", names.replace(' ', "( | > )")))?;
    let node = |inside: &str, args: Vec<String>| {
        let program = dir
            .ancestors()
            .map(|place| place.join("node_modules").join(inside))
            .find(|path| path.is_file())?;
        Some((Adapter::Node, json!({ "program": program, "args": args })))
    };
    let (adapter, config) = match unit.runner {
        Runner::Cargo => {
            let mut build: Vec<String> = ["cargo", "test", "--no-run"].map(String::from).into();
            build.extend(
                package_of(path, dir)
                    .into_iter()
                    .flat_map(|name| ["-p".into(), name]),
            );
            build.extend(target_of(path, dir).unwrap_or_default());
            let config = json!({ "args": [test.name, "--nocapture"] });
            return Some(Launch::new(&test.name, Adapter::Native, dir, config).built_with(build));
        }
        Runner::Go => {
            let config = json!({ "mode": "test", "program": path.parent()?, "args": ["-test.run", format!("^{}$", test.name)] });
            (Adapter::Go, config)
        }
        Runner::Pytest => {
            let owner = test.group.replace(' ', "::");
            let place = [file, owner, test.name.clone()];
            let place: Vec<_> = place.into_iter().filter(|part| !part.is_empty()).collect();
            let python = crate::actions::python(dir, dir);
            let config = json!({ "module": "pytest", "args": [place.join("::")], "python": [python.trim_matches('\'')] });
            (Adapter::Python, config)
        }
        Runner::Vitest => node(
            "vitest/vitest.mjs",
            vec![
                "run".into(),
                file,
                "-t".into(),
                only,
                "--no-file-parallelism".into(),
                "--testTimeout=0".into(),
            ],
        )?,
        Runner::Jest => node(
            "jest/bin/jest.js",
            vec![
                "--runInBand".into(),
                "--testTimeout=1000000".into(),
                "-t".into(),
                only,
                "--runTestsByPath".into(),
                file,
            ],
        )?,
        Runner::Node => (Adapter::Node, json!({ "program": path })),
        Runner::Pest | Runner::PhpUnit => {
            let name = if unit.runner == Runner::Pest {
                "pest"
            } else {
                "phpunit"
            };
            let mut config = crate::actions::xdebug(&dir.join("vendor/bin").join(name));
            let name = test.name.strip_prefix("it ").unwrap_or(&test.name);
            config["args"] = json!([file, "--filter", regex::escape(name)]);
            (Adapter::Php, config)
        }
        Runner::Playwright => return None,
    };
    Some(Launch::new(&test.name, adapter, dir, config))
}

pub fn plain(text: &str) -> String {
    pattern!(r"\x1b\[[0-9;?]*[A-Za-z]")
        .replace_all(text, "")
        .into_owned()
}

fn brief(text: &str) -> String {
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let mut out = lines.next().unwrap_or_default().to_string();
    for line in lines
        .take_while(|line| !line.starts_with("at "))
        .filter(|line| pattern!(r"(?i)^(expected|received|actual|left|right)\b").is_match(line))
        .take(2)
    {
        out.push_str(", ");
        out.push_str(line);
    }
    out.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(240)
        .collect()
}

fn from_jest(value: &Value) -> Vec<Outcome> {
    let mut out = Vec::new();
    for file in value["testResults"].as_array().into_iter().flatten() {
        let path = file["name"].as_str().map(PathBuf::from);
        let all = file["assertionResults"].as_array();
        let broken = plain(file["message"].as_str().unwrap_or_default());
        if all.is_none_or(|all| all.is_empty()) && !broken.is_empty() {
            out.push(Outcome {
                file: path.clone(),
                state: State::Failed,
                message: brief(&broken),
                detail: broken,
                ..Outcome::default()
            });
        }
        for one in all.into_iter().flatten() {
            let detail: Vec<_> = crate::language::lsp::strings(&one["failureMessages"])
                .unwrap_or_default()
                .iter()
                .map(|text| plain(text))
                .collect();
            let detail = detail.join("\n\n");
            out.push(Outcome {
                file: path.clone(),
                group: crate::language::lsp::strings(&one["ancestorTitles"])
                    .unwrap_or_default()
                    .join(" "),
                name: one["title"].as_str().unwrap_or_default().into(),
                line: one["location"]["line"]
                    .as_u64()
                    .map(|line| line as usize - 1),
                state: match one["status"].as_str() {
                    Some("passed") => State::Passed,
                    Some("failed") => State::Failed,
                    _ => State::Skipped,
                },
                seconds: one["duration"].as_f64().map(|time| time / 1000.),
                message: brief(&detail),
                detail,
            });
        }
    }
    out
}

fn from_playwright(value: &Value) -> Vec<Outcome> {
    fn visit(suite: &Value, dir: &Path, groups: &[&str], out: &mut Vec<Outcome>) {
        for spec in suite["specs"].as_array().into_iter().flatten() {
            let runs = || {
                spec["tests"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|test| test["results"].as_array()?.last())
            };
            let detail: Vec<_> = runs()
                .filter_map(|run| {
                    run["error"]["stack"]
                        .as_str()
                        .or(run["error"]["message"].as_str())
                })
                .map(plain)
                .collect();
            let skipped = runs().all(|run| run["status"] == "skipped");
            let detail = detail.join("\n\n");
            out.push(Outcome {
                file: spec["file"].as_str().map(|file| dir.join(file)),
                group: groups.join(" "),
                name: spec["title"].as_str().unwrap_or_default().into(),
                line: spec["line"].as_u64().map(|line| line as usize - 1),
                state: match (skipped, spec["ok"] == true) {
                    (true, _) => State::Skipped,
                    (_, true) => State::Passed,
                    _ => State::Failed,
                },
                seconds: Some(
                    runs()
                        .filter_map(|run| run["duration"].as_f64())
                        .sum::<f64>()
                        / 1000.,
                ),
                message: brief(&detail),
                detail,
            });
        }
        for inner in suite["suites"].as_array().into_iter().flatten() {
            let mut groups = groups.to_vec();
            groups.extend(
                inner["title"]
                    .as_str()
                    .filter(|_| !inner["line"].is_null() && inner["line"] != 0),
            );
            visit(inner, dir, &groups, out);
        }
    }
    let mut out = Vec::new();
    let dir = PathBuf::from(value["config"]["rootDir"].as_str().unwrap_or_default());
    visit(value, &dir, &[], &mut out);
    out
}

fn from_junit(text: &str, unit: &Unit) -> Vec<Outcome> {
    let Ok(document) = roxmltree::Document::parse(text) else {
        return Vec::new();
    };
    let cases = document
        .descendants()
        .filter(|node| node.has_tag_name("testcase"));
    cases
        .map(|case| {
            let fault = case
                .children()
                .find(|node| node.has_tag_name("failure") || node.has_tag_name("error"));
            let skipped = case.children().any(|node| node.has_tag_name("skipped"));
            let detail = fault
                .map(|node| {
                    let (title, text) = (
                        node.attribute("message").unwrap_or_default(),
                        node.text().unwrap_or_default(),
                    );
                    if text.trim().is_empty() { title } else { text }
                })
                .map(plain)
                .unwrap_or_default();
            let name = case.attribute("name").unwrap_or_default();
            let detail = detail
                .strip_prefix(name)
                .map_or(detail.clone(), String::from);
            let name = name.rsplit(" → ").next().unwrap_or(name);
            let mut file = case.attribute("file").map(PathBuf::from);
            if let Some((path, _)) = case
                .attribute("file")
                .and_then(|file| file.split_once(".php::"))
            {
                file = Some(format!("{path}.php").into());
            }
            let owner = case.attribute("classname").unwrap_or_default();
            let message = match fault.and_then(|node| node.attribute("message")) {
                Some(message) => brief(message),
                None => {
                    let rest = detail.split_once('\n').map_or("", |(_, rest)| rest);
                    let rest = if rest.starts_with("at ") { "" } else { rest };
                    brief(if rest.trim().is_empty() {
                        &detail
                    } else {
                        rest
                    })
                }
            };
            let group = match unit.runner {
                Runner::Pytest => {
                    let stem = file.as_ref().and_then(|path| path.file_stem());
                    let stem = stem.unwrap_or_default().to_string_lossy().into_owned();
                    owner
                        .split('.')
                        .skip_while(|part| *part != stem)
                        .skip(1)
                        .collect::<Vec<_>>()
                        .join(" ")
                }
                Runner::Node => owner.trim_start_matches("test").into(),
                _ => String::new(),
            };
            Outcome {
                file: file.map(|path| unit.dir.join(path)),
                group,
                name: name.into(),
                line: case
                    .attribute("line")
                    .and_then(|line| line.parse::<usize>().ok())
                    .map(|line| line.saturating_sub((unit.runner != Runner::Pytest) as usize)),
                state: if fault.is_some() {
                    State::Failed
                } else if skipped {
                    State::Skipped
                } else {
                    State::Passed
                },
                seconds: case.attribute("time").and_then(|time| time.parse().ok()),
                message,
                detail,
            }
        })
        .collect()
}

pub fn from_report(unit: &Unit, report: &Path) -> Vec<Outcome> {
    let text = std::fs::read_to_string(report).unwrap_or_default();
    match unit.runner {
        Runner::Vitest | Runner::Jest => {
            from_jest(&serde_json::from_str(&text).unwrap_or_default())
        }
        Runner::Playwright => from_playwright(&serde_json::from_str(&text).unwrap_or_default()),
        Runner::Cargo | Runner::Go => Vec::new(),
        _ => from_junit(&text, unit),
    }
}

#[derive(Default)]
pub struct Listener {
    target: String,
    block: Option<(String, String)>,
    said: HashMap<(String, String), String>,
}

impl Listener {
    pub fn hear(&mut self, unit: &Unit, line: &str) -> (Option<Outcome>, Option<String>) {
        match unit.runner {
            Runner::Cargo => (self.cargo(unit, line), Some(line.into())),
            Runner::Go => self.go(unit, line),
            _ => (None, Some(line.into())),
        }
    }

    fn cargo(&mut self, unit: &Unit, line: &str) -> Option<Outcome> {
        if let Some(found) = pattern!(
            r"^\s+Running (?:unittests )?(\S+) \((?:.*[/\\])?([\w-]+?)-[0-9a-f]+(?:\.exe)?\)"
        )
        .captures(line)
        {
            self.target = format!("{} {}", &found[2], &found[1]);
        }
        let ends = line == "failures:" || line.starts_with("test result:");
        let opens = pattern!(r"^---- (.+) stdout ----$").captures(line);
        let closed = if ends || opens.is_some() {
            self.block.take()
        } else {
            None
        };
        if let Some(found) = opens {
            self.block = Some((found[1].into(), String::new()));
        } else if let Some((_, text)) = &mut self.block {
            text.push_str(line);
            text.push('\n');
        }
        let (name, state, detail) = if let Some((name, text)) = closed {
            (name, State::Failed, text.trim().to_string())
        } else {
            let found = pattern!(r"^test (.+?)(?: - should panic)? \.\.\. (ok|FAILED|ignored)")
                .captures(line)?;
            let state = match &found[2] {
                "ok" => State::Passed,
                "FAILED" => State::Failed,
                _ => State::Skipped,
            };
            (found[1].to_string(), state, String::new())
        };
        let message = detail
            .split_once("panicked at")
            .and_then(|(_, rest)| rest.split_once('\n'))
            .map(|(_, rest)| {
                let said: Vec<_> = rest
                    .lines()
                    .take_while(|line| !line.starts_with("note:") && !line.starts_with("stack"))
                    .map(str::trim)
                    .collect();
                said.join(", ").chars().take(240).collect()
            })
            .unwrap_or_default();
        let documented = pattern!(r"^(\S+\.rs) - (.*?) ?\(line (\d+)\)").captures(&name);
        Some(Outcome {
            file: documented.as_ref().map(|found| unit.dir.join(&found[1])),
            line: documented
                .as_ref()
                .and_then(|found| found[3].parse::<usize>().ok())
                .map(|line| line.saturating_sub(1)),
            group: self.target.clone(),
            name: documented.as_ref().map_or(name.clone(), |found| {
                format!("example {}", &found[2]).trim().into()
            }),
            state,
            seconds: None,
            message,
            detail,
        })
    }

    fn go(&mut self, unit: &Unit, line: &str) -> (Option<Outcome>, Option<String>) {
        let Some(event) = serde_json::from_str::<Value>(line)
            .ok()
            .filter(|event| event["Action"].is_string())
        else {
            return (None, Some(line.into()));
        };
        let text = |key: &str| event[key].as_str().unwrap_or_default().to_string();
        let key = (text("Package"), text("Test"));
        let output = text("Output");
        if !output.is_empty() {
            let framed = ["=== ", "--- "]
                .iter()
                .any(|mark| output.trim_start().starts_with(mark));
            if !framed {
                self.said.entry(key.clone()).or_default().push_str(&output);
            }
            return (None, Some(output.trim_end().into()));
        }
        let state = match event["Action"].as_str() {
            Some("pass") => State::Passed,
            Some("fail") => State::Failed,
            Some("skip") => State::Skipped,
            _ => return (None, None),
        };
        if key.1.is_empty() {
            return (None, None);
        }
        let detail = self
            .said
            .remove(&key)
            .unwrap_or_default()
            .trim_end()
            .to_string();
        let module = std::fs::read_to_string(unit.dir.join("go.mod")).unwrap_or_default();
        let module = module
            .lines()
            .find_map(|line| line.strip_prefix("module "))
            .unwrap_or_default()
            .trim();
        let folder = key.0.strip_prefix(module).unwrap_or_default();
        let message = pattern!(r"(?m)^\s*\S+\.go:\d+: (.*)$")
            .captures(&detail)
            .map(|found| found[1].to_string());
        let found = Outcome {
            group: shown(
                &unit.dir.join(folder.trim_start_matches('/')),
                Path::new(""),
            ),
            name: key.1,
            state,
            seconds: event["Elapsed"].as_f64(),
            message: message.unwrap_or_else(|| brief(&detail)),
            detail,
            ..Outcome::default()
        };
        (Some(found), None)
    }
}

pub fn fits(unit: &Unit, path: &Path, outcome: &Outcome) -> usize {
    if let Some(file) = &outcome.file {
        return 1000 * (file == path) as usize;
    }
    match unit.runner {
        Runner::Go => {
            1000 * path
                .parent()
                .is_some_and(|dir| shown(dir, Path::new("")) == outcome.group)
                as usize
        }
        Runner::Cargo => {
            let (target, source) = outcome.group.split_once(' ').unwrap_or_default();
            let inside = shown(path, &unit.dir);
            let stem = path.file_stem().unwrap_or_default().to_string_lossy();
            let whole = source.starts_with("tests/") || source.contains("/tests/");
            if whole != (inside.starts_with("tests/") || inside.contains("/tests/")) {
                return 0;
            }
            let package = package_of(path, &unit.dir)
                .unwrap_or_default()
                .replace('-', "_");
            let names: Vec<_> = outcome.name.split("::").collect();
            let parts = inside.trim_end_matches(".rs").split('/');
            1 + 100 * (whole && stem == target) as usize
                + 50 * (package == target) as usize
                + 5 * inside.ends_with(source) as usize * (names.len() < 3) as usize
                + 10 * parts.filter(|part| names.contains(part)).count()
        }
        Runner::Node => 1 + fault(&outcome.detail, path, &unit.dir).is_some() as usize,
        _ => 0,
    }
}

pub fn fault(detail: &str, path: &Path, dir: &Path) -> Option<usize> {
    let name = path.file_name()?.to_string_lossy();
    let inside = shown(path, dir);
    let mut loose = None;
    for found in pattern!(r"([^\s():'`]+(?::[\\/][^\s():'`]+)?):(\d+)").captures_iter(detail) {
        let place = found[1].replace('\\', "/");
        let line = found[2].parse::<usize>().ok()?.checked_sub(1);
        if place.ends_with(&inside) {
            return line;
        }
        if loose.is_none() && place.rsplit('/').next() == Some(&name) {
            loose = line;
        }
    }
    loose
}

pub type Lines = BTreeMap<usize, bool>;

pub fn coverage(unit: &Unit, file: &Path) -> HashMap<PathBuf, Lines> {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let mut out: HashMap<PathBuf, Lines> = HashMap::new();
    let mut hit = |path: &str, line: usize, count: bool| {
        if line > 0 {
            *out.entry(unit.dir.join(path))
                .or_default()
                .entry(line - 1)
                .or_default() |= count;
        }
    };
    match unit.runner {
        Runner::Go => {
            let module = std::fs::read_to_string(unit.dir.join("go.mod")).unwrap_or_default();
            let module = module
                .lines()
                .find_map(|line| line.strip_prefix("module "))
                .unwrap_or_default()
                .trim();
            for found in
                pattern!(r"(?m)^(.+):(\d+)\.\d+,(\d+)\.(\d+) \d+ (\d+)$").captures_iter(&text)
            {
                let number = |ix: usize| found[ix].parse::<usize>().unwrap_or(0);
                let path = found[1].strip_prefix(module).unwrap_or(&found[1]);
                let end = number(3) - (number(4) <= 2 && number(3) > number(2)) as usize;
                for line in number(2)..=end {
                    hit(path.trim_start_matches('/'), line, number(5) > 0);
                }
            }
        }
        Runner::Pest | Runner::PhpUnit => {
            let document = roxmltree::Document::parse(&text);
            let files = document.iter().flat_map(|document| {
                document
                    .descendants()
                    .filter(|node| node.has_tag_name("file"))
            });
            for file in files {
                let path = file.attribute("name").unwrap_or_default();
                for line in file.children().filter(|node| node.has_tag_name("line")) {
                    let number = |name| line.attribute(name).and_then(|text| text.parse().ok());
                    if line.attribute("type") == Some("stmt") {
                        hit(path, number("num").unwrap_or(0), number("count") != Some(0));
                    }
                }
            }
        }
        _ => {
            let mut path = "";
            for line in text.lines() {
                if let Some(source) = line.strip_prefix("SF:") {
                    path = source;
                } else if let Some((line, rest)) = line
                    .strip_prefix("DA:")
                    .and_then(|data| data.split_once(','))
                {
                    let count = rest.split(',').next().unwrap_or("0");
                    hit(path, line.parse().unwrap_or(0), count != "0");
                }
            }
        }
    }
    out.retain(|path, _| !may_hold_tests(path) || path.extension().is_some_and(|end| end == "rs"));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(path: &str, text: &str) -> Vec<(String, String, usize)> {
        read(Path::new(path), text)
            .into_iter()
            .map(|test| (test.group, test.name, test.line))
            .collect()
    }

    fn one(group: &str, name: &str, line: usize) -> (String, String, usize) {
        (group.into(), name.into(), line)
    }

    fn unit(runner: Runner) -> Unit {
        Unit {
            runner,
            dir: "/work".into(),
        }
    }

    #[test]
    fn finds_what_a_change_touches() {
        let uses = |test: &str, text: &str, changed: &str| {
            super::uses(Path::new(test), text, Path::new(changed))
        };
        assert!(uses("a/test_shop.py", "", "a/shop.py"));
        assert!(uses("t/ShopTest.php", "", "src/Shop.php"));
        assert!(uses(
            "t/cart.spec.ts",
            "import { a } from '../src/shop'",
            "src/shop.ts"
        ));
        assert!(uses(
            "t/cart.test.ts",
            "import { a } from '../shop'",
            "shop/index.ts"
        ));
        assert!(uses("p/b_test.go", "", "p/a.go") && !uses("q/b_test.go", "", "p/a.go"));
        assert!(uses("tests/all.rs", "use app::shop::Cart;", "src/shop.rs"));
        assert!(!uses("t/cart.test.ts", "const shop = 1", "src/shop.ts"));
    }

    #[test]
    fn finds_tests_in_code() {
        assert_eq!(
            names(
                "a.rs",
                "#[test]\nfn a() {}\n#[tokio::test]\n#[ignore]\nasync fn b() {}\nfn c() {}"
            ),
            [one("", "a", 1), one("", "b", 4)]
        );
        assert_eq!(
            names(
                "a_test.go",
                "func TestA(t *testing.T) {\n}\nfunc help(t *testing.T) {}"
            ),
            [one("", "TestA", 0)]
        );
        assert_eq!(
            names(
                "test_a.py",
                "class TestB:\n    def test_c(self):\n        pass\n\ndef test_d():\n    pass"
            ),
            [one("TestB", "test_c", 1), one("", "test_d", 4)]
        );
        assert_eq!(
            names(
                "a.test.ts",
                "describe('x', () => {\n  it(\"it's\", () => {})\n  describe('y', () => {\n    test.skip(`z`, () => {})\n  })\n})\ntest.each([1, 2])('n %i', () => {})"
            ),
            [one("x", "it's", 1), one("x y", "z", 3), one("", "n %i", 6)]
        );
        assert_eq!(
            names(
                "tests/ATest.php",
                "    #[Test]\n    public function adds(): void\n    public function testB()\n    private function help()\nit('works', function () {});"
            ),
            [
                one("", "adds", 1),
                one("", "testB", 2),
                one("", "it works", 4)
            ]
        );
        assert_eq!(
            wide("adds %i to $a.b and ${c} (d)"),
            r"adds .* to .* and .* \(d\)"
        );
        assert!(names("a.py", "def test_a(): pass").is_empty());
    }

    #[test]
    fn listens_to_cargo_and_go() {
        let text = "     Running unittests src/lib.rs (target/debug/deps/shop-16b7cd3721f97fec)\n\ntest tests::adds ... ok\ntest tests::fails ... FAILED\ntest tests::later ... ignored\n\nfailures:\n\n---- tests::fails stdout ----\n\nthread 'tests::fails' (1) panicked at src/lib.rs:19:9:\nassertion `left == right` failed\n  left: 3\n right: 4\nnote: run with x\n\n\nfailures:\n    tests::fails\ntest src/lib.rs - total (line 3) ... ok";
        let (mut listener, unit) = (Listener::default(), unit(Runner::Cargo));
        let all: Vec<_> = text
            .lines()
            .filter_map(|line| listener.hear(&unit, line).0)
            .collect();
        let states: Vec<_> = all.iter().map(|one| one.state).collect();
        assert_eq!(
            states,
            [
                State::Passed,
                State::Failed,
                State::Skipped,
                State::Failed,
                State::Passed
            ]
        );
        assert_eq!(
            all[3].message,
            "assertion `left == right` failed, left: 3, right: 4"
        );
        assert_eq!(all[0].group, "shop src/lib.rs");
        assert_eq!(
            fault(&all[3].detail, Path::new("/work/src/lib.rs"), &unit.dir),
            Some(18)
        );
        assert_eq!(
            (all[4].file.as_deref(), all[4].line),
            (Some(Path::new("/work/src/lib.rs")), Some(2))
        );

        let (mut listener, unit) = (Listener::default(), self::unit(Runner::Go));
        let lines = [
            r#"{"Action":"output","Package":"p","Test":"TestA/b","Output":"    a_test.go:14: got 3\n"}"#,
            r#"{"Action":"output","Package":"p","Test":"TestA/b","Output":"--- FAIL: TestA/b\n"}"#,
            r#"{"Action":"fail","Package":"p","Test":"TestA/b","Elapsed":0.5}"#,
        ];
        let found = lines
            .iter()
            .find_map(|line| listener.hear(&unit, line).0)
            .unwrap();
        assert_eq!(
            (found.name.as_str(), found.message.as_str(), found.seconds),
            ("TestA/b", "got 3", Some(0.5))
        );
    }

    #[test]
    fn reads_reports() {
        let text = r#"<testsuites><testcase classname="tests.test_a.TestB" name="test_c[1]" file="tests/test_a.py" line="9" time="0.5"><failure message="assert 3 == 4">E x&#10;tests/test_a.py:11: AssertionError</failure></testcase><testcase classname="tests.test_a" name="test_d" file="tests/test_a.py" line="1"><skipped/></testcase></testsuites>"#;
        let all = from_junit(text, &unit(Runner::Pytest));
        assert_eq!(
            (all[0].group.as_str(), all[0].name.as_str(), all[0].line),
            ("TestB", "test_c[1]", Some(9))
        );
        assert_eq!(all[0].message, "assert 3 == 4");
        assert_eq!(
            fault(
                &all[0].detail,
                Path::new("/work/tests/test_a.py"),
                Path::new("/work")
            ),
            Some(10)
        );
        assert_eq!(all[1].state, State::Skipped);
        let value = json!({ "testResults": [{ "name": "/work/a.test.ts", "assertionResults": [
            { "ancestorTitles": ["x"], "title": "y", "status": "failed", "duration": 7.5, "failureMessages": ["\u{1b}[2mError: no\u{1b}[22m\n\nExpected: 3\nReceived: 2\n    at /work/a.test.ts:10:25"] }
        ] }] });
        let all = from_jest(&value);
        assert_eq!(all[0].message, "Error: no, Expected: 3, Received: 2");
        assert_eq!(
            fault(
                &all[0].detail,
                Path::new("/work/a.test.ts"),
                Path::new("/work")
            ),
            Some(9)
        );
        assert_eq!(
            fault(
                "at C:\\work\\a.test.ts:4:1",
                Path::new("C:\\work/a.test.ts"),
                Path::new("C:\\work")
            ),
            Some(3)
        );
    }
}
