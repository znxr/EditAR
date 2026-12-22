use std::{
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use futures::channel::mpsc::UnboundedSender;
use serde_json::{Value, json};

use crate::{
    guard,
    language::{lsp::strings, store},
    os::on_path,
    settings,
};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Adapter {
    Native,
    Python,
    Go,
    Node,
    Php,
}

const ADAPTERS: [(Adapter, &str, &str, &[&str]); 5] = [
    (
        Adapter::Native,
        "codelldb",
        "C, C++ and Rust",
        &["lldb", "codelldb", "lldb-dap", "gdb", "cppdbg", "cppvsdbg"],
    ),
    (Adapter::Python, "debugpy", "Python", &["python", "debugpy"]),
    (Adapter::Go, "delve", "Go", &["go"]),
    (
        Adapter::Node,
        "js-debug-adapter",
        "JavaScript and TypeScript",
        &[
            "node",
            "pwa-node",
            "chrome",
            "pwa-chrome",
            "msedge",
            "pwa-msedge",
        ],
    ),
    (Adapter::Php, "php-debug-adapter", "PHP", &["php"]),
];

pub fn is_adapter(name: &str) -> bool {
    ADAPTERS.iter().any(|(_, registry, ..)| *registry == name)
}

pub enum Start {
    Pipe(Vec<String>),
    Port(Vec<String>),
}

#[derive(Clone, Debug)]
pub struct Launch {
    pub name: String,
    pub adapter: Adapter,
    pub cwd: PathBuf,
    pub config: Value,
    pub build: Option<Vec<String>>,
    pub note: Option<String>,
}

fn words(list: &[&str]) -> Vec<String> {
    list.iter().map(|word| word.to_string()).collect()
}

fn gdb(rust: bool) -> Option<Vec<String>> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let output = crate::os::command(on_path("gdb")?)
        .arg("--version")
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let version = text.lines().next()?.rsplit(' ').next()?;
    let major: u32 = version.split('.').next()?.parse().ok()?;
    let program = if rust && on_path("rust-gdb").is_some() {
        "rust-gdb"
    } else {
        "gdb"
    };
    (major >= 14).then(|| {
        words(&[
            program,
            "-q",
            "-iex",
            "set startup-with-shell off",
            "-i",
            "dap",
        ])
    })
}

impl Adapter {
    fn entry(self) -> &'static (Adapter, &'static str, &'static str, &'static [&'static str]) {
        ADAPTERS
            .iter()
            .find(|(adapter, ..)| *adapter == self)
            .unwrap_or(&ADAPTERS[0])
    }

    pub fn registry(self) -> &'static str {
        self.entry().1
    }

    pub fn language(self) -> &'static str {
        self.entry().2
    }

    fn for_kind(kind: &str) -> Option<Self> {
        ADAPTERS
            .iter()
            .find(|(.., kinds)| kinds.contains(&kind))
            .map(|(adapter, ..)| *adapter)
    }

    pub fn start(self, rust: bool) -> Option<Start> {
        let own = store::command_of(self.registry());
        let with = |command: Vec<String>, rest: &[&str]| {
            command.into_iter().chain(words(rest)).collect::<Vec<_>>()
        };
        match self {
            Self::Native => own
                .or(on_path("codelldb").map(|_| words(&["codelldb"])))
                .map(|command| Start::Port(with(command, &["--port", "{port}"])))
                .or_else(|| gdb(rust).map(Start::Pipe))
                .or_else(|| {
                    on_path("lldb-dap")
                        .filter(|_| !cfg!(windows))
                        .map(|_| Start::Pipe(words(&["lldb-dap"])))
                }),
            Self::Python => {
                let python = Path::new(own?.first()?).with_file_name(if cfg!(windows) {
                    "python.exe"
                } else {
                    "python"
                });
                Some(Start::Pipe(with(
                    vec![python.to_string_lossy().into_owned()],
                    &["-m", "debugpy.adapter"],
                )))
            }
            Self::Go => on_path("dlv")
                .map(|_| words(&["dlv"]))
                .or(own)
                .map(|command| Start::Port(with(command, &["dap", "--listen=127.0.0.1:{port}"]))),
            Self::Node => own.map(|command| Start::Port(with(command, &["{port}", "127.0.0.1"]))),
            Self::Php => own.map(Start::Pipe),
        }
    }
}

impl Launch {
    pub fn new(name: impl Into<String>, adapter: Adapter, cwd: &Path, config: Value) -> Self {
        let mut launch = Self {
            name: name.into(),
            adapter,
            cwd: cwd.to_path_buf(),
            config,
            build: None,
            note: None,
        };
        launch.complete();
        launch
    }

    pub fn built_with(mut self, build: Vec<String>) -> Self {
        self.build = Some(build);
        self
    }

    pub fn attaches(&self) -> bool {
        self.config["request"] == "attach"
    }

    fn complete(&mut self) {
        let config = &mut self.config;
        let mut usual = json!({ "request": "launch", "name": self.name, "cwd": self.cwd });
        let extra = match self.adapter {
            Adapter::Native => json!({ "terminal": "console" }),
            Adapter::Python => {
                json!({ "type": "python", "console": "internalConsole", "subProcess": false })
            }
            Adapter::Go => json!({ "outputMode": "remote" }),
            Adapter::Node => {
                json!({ "type": "pwa-node", "console": "internalConsole", "outputCapture": "std", "skipFiles": ["<node_internals>/**"] })
            }
            Adapter::Php => json!({ "type": "php" }),
        };
        let kind = config["type"].as_str().unwrap_or_default();
        if self.adapter == Adapter::Node && !kind.is_empty() && !kind.starts_with("pwa-") {
            config["type"] = format!("pwa-{kind}").into();
        }
        if let Some(list) = config["environment"].as_array() {
            config["env"] = list
                .iter()
                .filter_map(|one| Some((one["name"].as_str()?.to_string(), one["value"].clone())))
                .collect::<serde_json::Map<_, _>>()
                .into();
        }
        for part in [&mut usual, &mut { extra }] {
            for (name, value) in part.as_object_mut().into_iter().flatten() {
                if config[name].is_null() {
                    config[name] = value.take();
                }
            }
        }
    }
}

fn fill(text: &str, root: &Path, file: Option<&Path>) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("${") {
        out.push_str(&rest[..at]);
        let Some(end) = rest[at..].find('}') else {
            break;
        };
        let name = &rest[at + 2..at + end];
        let shown = |path: Option<&Path>| path.map(|path| path.to_string_lossy().into_owned());
        let named = |part: Option<&std::ffi::OsStr>| part.map(|name| name.to_string_lossy().into());
        let value = match name {
            "workspaceFolder" | "workspaceRoot" | "cwd" => shown(Some(root)),
            "workspaceFolderBasename" => named(root.file_name()),
            "userHome" => shown(Some(&crate::os::home())),
            "pathSeparator" | "/" => Some(std::path::MAIN_SEPARATOR.to_string()),
            _ if name.starts_with("env:") => Some(std::env::var(&name[4..]).unwrap_or_default()),
            _ if name.starts_with("file") || name.starts_with("relativeFile") => {
                let file = file.ok_or("Open a file first")?;
                match name {
                    "file" => shown(Some(file)),
                    "relativeFile" => shown(file.strip_prefix(root).ok().or(Some(file))),
                    "fileBasename" => named(file.file_name()),
                    "fileBasenameNoExtension" => named(file.file_stem()),
                    "fileDirname" => shown(file.parent()),
                    "fileExtname" => file
                        .extension()
                        .map(|extension| format!(".{}", extension.to_string_lossy())),
                    _ => None,
                }
            }
            _ => None,
        };
        out.push_str(&value.ok_or(format!("EditAR does not know what ${{{name}}} is"))?);
        rest = &rest[at + end + 1..];
    }
    Ok(out + rest)
}

fn fill_all(value: &mut Value, root: &Path, file: Option<&Path>) -> Result<(), String> {
    match value {
        Value::String(text) => *text = fill(text, root, file)?,
        Value::Array(all) => {
            for one in all {
                fill_all(one, root, file)?;
            }
        }
        Value::Object(all) => {
            for one in all.values_mut() {
                fill_all(one, root, file)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn read(root: &Path) -> Vec<Value> {
    std::fs::read_to_string(root.join(".vscode/launch.json"))
        .ok()
        .and_then(|text| settings::parse(&text).ok())
        .and_then(|found| found["configurations"].as_array().cloned())
        .unwrap_or_default()
}

pub fn names(root: &Path) -> Vec<String> {
    read(root)
        .iter()
        .filter_map(|one| Some(one["name"].as_str()?.to_string()))
        .collect()
}

fn from_config(mut config: Value, root: &Path, file: Option<&Path>) -> Result<Launch, String> {
    let kind = config["type"].as_str().unwrap_or_default().to_string();
    let adapter = Adapter::for_kind(&kind)
        .ok_or_else(|| format!("EditAR cannot debug “{kind}” programs yet"))?;
    for (system, here) in [
        ("linux", cfg!(target_os = "linux")),
        ("osx", cfg!(target_os = "macos")),
        ("windows", cfg!(windows)),
    ] {
        let own = config[system].take();
        for (name, value) in own.as_object().into_iter().flatten().filter(|_| here) {
            config[name] = value.clone();
        }
    }
    fill_all(&mut config, root, file)?;
    let name = config["name"].as_str().unwrap_or("Debug").to_string();
    let cwd = config["cwd"].as_str().map_or(root.into(), PathBuf::from);
    let build = strings(&config["cargo"]["args"]).map(|args| {
        std::iter::once("cargo".to_string())
            .chain(
                args.into_iter()
                    .map(|arg| if arg == "run" { "build".into() } else { arg }),
            )
            .collect()
    });
    let note = config["preLaunchTask"].as_str().map(|task| {
        format!("EditAR does not run the task “{task}” that this configuration asks for first.")
    });
    let mut launch = Launch::new(name, adapter, &cwd, config);
    (launch.build, launch.note) = (build, note);
    Ok(launch)
}

pub fn configured(root: &Path, name: &str, file: Option<&Path>) -> Result<Launch, String> {
    let found = read(root).into_iter().find(|one| one["name"] == name);
    from_config(found.ok_or("It is no longer in launch.json")?, root, file)
}

pub fn build(
    command: &[String],
    cwd: &Path,
    lines: &UnboundedSender<String>,
) -> Result<Vec<PathBuf>, String> {
    let _ = std::fs::create_dir_all(settings::cache_dir().join("debug"));
    let cargo = command.first().is_some_and(|name| name == "cargo");
    let mut start = guard::command(&command[0]);
    start.args(&command[1..]).current_dir(cwd);
    if cargo {
        start.arg("--message-format=json-render-diagnostics");
    }
    let mut child = start
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("{}: {error}", command[0]))?;
    let (errors, sender) = (child.stderr.take(), lines.clone());
    let reader = std::thread::spawn(move || {
        if let Some(errors) = errors {
            for line in BufReader::new(errors).lines().map_while(Result::ok) {
                let _ = sender.unbounded_send(line);
            }
        }
    });
    let mut made = Vec::new();
    if let Some(output) = child.stdout.take() {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            match serde_json::from_str::<Value>(&line) {
                Ok(message) if cargo => {
                    made.extend(message["executable"].as_str().map(PathBuf::from))
                }
                _ => {
                    let _ = lines.unbounded_send(line);
                }
            }
        }
    }
    let _ = reader.join();
    match child.wait() {
        Ok(status) if status.success() => Ok(made),
        _ => Err("The program could not be built".into()),
    }
}

type Wire = (
    crate::language::rpc::Rpc,
    futures::channel::mpsc::UnboundedReceiver<crate::language::rpc::Incoming>,
);

pub fn open(start: Start, cwd: &Path) -> Result<(Wire, u16), String> {
    use crate::language::rpc::{Framing, Rpc};
    let command = match start {
        Start::Pipe(command) => {
            return Rpc::spawn(&command, cwd, Framing::Debug)
                .map(|wire| (wire, 0))
                .map_err(|error| error.to_string());
        }
        Start::Port(command) => command,
    };
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))
        .and_then(|listener| listener.local_addr())
        .map_err(|error| error.to_string())?
        .port();
    let command: Vec<_> = command
        .iter()
        .map(|part| part.replace("{port}", &port.to_string()))
        .collect();
    let mut child = guard::command(&command[0])
        .args(&command[1..])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| error.to_string())?;
    for _ in 0..200 {
        std::thread::sleep(Duration::from_millis(50));
        if let Ok(stream) = std::net::TcpStream::connect(("127.0.0.1", port)) {
            return Rpc::connect(stream, Some(child))
                .map(|wire| (wire, port))
                .map_err(|error| error.to_string());
        }
        if child.try_wait().is_ok_and(|status| status.is_some()) {
            return Err("The debugger closed as soon as it started".into());
        }
    }
    guard::stop(child);
    Err("The debugger did not answer".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_launch_configurations() {
        let root = Path::new("/work/app");
        let config = json!({
            "name": "Server", "type": "node", "program": "${workspaceFolder}/src/${fileBasename}",
            "args": ["--from", "${relativeFile}"], "preLaunchTask": "build",
            "linux": { "port": 1 }, "osx": { "port": 1 }, "windows": { "port": 1 },
        });
        let file = Path::new("/work/app/lib/a.js");
        let launch = from_config(config.clone(), root, Some(file)).unwrap();
        assert_eq!(launch.adapter, Adapter::Node);
        assert_eq!(launch.config["type"], "pwa-node");
        assert_eq!(launch.config["program"], "/work/app/src/a.js");
        assert_eq!(
            Path::new(launch.config["args"][1].as_str().unwrap()),
            Path::new("lib/a.js")
        );
        assert_eq!(launch.config["port"], 1);
        assert_eq!(launch.config["request"], "launch");
        assert!(launch.note.unwrap().contains("build"));
        assert!(from_config(config, root, None).is_err());
        let odd = json!({ "type": "go", "program": "${command:pick}" });
        assert!(
            from_config(odd, root, None)
                .unwrap_err()
                .contains("command:pick")
        );
        assert!(from_config(json!({ "type": "cobol" }), root, None).is_err());
        let native = json!({ "type": "cppdbg", "environment": [{ "name": "A", "value": "1" }] });
        assert_eq!(
            from_config(native, root, None).unwrap().config["env"]["A"],
            "1"
        );
        let rust = json!({ "type": "lldb", "cargo": { "args": ["run", "--bin", "x"] } });
        assert_eq!(
            from_config(rust, root, None).unwrap().build.unwrap(),
            ["cargo", "build", "--bin", "x"]
        );
    }
}
