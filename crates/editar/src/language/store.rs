use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
    sync::OnceLock,
};

use gpui::{FocusHandle, Focusable, Subscription, UniformListScrollHandle, uniform_list};
use regex::Regex;
use serde_json::{Value, json};
use ui::{CountBadge, EmptyState, prelude::*};

use crate::{
    editor::syntax::Lang,
    git, guard,
    language::lsp::{Lsp, SERVERS, on_path},
    settings,
    workspace::act,
};

const REGISTRY: &str =
    "https://github.com/mason-org/mason-registry/releases/latest/download/registry.json.zip";
const CONFIGS: &str = "https://raw.githubusercontent.com/neovim/nvim-lspconfig/master/lsp";

const BIN: &str = if cfg!(windows) { "Scripts" } else { "bin" };
const CHECKED: &str = ".checked";
const STARS: &str = "https://ungh.cc/stars";
const VERIFIED: &str = "actions adacore angular ansible apple arduino astral-sh awslabs azure biomejs bmewburn bufbuild circleci-public clangd clojure-lsp cucumber cue-lang dagger denoland docker dotnet dprint eclipse elixir-lang ember-tooling ethereum facebook forcedotcom fsharp github golang google grafana graphql gruntwork-io hashicorp haskell huggingface hyprland-community influxdata kcl-lang kotlin laravel luals marko-js mathworks mdx-js microsoft neo4j nextflow-io nim-lang nokia nomicfoundation nrwl ocaml omnisharp opentofu oxc-project posit-dev powershell prisma puppetlabs redhat-developer remarkjs rescript-lang roc-lang rubocop rust-lang shader-slang shopify slint-ui snyk sorbet spring-projects starkware-libs stoplightio stylelint styrainc supabase-community sveltejs symfony tailwindlabs terraform-linters theqtcompanyrnd tilt-dev typed-ember vala-lang vespa-engine vimeo vlang vuejs whatsapp withastro yoctoproject zigtools";
const REPOS: [(&str, &str); 22] = [
    ("angular-language-server", "angular/angular"),
    ("basedpyright", "DetachHead/basedpyright"),
    ("biome", "biomejs/biome"),
    (
        "copilot-language-server",
        "github/copilot-language-server-release",
    ),
    ("glint", "typed-ember/glint"),
    ("gopls", "golang/tools"),
    ("graphql-language-service-cli", "graphql/graphiql"),
    ("haskell-language-server", "haskell/haskell-language-server"),
    ("intelephense", "bmewburn/vscode-intelephense"),
    ("psalm", "vimeo/psalm"),
    ("pyrefly", "facebook/pyrefly"),
    ("pyre", "facebook/pyre-check"),
    ("quick-lint-js", "quick-lint/quick-lint-js"),
    ("robotcode", "robotcodedev/robotcode"),
    ("rubocop", "rubocop/rubocop"),
    ("shopify-cli", "Shopify/cli"),
    ("solargraph", "castwide/solargraph"),
    ("sorbet", "sorbet/sorbet"),
    ("stree", "ruby-syntax-tree/syntax_tree"),
    ("tsc", "microsoft/TypeScript"),
    ("zuban", "zubanls/zuban"),
    ("esbonio", "swyddfa/esbonio"),
];

pub fn download(url: &str, to: &Path) -> Result<(), String> {
    if on_path("curl").is_none() && on_path("wget").is_some() {
        return check(
            guard::command("wget")
                .args(["--quiet", "--tries=3", "--timeout=60", "-O"])
                .arg(to)
                .arg("--")
                .arg(url)
                .output(),
            "wget",
        );
    }
    let output = guard::command("curl")
        .args([
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--retry",
            "3",
            "--max-time",
            "600",
            "--output",
        ])
        .arg(to)
        .arg("--")
        .arg(url)
        .output();
    check(output, "curl")
}

fn check(output: std::io::Result<std::process::Output>, name: &str) -> Result<(), String> {
    let output = output.map_err(|error| format!("{name}: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let errors = String::from_utf8_lossy(&output.stderr);
    let text = errors
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("it stopped without a message");
    Err(format!("{name}: {text}"))
}

pub fn unpack(archive: &Path, to: &Path) -> Result<(), String> {
    let name = archive
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    let ends = |list: &[&str]| list.iter().any(|end| name.ends_with(end));
    if ends(&[".zip", ".vsix"]) && !cfg!(windows) {
        check(
            crate::os::command("unzip")
                .arg("-oq")
                .arg(archive)
                .arg("-d")
                .arg(to)
                .output(),
            "unzip",
        )
    } else if cfg!(windows) && ends(&[".zip", ".vsix"])
        || ends(&[".tar.gz", ".tgz", ".tar.xz", ".tar.bz2", ".tar.zst", ".tar"])
    {
        check(
            crate::os::command("tar")
                .arg("-xf")
                .arg(archive)
                .arg("-C")
                .arg(to)
                .output(),
            "tar",
        )
    } else if ends(&[".gz"]) {
        check(
            crate::os::command("gzip")
                .args(["-d", "-f"])
                .arg(archive)
                .output(),
            "gzip",
        )
    } else {
        Ok(())
    }
}

#[derive(Clone, Debug)]
struct Package {
    name: String,
    about: String,
    homepage: String,
    languages: Vec<String>,
    version: String,
    repo: Option<String>,
    raw: Rc<Value>,
}

impl Package {
    fn publisher(&self) -> Option<&str> {
        self.repo.as_ref()?.split('/').next()
    }

    fn is_verified(&self) -> bool {
        self.publisher().is_some_and(|owner| {
            VERIFIED
                .split(' ')
                .any(|known| known.eq_ignore_ascii_case(owner))
        })
    }
}

fn repo_of(item: &Value) -> Option<String> {
    let name = item["name"].as_str()?;
    if let Some((_, repo)) = REPOS.iter().find(|(known, _)| *known == name) {
        return Some(repo.to_string());
    }
    let id = item["source"]["id"].as_str()?;
    let path = match id.strip_prefix("pkg:github/") {
        Some(rest) => rest.split('@').next()?,
        None => item["homepage"].as_str()?.split("://github.com/").nth(1)?,
    };
    let mut parts = path.split(['/', '#', '?']);
    let (owner, repo) = (parts.next()?, parts.next()?.trim_end_matches(".git"));
    (!owner.is_empty() && !repo.is_empty()).then(|| format!("{owner}/{repo}"))
}

pub fn load_stars(repos: &[String], fresh: bool) -> HashMap<String, u64> {
    let file = settings::cache_dir().join("stars.json");
    let recent = std::fs::metadata(&file)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.elapsed().ok())
        .is_some_and(|age| age.as_secs() < 86_400);
    let kept: Value = std::fs::read_to_string(&file)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    let read = |value: &Value| {
        value
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(repo, stars)| Some((repo.to_lowercase(), stars.as_u64()?)))
            .collect::<HashMap<_, _>>()
    };
    let mut out = read(&kept);
    let wanted: Vec<_> = repos
        .iter()
        .filter(|repo| !recent || fresh || !out.contains_key(&repo.to_lowercase()))
        .cloned()
        .collect();
    if wanted.is_empty() {
        return out;
    }
    let part = settings::cache_dir().join(format!("stars-{}.json", std::process::id()));
    let mut chunks: Vec<_> = wanted.chunks(60).collect();
    while let Some(chunk) = chunks.pop() {
        match download(&format!("{STARS}/{}", chunk.join("+")), &part) {
            Err(error) if error.contains("404") && chunk.len() > 1 => {
                let (left, right) = chunk.split_at(chunk.len() / 2);
                chunks.extend([left, right]);
                continue;
            }
            Err(error) if !error.contains("404") => break,
            _ => {}
        }
        for repo in chunk {
            out.entry(repo.to_lowercase()).or_insert(0);
        }
        let found: Value = std::fs::read_to_string(&part)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        out.extend(read(&found["stars"]));
        let _ = std::fs::remove_file(&part);
    }
    if !out.is_empty() {
        let _ = settings::write_json(&file, &json!(out));
    }
    out
}

pub fn short_count(count: u64) -> String {
    if count < 1000 {
        count.to_string()
    } else if count >= 1_000_000 {
        format!("{:.1}M", count as f64 / 1_000_000.).replace(".0M", "M")
    } else {
        format!("{:.1}k", count as f64 / 1000.).replace(".0k", "k")
    }
}

fn digests(package: &str, version: &str) -> HashMap<String, String> {
    let file = settings::cache_dir().join(format!(
        "release-{}-{}.json",
        std::process::id(),
        package.replace('/', "-")
    ));
    let _ = std::fs::create_dir_all(settings::cache_dir());
    let found: Value = download(
        &format!("https://api.github.com/repos/{package}/releases/tags/{version}"),
        &file,
    )
    .ok()
    .and_then(|_| serde_json::from_str(&std::fs::read_to_string(&file).ok()?).ok())
    .unwrap_or_default();
    let _ = std::fs::remove_file(&file);
    let assets = found["assets"].as_array().into_iter().flatten();
    assets
        .filter_map(|asset| {
            Some((
                asset["name"].as_str()?.to_string(),
                asset["digest"]
                    .as_str()?
                    .strip_prefix("sha256:")?
                    .to_string(),
            ))
        })
        .collect()
}

fn split_source(id: &str) -> Option<(String, String, String)> {
    let rest = id.strip_prefix("pkg:")?;
    let (kind, rest) = rest.split_once('/')?;
    let at = rest.rfind('@')?;
    let decode = |text: &str| text.replace("%40", "@").replace("%2F", "/");
    Some((
        kind.into(),
        decode(&rest[..at]),
        decode(rest[at + 1..].split(['?', '#']).next()?),
    ))
}

fn packages(registry: &Value) -> Vec<Package> {
    let mut out: Vec<Package> = registry
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| {
            item["deprecation"].is_null()
                && item["categories"]
                    .as_array()
                    .is_some_and(|all| all.iter().any(|one| one == "LSP"))
        })
        .filter_map(|item| {
            let (kind, name, version) = split_source(item["source"]["id"].as_str()?)?;
            let (_, target) = best_program(item, None)?;
            let ready = match kind.as_str() {
                "npm" | "pypi" | "golang" | "cargo" | "composer" => true,
                "github" | "generic" | "openvsx" => {
                    plan(&item["source"], &kind, &name, &version, &target).is_ok()
                }
                _ => false,
            };
            if !ready {
                return None;
            }
            let text = |key: &str| {
                item[key]
                    .as_str()
                    .unwrap_or_default()
                    .replace('\n', " ")
                    .trim()
                    .to_string()
            };
            Some(Package {
                name: text("name"),
                about: text("description"),
                homepage: text("homepage"),
                languages: item["languages"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|one| one.as_str().map(str::to_string))
                    .collect(),
                version,
                repo: repo_of(item),
                raw: Rc::new(item.clone()),
            })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn targets() -> Vec<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => vec!["linux_x64_gnu", "linux_x64", "linux", "unix"],
        ("linux", "aarch64") => vec!["linux_arm64_gnu", "linux_arm64", "linux", "unix"],
        ("macos", "aarch64") => vec!["darwin_arm64", "darwin", "unix"],
        ("macos", _) => vec!["darwin_x64", "darwin", "unix"],
        (_, "aarch64") => vec!["win_arm64", "win"],
        _ => vec!["win_x64", "win"],
    }
}

fn pick_asset(assets: &Value) -> Option<Value> {
    let Some(list) = assets.as_array() else {
        return assets.is_object().then(|| assets.clone());
    };
    targets().into_iter().find_map(|wanted| {
        list.iter()
            .find(|asset| match &asset["target"] {
                Value::String(target) => target == wanted,
                Value::Array(all) => all.iter().any(|target| target == wanted),
                _ => false,
            })
            .cloned()
    })
}

fn expand(text: &str, version: &str, asset: &Value) -> Option<String> {
    static SLOT: OnceLock<Regex> = OnceLock::new();
    let slot = SLOT.get_or_init(|| Regex::new(r"\{\{\s*([^}]+?)\s*\}\}").expect("valid pattern"));
    let mut failed = false;
    let out = slot.replace_all(text, |found: &regex::Captures| {
        let body = &found[1];
        let bare = body.trim_start_matches("version").trim();
        if body == "version" {
            return version.to_string();
        }
        if body.starts_with("version") && bare.starts_with('|') && bare.contains("strip_prefix") {
            let prefix = bare.split(['"', '\'']).nth(1).unwrap_or_default();
            return version.strip_prefix(prefix).unwrap_or(version).to_string();
        }
        let path = body
            .strip_prefix("source.asset.")
            .or(body.strip_prefix("source.download."));
        let value = path.map(|path| path.split('.').fold(asset, |value, key| &value[key]));
        value
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| {
                failed = true;
                String::new()
            })
    });
    if failed || out == text || !out.contains("{{") {
        return (!failed).then(|| out.into_owned());
    }
    expand(&out, version, asset)
}

type Fetch = (String, String, String);

fn plan(
    source: &Value,
    kind: &str,
    package: &str,
    version: &str,
    target: &str,
) -> Result<(Vec<Fetch>, String), String> {
    let key = if kind == "github" {
        "asset"
    } else {
        "download"
    };
    if source[key].is_null() {
        return Err("It has to be built by hand, which EditAR does not do".into());
    }
    let mut chosen = pick_asset(&source[key]).ok_or("There is no build for this system")?;
    let unread = "Its file name could not be read";
    let files: Vec<(String, Option<String>)> = match (&chosen["file"], &chosen["files"]) {
        (_, Value::Object(files)) => files
            .iter()
            .map(|(name, url)| Some((expand(url.as_str()?, version, &chosen)?, Some(name.clone()))))
            .collect::<Option<_>>()
            .ok_or(unread)?,
        (Value::Array(files), _) => files
            .iter()
            .map(|file| Some((expand(file.as_str()?, version, &chosen)?, None)))
            .collect::<Option<_>>()
            .ok_or(unread)?,
        (Value::String(file), _) => vec![(expand(file, version, &chosen).ok_or(unread)?, None)],
        _ => return Err("It has to be built by hand, which EditAR does not do".into()),
    };
    let mut out: Vec<Fetch> = Vec::new();
    for (file, name) in files {
        let (file, place) = match file
            .rsplit_once(':')
            .filter(|(_, rest)| !rest.starts_with("//"))
        {
            Some((file, place)) => (file.to_string(), place.to_string()),
            None => (file, String::new()),
        };
        let url = match kind {
            "github" => format!("https://github.com/{package}/releases/download/{version}/{file}"),
            "openvsx" => format!("https://open-vsx.org/api/{package}/{version}/file/{file}"),
            _ => file.clone(),
        };
        let own = file.rsplit('/').next().unwrap_or("download").to_string();
        let (folder, saved) = match place.strip_suffix('/') {
            Some(folder) => (folder.to_string(), own),
            None if !place.is_empty() => (String::new(), place),
            None => (String::new(), name.unwrap_or(own)),
        };
        out.push((url, folder, saved));
    }
    if let [(_, _, saved)] = out.as_slice()
        && chosen["file"].is_string()
    {
        chosen["file"] = json!(saved.trim_end_matches(".gz"));
    }
    let program = expand(target, version, &chosen).ok_or("Its program could not be found")?;
    Ok((out, program))
}

fn best_program(raw: &Value, wanted: Option<&str>) -> Option<(String, String)> {
    let bins: Vec<(String, String)> = raw["bin"]
        .as_object()?
        .iter()
        .filter_map(|(name, value)| Some((name.clone(), value.as_str()?.to_string())))
        .collect();
    let named = |name: &str| {
        ["language-server", "langserver", "lsp", "-ls"]
            .iter()
            .any(|word| name.contains(word))
    };
    let exact = bins.iter().find(|(name, _)| Some(name.as_str()) == wanted);
    exact
        .or_else(|| bins.iter().find(|(name, _)| named(name)))
        .or(bins.first())
        .cloned()
}

fn root() -> PathBuf {
    settings::data_dir().join("mason")
}

fn lua_strings(text: &str, key: &str) -> Vec<String> {
    let Some(found) = Regex::new(&format!(r"(?ms)^ {{2}}{key}\s*=\s*\{{(.*?)\}}"))
        .ok()
        .and_then(|pattern| pattern.captures(text))
    else {
        return Vec::new();
    };
    Regex::new(r#"['"]([^'"]+)['"]"#)
        .map(|quoted| {
            quoted
                .captures_iter(&found[1])
                .map(|one| one[1].to_string())
                .collect()
        })
        .unwrap_or_default()
}

fn start_command(config: &str) -> Vec<String> {
    let listed = lua_strings(config, "cmd");
    if !listed.is_empty() {
        return listed;
    }
    let quoted = |text: &str| {
        Regex::new(r#"['"]([^'"]+)['"]"#)
            .map(|quoted| {
                quoted
                    .captures_iter(text)
                    .map(|one| one[1].to_string())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };
    let first = |pattern: &str| {
        Regex::new(pattern)
            .ok()
            .and_then(|pattern| pattern.captures(config))
            .map(|found| found[1].to_string())
            .unwrap_or_default()
    };
    let named = first(r"(?m)^\s+local cmd\s*=\s*(.*)$");
    let mut command: Vec<String> = if named.starts_with('{') {
        quoted(&named)
    } else {
        quoted(&named).into_iter().rev().take(1).collect()
    };
    let rest = first(r"(?s)start\(\s*\{(.*?)\}");
    command.extend(quoted(&rest));
    command
}

fn language_for(filetype: &str) -> Option<&'static str> {
    let wanted = match filetype {
        "sh" | "bash" | "zsh" => "shellscript",
        "cs" => "csharp",
        "make" => "makefile",
        "tex" | "plaintex" | "bib" => "latex",
        "terraform-vars" | "hcl" => "terraform",
        "javascript.jsx" => "javascriptreact",
        "typescript.tsx" => "typescriptreact",
        "objc" | "objcpp" => "objective-c",
        "ps1" => "powershell",
        "vim" => "viml",
        "scheme" | "racket" | "elisp" => "lisp",
        "systemverilog" => "verilog",
        "cuda" => "cpp",
        "gdscript3" => "gdscript",
        "confini" | "dosini" => "ini",
        "jinja" | "htmldjango" => "twig",
        "eruby" => "erb",
        "jsonc" | "json5" => "json",
        "eelixir" | "heex" => "elixir",
        "gomod" | "gowork" | "gotmpl" => "go",
        "text" | "gitcommit" => "plaintext",
        other => other,
    };
    Lang::all()
        .find(|lang| lang.id == wanted)
        .map(|lang| lang.id)
}

pub fn make_runnable(binary: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(binary)
            .map_err(|error| format!("{}: {error}", binary.display()))?
            .permissions()
            .mode();
        std::fs::set_permissions(binary, std::fs::Permissions::from_mode(mode | 0o755))
            .map_err(|error| error.to_string())?;
    }
    #[cfg(windows)]
    let _ = binary;
    Ok(())
}

fn install(raw: &Value) -> Result<Value, String> {
    let name = raw["name"].as_str().unwrap_or_default();
    if name.is_empty() || name.contains(['/', '\\']) || name.starts_with('.') {
        return Err("The registry entry has no valid name".into());
    }
    let source = &raw["source"];
    let (kind, package, version) = split_source(source["id"].as_str().unwrap_or_default())
        .ok_or("The registry entry has no source")?;
    let place = root().join(name);
    let staging = root().join(format!(".{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|error| error.to_string())?;
    let mut config = String::new();
    if let Some(name) = raw["neovim"]["lspconfig"].as_str() {
        let file = staging.join("lspconfig.lua");
        if download(&format!("{CONFIGS}/{name}.lua"), &file).is_ok() {
            config = std::fs::read_to_string(&file).unwrap_or_default();
        }
        let _ = std::fs::remove_file(&file);
    }
    let mut start = start_command(&config);
    let known = raw["bin"]
        .as_object()
        .is_some_and(|bins| start.first().is_some_and(|name| bins.contains_key(name)));
    if !known {
        start.clear();
    }
    let outcome = fill(
        raw,
        start.first().map(String::as_str),
        (&kind, &package, &version),
        &staging,
        &place,
    );
    let (program, args) = match outcome {
        Ok(found) => found,
        Err(error) => {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(error);
        }
    };
    let staged_check = staging.join(CHECKED).is_file();
    let _ = std::fs::remove_dir_all(&place);
    std::fs::rename(&staging, &place).map_err(|error| error.to_string())?;
    let mut command = vec![program];
    command.extend(args);
    command.extend(start.into_iter().skip(1));
    let mut languages: Vec<String> = lua_strings(&config, "filetypes")
        .iter()
        .filter_map(|filetype| language_for(filetype))
        .map(str::to_string)
        .collect();
    if languages.is_empty() {
        let names = raw["languages"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str);
        languages = names
            .filter_map(|name| {
                Lang::all().find(|lang| {
                    lang.name.eq_ignore_ascii_case(name) || lang.id.eq_ignore_ascii_case(name)
                })
            })
            .map(|lang| lang.id.to_string())
            .collect();
    }
    languages.sort();
    languages.dedup();
    let receipt = json!({ "name": name, "version": version, "command": command, "languages": languages, "checked": staged_check });
    settings::write_json(&place.join("editar.json"), &receipt)
        .map_err(|error| error.to_string())?;
    Ok(receipt)
}

fn fill(
    raw: &Value,
    wanted: Option<&str>,
    (kind, package, version): (&str, &str, &str),
    staging: &Path,
    place: &Path,
) -> Result<(String, Vec<String>), String> {
    let source = &raw["source"];
    let extra: Vec<String> = source["extra_packages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|one| one.as_str().map(str::to_string))
        .collect();
    let (binary, mut target) = best_program(raw, wanted).ok_or("It has no program to run")?;
    if let ("{{source.bin}}", Some(own)) = (target.as_str(), source["bin"].as_str()) {
        target = own.into();
    }
    let here = |path: &str| place.join(path).to_string_lossy().into_owned();
    match kind {
        "npm" => {
            let all: Vec<String> = std::iter::once(format!("{package}@{version}"))
                .chain(extra)
                .collect();
            crate::language::packages::add(staging, &all, false)?;
            Ok((
                here(&format!(
                    "node_modules/.bin/{}",
                    target
                        .split_once(':')
                        .map_or(binary.as_str(), |(_, name)| name)
                )),
                Vec::new(),
            ))
        }
        "pypi" => {
            let python = if cfg!(windows) {
                on_path("python")
            } else {
                on_path("python3").or(on_path("python"))
            };
            let python = python.ok_or("Python is needed to install it")?;
            check(
                guard::command(python)
                    .args(["-m", "venv", "--copies"])
                    .arg(place)
                    .output(),
                "python",
            )?;
            let extras = source["id"]
                .as_str()
                .and_then(|id| id.split("extra=").nth(1))
                .map(|extra| format!("[{extra}]"))
                .unwrap_or_default();
            let all = std::iter::once(format!("{package}{extras}=={version}")).chain(extra);
            check(
                guard::command(place.join(BIN).join("pip"))
                    .args(["install", "--quiet", "--disable-pip-version-check"])
                    .args(all)
                    .output(),
                "pip",
            )?;
            let program = format!(
                "{BIN}/{}",
                target
                    .split_once(':')
                    .map_or(binary.as_str(), |(_, name)| name)
            );
            let _ = std::fs::remove_dir_all(staging);
            std::fs::rename(place, staging).map_err(|error| error.to_string())?;
            Ok((here(&program), Vec::new()))
        }
        "composer" => {
            on_path("composer").ok_or("Composer is needed to install it")?;
            check(
                guard::command("composer")
                    .args(["require", "--quiet", "--no-interaction", "--working-dir"])
                    .arg(staging)
                    .arg(format!("{package}:{version}"))
                    .output(),
                "composer",
            )?;
            let name = target
                .split_once(':')
                .map_or(binary.as_str(), |(_, name)| name);
            let file = format!("vendor/bin/{}", name.rsplit('/').next().unwrap_or(name));
            if crate::os::runnable(staging.join(&file)).is_none() {
                return Err(format!("{file} was not in the download"));
            }
            Ok((here(&file), Vec::new()))
        }
        "golang" => {
            on_path("go").ok_or("Go is needed to install it")?;
            let sub = source["id"]
                .as_str()
                .and_then(|id| id.split('#').nth(1))
                .map(|path| format!("/{path}"))
                .unwrap_or_default();
            check(
                guard::command("go")
                    .args(["install", &format!("{package}{sub}@{version}")])
                    .env("GOBIN", staging)
                    .output(),
                "go",
            )?;
            Ok((
                here(
                    target
                        .split_once(':')
                        .map_or(binary.as_str(), |(_, name)| name),
                ),
                Vec::new(),
            ))
        }
        "cargo" => {
            on_path("cargo").ok_or("Rust is needed to install it")?;
            let mut command = guard::command("cargo");
            command
                .args(["install", "--locked", "--quiet", "--root"])
                .arg(staging);
            match source["id"]
                .as_str()
                .and_then(|id| id.split("repository_url=").nth(1))
            {
                Some(url) => {
                    let url = url.split(['&', '#']).next().unwrap_or_default();
                    let flag = if source["id"]
                        .as_str()
                        .is_some_and(|id| id.contains("rev=true"))
                    {
                        "--rev"
                    } else {
                        "--tag"
                    };
                    command.args(["--git", url, flag, version, package]);
                }
                None => {
                    command.args([package, "--version", version]);
                }
            }
            if let Some(features) = source["id"]
                .as_str()
                .and_then(|id| id.split("features=").nth(1))
            {
                command.args([
                    "--features",
                    features.split(['&', '#']).next().unwrap_or_default(),
                ]);
            }
            check(command.output(), "cargo")?;
            Ok((
                here(&format!(
                    "bin/{}",
                    target
                        .split_once(':')
                        .map_or(binary.as_str(), |(_, name)| name)
                )),
                Vec::new(),
            ))
        }
        "github" | "generic" | "openvsx" => {
            let (files, shown) = plan(source, kind, package, version, &target)?;
            let known = if kind == "github" {
                digests(package, version)
            } else {
                HashMap::new()
            };
            let mut checked = !files.is_empty();
            for (url, folder, name) in files {
                let into = staging.join(folder);
                std::fs::create_dir_all(&into).map_err(|error| error.to_string())?;
                let saved = into.join(&name);
                std::fs::create_dir_all(saved.parent().unwrap_or(&into))
                    .map_err(|error| error.to_string())?;
                download(&url, &saved)?;
                match known.get(url.rsplit('/').next().unwrap_or_default()) {
                    Some(wanted)
                        if crate::viewer::toolbox::file_sha256(&saved)
                            .map_err(|error| error.to_string())?
                            != *wanted =>
                    {
                        return Err("The download does not match the one published on GitHub, so it was discarded".into());
                    }
                    Some(_) => {}
                    None => checked = false,
                }
                unpack(&saved, &into)?;
                if [".zip", ".tar.gz", ".tgz", ".tar.xz", ".vsix"]
                    .iter()
                    .any(|end| name.ends_with(end))
                {
                    let _ = std::fs::remove_file(&saved);
                }
            }
            if checked {
                let _ = std::fs::write(staging.join(CHECKED), "");
            }
            let (runner, path) = match shown.split_once(':') {
                Some((runner, path)) if runner != "exec" => {
                    (Some(runner.to_string()), path.to_string())
                }
                Some((_, path)) => (None, path.to_string()),
                None => (None, shown),
            };
            if !staging.join(&path).is_file() {
                return Err(format!("{path} was not in the download"));
            }
            match runner.as_deref() {
                None => {
                    make_runnable(&staging.join(&path))?;
                    Ok((here(&path), Vec::new()))
                }
                Some("java-jar") => Ok(("java".into(), vec!["-jar".into(), here(&path)])),
                Some(tool @ ("node" | "python" | "php" | "ruby" | "dotnet")) => Ok((
                    if tool == "python" {
                        "python3".into()
                    } else {
                        tool.into()
                    },
                    vec![here(&path)],
                )),
                Some(other) => Err(format!("{other} packages are not supported yet")),
            }
        }
        other => Err(format!("{other} packages are not supported yet")),
    }
}

fn receipts() -> Vec<Value> {
    std::fs::read_dir(root())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|entry| {
            serde_json::from_str(&std::fs::read_to_string(entry.path().join("editar.json")).ok()?)
                .ok()
        })
        .collect()
}

pub fn command_of(name: &str) -> Option<Vec<String>> {
    let receipt: Value =
        serde_json::from_str(&std::fs::read_to_string(root().join(name).join("editar.json")).ok()?)
            .ok()?;
    crate::language::lsp::strings(&receipt["command"])
}

pub fn install_named(name: &str) -> Result<(), String> {
    let registry = load_registry(false)?;
    let found = registry
        .as_array()
        .into_iter()
        .flatten()
        .find(|item| item["name"] == name);
    install(found.ok_or("It is not in the registry")?).map(drop)
}

pub fn extras() -> Vec<(String, Vec<String>)> {
    let mut out: Vec<_> = receipts()
        .into_iter()
        .map(|receipt| {
            (
                receipt["name"].as_str().unwrap_or_default().to_string(),
                crate::language::lsp::strings(&receipt["languages"]).unwrap_or_default(),
            )
        })
        .filter(|(name, _)| {
            crate::language::tools::named(name).is_none()
                && !crate::debug::is_adapter(name)
                && SERVERS.iter().all(|def| def.registry != name)
        })
        .collect();
    out.sort();
    out
}

pub fn schema_of(name: &str) -> Option<String> {
    let registry = load_registry(false).ok()?;
    let package = registry
        .as_array()?
        .iter()
        .find(|package| package["name"] == name)?;
    let url = package["schemas"]["lsp"]
        .as_str()?
        .trim_start_matches("vscode:");
    let version = package["source"]["id"].as_str()?.rsplit_once('@')?.1;
    url.starts_with("https://").then(|| {
        url.replace("{{version}}", version)
            .replace("{{ version }}", version)
    })
}

pub fn remove(name: &str) {
    if command_of(name).is_some() {
        let _ = std::fs::remove_dir_all(root().join(name));
    }
}

pub fn servers_for(language: &str) -> Vec<(String, Vec<String>, Vec<String>)> {
    receipts()
        .into_iter()
        .filter(|receipt| {
            receipt["name"].as_str().is_none_or(|name| {
                crate::language::tools::named(name).is_none() && !crate::debug::is_adapter(name)
            })
        })
        .filter_map(|receipt| {
            let (command, languages) = (
                crate::language::lsp::strings(&receipt["command"])?,
                crate::language::lsp::strings(&receipt["languages"])?,
            );
            languages.iter().any(|id| id == language).then(|| {
                (
                    receipt["name"].as_str().unwrap_or_default().to_string(),
                    command,
                    languages,
                )
            })
        })
        .collect()
}

fn registry_file() -> PathBuf {
    settings::cache_dir().join("mason-registry.json")
}

pub fn load_registry(fresh: bool) -> Result<Value, String> {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _turn = TURN.lock();
    let file = registry_file();
    let recent = std::fs::metadata(&file)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.elapsed().ok())
        .is_some_and(|age| age.as_secs() < 86_400);
    let read = || serde_json::from_str(&std::fs::read_to_string(&file).ok()?).ok();
    if !fresh
        && recent
        && let Some(value) = read()
    {
        return Ok(value);
    }
    let work = settings::cache_dir().join(format!("mason-{}", std::process::id()));
    let outcome = std::fs::create_dir_all(&work)
        .map_err(|error| error.to_string())
        .and_then(|_| download(REGISTRY, &work.join("registry.json.zip")))
        .and_then(|_| unpack(&work.join("registry.json.zip"), &work))
        .and_then(|_| {
            std::fs::rename(work.join("registry.json"), &file).map_err(|error| error.to_string())
        });
    let _ = std::fs::remove_dir_all(&work);
    match (read(), outcome) {
        (Some(value), _) => Ok(value),
        (None, Err(error)) => Err(error),
        (None, Ok(())) => Err("The registry could not be read".into()),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Filter {
    Project,
    All,
    Installed,
}

pub struct StoreView {
    lsp: Option<Entity<Lsp>>,
    packages: Vec<Package>,
    installed: HashMap<String, Value>,
    present: HashSet<&'static str>,
    stars: HashMap<String, u64>,
    only_verified: bool,
    working: HashMap<String, Option<SharedString>>,
    project: Vec<&'static str>,
    filter: Filter,
    status: Option<Result<(), SharedString>>,
    search: Entity<TextInput>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    _subscription: Subscription,
    _watch: Option<Subscription>,
}

impl Focusable for StoreView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.search.focus_handle(cx)
    }
}

impl StoreView {
    pub fn new(
        lsp: Option<Entity<Lsp>>,
        files: &crate::workspace::folders::Files,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| {
            TextInput::new(cx)
                .placeholder("Search servers or languages")
                .icon(IconName::Search)
                .compact()
        });
        let subscription = cx.subscribe(&search, |this, _, _, cx| {
            if this.filter == Filter::Project {
                this.filter = Filter::All;
            }
            cx.notify();
        });
        let mut seen: HashMap<&'static str, usize> = HashMap::new();
        for file in files.names().step_by(files.len() / 20_000 + 1) {
            let lang = Lang::for_path(file.as_ref());
            if lang.id != "plaintext" {
                *seen.entry(lang.name).or_default() += 1;
            }
        }
        let mut project: Vec<_> = seen.into_iter().collect();
        project.sort_by_key(|(name, count)| (std::cmp::Reverse(*count), *name));
        let watch = lsp.as_ref().map(|lsp| {
            cx.observe(lsp, |this: &mut Self, _, cx| {
                this.reload();
                cx.notify();
            })
        });
        let mut this = Self {
            _watch: watch,
            lsp,
            packages: Vec::new(),
            installed: HashMap::new(),
            present: HashSet::new(),
            stars: HashMap::new(),
            only_verified: false,
            working: HashMap::new(),
            project: project.into_iter().map(|(name, _)| name).collect(),
            filter: if files.len() == 0 {
                Filter::All
            } else {
                Filter::Project
            },
            status: None,
            search,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            _subscription: subscription,
        };
        this.reload();
        this.refresh(false, cx);
        this
    }

    fn reload(&mut self) {
        self.installed = receipts()
            .into_iter()
            .map(|receipt| {
                (
                    receipt["name"].as_str().unwrap_or_default().to_string(),
                    receipt,
                )
            })
            .collect();
        self.present = SERVERS
            .iter()
            .filter(|def| def.is_installed())
            .map(|def| def.registry)
            .collect();
    }

    fn has(&self, name: &str, cx: &App) -> bool {
        let broken = self.lsp.as_ref().is_some_and(|lsp| {
            SERVERS
                .iter()
                .any(|def| def.registry == name && lsp.read(cx).failure(def.name).is_some())
        });
        self.installed.contains_key(name) || self.present.contains(name) && !broken
    }

    fn refresh(&mut self, fresh: bool, cx: &mut Context<Self>) {
        self.status = None;
        let work = git::query(cx, move || load_registry(fresh));
        cx.spawn(async move |this, cx| {
            let outcome = work.await;
            this.update(cx, |this, cx| {
                this.status = Some(match outcome {
                    Ok(value) => {
                        this.packages = packages(&value);
                        this.count_stars(fresh, cx);
                        Ok(())
                    }
                    Err(error) => Err(error.into()),
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn count_stars(&mut self, fresh: bool, cx: &mut Context<Self>) {
        let mut repos: Vec<String> = self
            .packages
            .iter()
            .filter_map(|package| package.repo.clone())
            .collect();
        repos.sort();
        repos.dedup();
        let work = git::query(cx, move || load_stars(&repos, fresh));
        cx.spawn(async move |this, cx| {
            let stars = work.await;
            this.update(cx, |this, cx| {
                this.stars = stars;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn stars_of(&self, package: &Package) -> Option<u64> {
        self.stars
            .get(&package.repo.as_ref()?.to_lowercase())
            .copied()
            .filter(|count| *count > 0)
    }

    fn add(&mut self, package: &Package, window: &mut Window, cx: &mut Context<Self>) {
        let name = package.name.clone();
        if self.working.get(&name).is_some_and(Option::is_none) {
            return;
        }
        self.working.insert(name.clone(), None);
        let raw = (*package.raw).clone();
        let work = git::query(cx, move || install(&raw));
        cx.spawn_in(window, async move |this, cx| {
            let outcome = work.await;
            this.update_in(cx, |this, window, cx| {
                let text = match &outcome {
                    Ok(receipt) => {
                        this.working.remove(&name);
                        let languages = crate::language::lsp::strings(&receipt["languages"])
                            .unwrap_or_default();
                        if languages.is_empty() {
                            format!("{name} installed, but EditAR does not know its language yet")
                        } else {
                            format!("{name} installed for {}", languages.join(", "))
                        }
                    }
                    Err(error) => {
                        this.working
                            .insert(name.clone(), Some(error.clone().into()));
                        format!("{name} was not installed: {error}")
                    }
                };
                this.reload();
                this.restart(cx);
                act(window, cx, move |workspace, _, cx| {
                    workspace.toast(text, outcome.is_err(), cx)
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn remove(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.installed.contains_key(name) {
            remove(name);
            self.reload();
            self.restart(cx);
            cx.notify();
        }
    }

    fn restart(&self, cx: &mut Context<Self>) {
        if let Some(lsp) = &self.lsp {
            lsp.update(cx, |lsp, cx| lsp.restart(cx));
        }
    }

    fn fits(&self, package: &Package) -> bool {
        package.languages.iter().any(|language| {
            self.project.iter().any(|name| {
                language.eq_ignore_ascii_case(name) || (language == "Bash" && *name == "Shell")
            })
        })
    }

    fn listed(&self, cx: &App) -> Vec<usize> {
        let query = self.search.read(cx).text().trim().to_lowercase();
        let mut out: Vec<usize> = (0..self.packages.len())
            .filter(|ix| {
                let package = &self.packages[*ix];
                let shown = match self.filter {
                    Filter::All => true,
                    Filter::Project => self.fits(package),
                    Filter::Installed => self.has(&package.name, cx),
                };
                shown
                    && (!self.only_verified || package.is_verified())
                    && query.split_whitespace().all(|word| {
                        package.name.contains(word)
                            || package
                                .languages
                                .iter()
                                .any(|language| language.to_lowercase().contains(word))
                            || package.about.to_lowercase().contains(word)
                    })
            })
            .collect();
        let stars = |ix: &usize| std::cmp::Reverse(self.stars_of(&self.packages[*ix]).unwrap_or(0));
        out.sort_by_key(|ix| stars(ix));
        if self.filter == Filter::Project {
            let rank = |ix: &usize| {
                self.packages[*ix]
                    .languages
                    .iter()
                    .filter_map(|language| {
                        self.project
                            .iter()
                            .position(|name| language.eq_ignore_ascii_case(name))
                    })
                    .min()
                    .unwrap_or(99)
            };
            out.sort_by_key(|ix| {
                (
                    rank(ix),
                    self.packages[*ix].languages.len() > 6,
                    !self.packages[*ix].is_verified(),
                )
            });
        } else if !query.is_empty() {
            let language = self.packages.iter().any(|package| {
                package
                    .languages
                    .iter()
                    .any(|one| one.to_lowercase() == query)
            });
            out.sort_by_key(|ix| {
                let package = &self.packages[*ix];
                let close = if language {
                    package
                        .languages
                        .iter()
                        .any(|one| one.to_lowercase() == query)
                } else {
                    package.name.starts_with(&query)
                };
                (
                    package.name != query,
                    !close,
                    package.languages.len() > 6,
                    !package.is_verified(),
                )
            });
        }
        out
    }

    fn render_row(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        let package = self.packages[ix].clone();
        let receipt = self.installed.get(&package.name);
        let has = self.has(&package.name, cx);
        let working = self.working.get(&package.name);
        let busy = working.is_some_and(Option::is_none);
        let old = receipt.is_some_and(|receipt| receipt["version"] != json!(package.version));
        let (added, removed, home) = (
            package.clone(),
            package.name.clone(),
            package.homepage.clone(),
        );
        let detail = match working {
            Some(Some(error)) => error.clone(),
            _ => package.about.clone().into(),
        };
        let failed = working.is_some_and(Option::is_some);
        let checked = receipt.is_some_and(|receipt| receipt["checked"] == json!(true));
        let verified = package
            .is_verified()
            .then(|| package.publisher().unwrap_or_default().to_string());
        let stars = self.stars_of(&package);
        h_flex()
            .id(("package", ix))
            .w_full()
            .h(ui::fit(76., 58.))
            .px_6()
            .gap_4()
            .border_b_1()
            .border_color(colors.border_variant)
            .hover(|style| style.bg(colors.element_hover))
            .child(
                h_flex().flex_none().size(ui::fit(36., 30.)).justify_center().rounded_lg().bg(if has { colors.success.opacity(0.14) } else { colors.element }).child(
                    Icon::new(if has { IconName::CheckCircle } else { IconName::Zap }).color(if has { Color::Success } else { Color::Muted }),
                ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(Label::new(package.name.clone()).semibold())
                            .children(verified.map(|owner| {
                                h_flex()
                                    .id(("package-verified", ix))
                                    .gap_1()
                                    .px_1p5()
                                    .rounded_md()
                                    .bg(colors.info.opacity(0.14))
                                    .child(Icon::new(IconName::Shield).size(IconSize::XSmall).color(Color::Info))
                                    .child(Label::new("Verified").size(LabelSize::XSmall).color(Color::Info))
                                    .tooltip(Tooltip::text(format!("Published by {owner}, a publisher we know: the team behind the language or tool, or an established company")))
                            }))
                            .children(stars.map(|count| {
                                h_flex()
                                    .id(("package-stars", ix))
                                    .gap_0p5()
                                    .child(Icon::new(IconName::Star).size(IconSize::XSmall).color(Color::Warning))
                                    .child(Label::new(short_count(count)).size(LabelSize::XSmall).color(Color::Muted))
                                    .tooltip(Tooltip::text(format!("{count} stars on GitHub, {}", package.repo.clone().unwrap_or_default())))
                            }))
                            .child(Label::new(package.version.clone()).size(LabelSize::XSmall).color(Color::Placeholder).mono())
                            .children(package.languages.iter().take(4).map(|language| div().px_1p5().rounded_md().bg(colors.accent.opacity(0.12)).child(Label::new(language.clone()).size(LabelSize::XSmall).color(Color::Accent))))
                            .when(package.languages.len() > 4, |this| this.child(Label::new(format!("+{}", package.languages.len() - 4)).size(LabelSize::XSmall).color(Color::Muted))),
                    )
                    .child(Label::new(detail).size(LabelSize::Small).color(if failed { Color::Danger } else { Color::Muted }).truncate()),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .when(!home.is_empty(), |this| {
                        this.child(IconButton::new(("package-home", ix), IconName::ExternalLink).size(ButtonSize::Compact).tooltip("Open its page").on_click(move |_, _, cx| crate::os::browse(&home, cx)))
                    })
                    .when(has, |this| {
                        let name = package.name.clone();
                        this.child(IconButton::new(("package-options", ix), IconName::Settings).size(ButtonSize::Compact).tooltip("Configure").on_click(move |_, window, cx| {
                            let name = name.clone();
                            act(window, cx, move |workspace, window, cx| workspace.configure_server(name, window, cx))
                        }))
                    })
                    .when(receipt.is_some(), |this| {
                        this.child(IconButton::new(("package-remove", ix), IconName::Trash).size(ButtonSize::Compact).tooltip("Remove").on_click(cx.listener(move |this, _, _, cx| this.remove(&removed, cx))))
                    })
                    .when(checked, |this| {
                        this.child(div().id(("package-checked", ix)).child(Icon::new(IconName::Shield).size(IconSize::Small).color(Color::Success)).tooltip(Tooltip::text("The download matches the one published on GitHub")))
                    })
                    .when(has, |this| this.child(Label::new(if receipt.is_some() { "Installed" } else { "On your system" }).size(LabelSize::Small).color(Color::Success)))
                    .when(!has || old, |this| {
                        this.child(
                            Button::new(("package-add", ix), if busy { "Installing…" } else if old { "Update" } else { "Install" })
                                .icon(IconName::Download)
                                .size(ButtonSize::Compact)
                                .style(ButtonStyle::Outlined)
                                .disabled(busy)
                                .on_click(cx.listener(move |this, _, window, cx| this.add(&added, window, cx))),
                        )
                    }),
            )
            .into_any_element()
    }
}

impl Render for StoreView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let shown = Rc::new(self.listed(cx));
        let count = shown.len();
        let filters = [
            ("For this project", Filter::Project),
            ("All", Filter::All),
            ("Installed", Filter::Installed),
        ];
        let control = filters.iter().fold(
            SegmentedControl::new("store-filter").size(ButtonSize::Compact),
            |control, (label, _)| control.option(*label, None),
        );
        let empty = match &self.status {
            None if self.packages.is_empty() => Some((
                "Reading the registry…",
                "More than 300 language servers from Mason.".to_string(),
            )),
            Some(Err(error)) if self.packages.is_empty() => {
                Some(("The registry could not be downloaded", error.to_string()))
            }
            _ if count == 0 => Some(match self.filter {
                Filter::Installed => (
                    "Nothing installed from here yet",
                    "The recommended servers are in Settings › Language servers.".into(),
                ),
                _ => (
                    "No matching servers",
                    "Try a language name, like Lua or Go.".into(),
                ),
            }),
            _ => None,
        };
        v_flex()
            .track_focus(&self.focus)
            .size_full()
            .bg(colors.editor)
            .child(
                v_flex()
                    .flex_none()
                    .w_full()
                    .px_6()
                    .pt_5()
                    .pb_3()
                    .gap_3()
                    .border_b_1()
                    .border_color(colors.border_variant)
                    .child(
                        h_flex()
                            .gap_2()
                            .child(Icon::new(IconName::Zap).color(Color::Accent))
                            .child(Label::new("Language servers").size(LabelSize::Title).semibold())
                            .child(CountBadge::new(count).color(Color::Muted))
                            .child(div().flex_1())
                            .child(Button::new("store-recommended", "Recommended servers").icon(IconName::Settings).size(ButtonSize::Compact).on_click(|_, window, cx| {
                                act(window, cx, |workspace, window, cx| workspace.show_settings(crate::settings::view::Section::Servers, window, cx))
                            }))
                            .child(IconButton::new("store-refresh", IconName::Refresh).size(ButtonSize::Compact).tooltip("Update the registry").on_click(cx.listener(|this, _, _, cx| this.refresh(true, cx)))),
                    )
                    .child(Label::new("Completion, errors and navigation for more languages. Each one is installed in EditAR's own folder, never system wide.").size(LabelSize::Small).color(Color::Muted))
                    .child(
                        h_flex()
                            .gap_3()
                            .child(control.selected(filters.iter().position(|(_, filter)| *filter == self.filter).unwrap_or(0)).on_select(cx.processor(move |this, ix: usize, _, cx| {
                                this.filter = filters[ix].1;
                                cx.notify()
                            })))
                            .child(div().w(rems_from_px(280.)).child(self.search.clone()))
                            .child(
                                Button::new("store-verified", "Only verified")
                                    .icon(IconName::Shield)
                                    .size(ButtonSize::Compact)
                                    .selected(self.only_verified)
                                    .tooltip("Publishers we know: the team behind the language or tool, or an established company")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.only_verified = !this.only_verified;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(match empty {
                Some((title, detail)) => div().flex_1().child(EmptyState::new(IconName::Zap, title, detail)).into_any_element(),
                None => div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        uniform_list("store-rows", count, cx.processor(move |this, range: Range<usize>, _, cx| range.map(|ix| this.render_row(shown[ix], cx)).collect::<Vec<_>>()))
                            .track_scroll(self.scroll.clone())
                            .size_full(),
                    )
                    .child(Scrollbar::new("store-scroll", self.scroll.0.borrow().base_handle.clone()))
                    .into_any_element(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_sources() {
        assert_eq!(
            split_source("pkg:npm/%40vue/language-server@3.1.0"),
            Some(("npm".into(), "@vue/language-server".into(), "3.1.0".into()))
        );
        assert_eq!(
            split_source("pkg:golang/golang.org/x/tools/gopls@v0.25.0")
                .unwrap()
                .1,
            "golang.org/x/tools/gopls"
        );
        let asset = json!({ "bin": "exec:libexec/lua", "file": "x" });
        assert_eq!(
            expand("lua-{{version}}.gz", "1.2", &asset).unwrap(),
            "lua-1.2.gz"
        );
        assert_eq!(
            expand("{{ version | strip_prefix \"v\" }}", "v1.2", &asset).unwrap(),
            "1.2"
        );
        assert_eq!(
            expand("{{source.asset.bin}}", "1", &asset).unwrap(),
            "exec:libexec/lua"
        );
        assert_eq!(expand("{{source.build.bin}}", "1", &asset), None);
    }

    #[test]
    fn finds_publishers() {
        let item = |name: &str, id: &str, home: &str| json!({ "name": name, "homepage": home, "source": { "id": id } });
        assert_eq!(
            repo_of(&item("a", "pkg:github/laravel/lsp@v1", "")).as_deref(),
            Some("laravel/lsp")
        );
        assert_eq!(
            repo_of(&item(
                "b",
                "pkg:npm/b@1",
                "https://github.com/o/r.git#readme"
            ))
            .as_deref(),
            Some("o/r")
        );
        assert_eq!(repo_of(&item("c", "pkg:npm/c@1", "https://c.dev")), None);
        assert_eq!(
            (short_count(307), short_count(17096), short_count(8000)),
            ("307".into(), "17.1k".into(), "8k".into())
        );
        assert!(
            VERIFIED
                .split(' ')
                .all(|owner| owner == owner.to_lowercase())
        );
    }

    #[test]
    fn plans_downloads() {
        let source = json!({ "asset": [{ "target": targets()[0], "file": "laravel-ls-{{version}}-linux" }] });
        let (files, program) =
            plan(&source, "github", "a/b", "v1", "{{source.asset.file}}").unwrap();
        assert_eq!(program, "laravel-ls-v1-linux");
        assert_eq!(
            files,
            [(
                "https://github.com/a/b/releases/download/v1/laravel-ls-v1-linux".into(),
                "".into(),
                "laravel-ls-v1-linux".into()
            )]
        );
        let source = json!({ "asset": { "file": "x-{{version}}.tar.gz:libexec/", "bin": "exec:libexec/x-{{ version | strip_prefix \"v\" }}/run" } });
        let (files, program) =
            plan(&source, "github", "a/b", "v1", "{{source.asset.bin}}").unwrap();
        assert_eq!(
            (files[0].1.as_str(), program.as_str()),
            ("libexec", "exec:libexec/x-1/run")
        );
        let raw = json!({ "bin": { "basedpyright": "a", "basedpyright-langserver": "b" } });
        assert_eq!(best_program(&raw, None).unwrap().1, "b");
        assert_eq!(best_program(&raw, Some("basedpyright")).unwrap().1, "a");
    }

    #[test]
    fn reads_lua() {
        let text = "local x = run({\n    cmd = { 'go', 'env' },\n  })\nreturn {\n  cmd = { 'bash-language-server', 'start' },\n  filetypes = { 'bash', 'sh' },\n}";
        assert_eq!(lua_strings(text, "cmd"), ["bash-language-server", "start"]);
        let function = "return {\n  cmd = function(dispatchers, config)\n    local cmd = 'svelteserver'\n    if x then cmd = y end\n    return vim.lsp.rpc.start({ cmd, '--stdio' }, dispatchers)\n  end,\n}";
        assert_eq!(start_command(function), ["svelteserver", "--stdio"]);
        assert_eq!(
            lua_strings(text, "filetypes")
                .iter()
                .filter_map(|one| language_for(one))
                .collect::<Vec<_>>(),
            ["shellscript", "shellscript"]
        );
    }
}
