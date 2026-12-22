use std::{
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::Duration,
};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use serde_json::{Value, json};

use updater::install::READY_FLAG;

use crate::{
    os::{self, UnixListener, UnixStream},
    palette::split_target,
};

const HELP: &str = "\
EditAR, a fast code editor

Usage: editar [options] [path[:line[:column]]...]

Options:
  -n, --new-window         Open in a new window
  -a, --add                Add the folders to the current window
  -w, --wait               Wait until the given files are closed
  -g, --goto <path:line>   Open a file at a line and column
  -d, --diff <old> <new>   Compare two files
      --foreground         Keep the editor attached to this terminal
  -v, --version            Show the version
  -h, --help               Show this help";

type File = (PathBuf, Option<usize>, Option<usize>);

#[derive(Default)]
pub struct Request {
    pub folders: Vec<PathBuf>,
    pub files: Vec<File>,
    pub diff: Option<(PathBuf, PathBuf)>,
    pub new_window: bool,
    pub add: bool,
    pub guard: Option<UnixStream>,
}

impl Request {
    pub fn is_empty(&self) -> bool {
        self.folders.is_empty() && self.files.is_empty() && self.diff.is_none()
    }

    pub fn of(paths: Vec<PathBuf>) -> Self {
        resolve(
            Args {
                paths,
                ..Default::default()
            },
            None,
        )
    }
}

pub struct Start {
    pub request: Request,
    pub incoming: UnboundedReceiver<Request>,
    pub sender: UnboundedSender<Request>,
    pub ready: Option<PathBuf>,
}

#[derive(Default, Debug, PartialEq)]
struct Args {
    paths: Vec<PathBuf>,
    diff: bool,
    new_window: bool,
    add: bool,
    wait: bool,
    foreground: bool,
    ready: Option<PathBuf>,
}

fn parse(mut args: impl Iterator<Item = String>, cwd: &Path) -> Result<Args, String> {
    let mut out = Args::default();
    let mut literal = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            _ if literal => out.paths.push(cwd.join(arg)),
            "--" => literal = true,
            "-n" | "--new-window" => out.new_window = true,
            "-a" | "--add" => out.add = true,
            "-w" | "--wait" => out.wait = true,
            "-g" | "--goto" | "-r" | "--reuse-window" => {}
            "-d" | "--diff" => out.diff = true,
            "--foreground" => out.foreground = true,
            READY_FLAG => out.ready = args.next().map(PathBuf::from),
            "-h" | "--help" => return Err(HELP.into()),
            "-v" | "--version" => return Err(format!("editar {}", env!("CARGO_PKG_VERSION"))),
            option if option.starts_with('-') => {
                return Err(format!("editar: unknown option {option}\n\n{HELP}"));
            }
            _ => out.paths.push(cwd.join(arg)),
        }
    }
    if out.diff && out.paths.len() != 2 {
        return Err("editar: --diff needs two files".into());
    }
    Ok(out)
}

fn resolve(args: Args, guard: Option<UnixStream>) -> Request {
    let mut request = Request {
        new_window: args.new_window,
        add: args.add,
        guard,
        ..Default::default()
    };
    if args.diff {
        request.diff = args.paths.first().cloned().zip(args.paths.get(1).cloned());
        return request;
    }
    for path in args.paths {
        if path.is_dir() {
            request.folders.push(os::real(&path).unwrap_or(path));
            continue;
        }
        let text = path.to_string_lossy().into_owned();
        match split_target(&text) {
            (name, Some(crate::workspace::Target::Line(line, column))) if !path.exists() => {
                request.files.push((name.into(), Some(line), Some(column)));
            }
            _ => request.files.push((path, None, None)),
        }
    }
    request
}

fn socket_path() -> PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(folder) => PathBuf::from(folder).join("editar.sock"),
        None => crate::settings::data_dir().join("editar.sock"),
    }
}

fn hand_over(args: &Args, socket: &Path) -> bool {
    let Ok(mut stream) = UnixStream::connect(socket) else {
        return false;
    };
    let message = json!({
        "paths": args.paths, "diff": args.diff, "new_window": args.new_window, "add": args.add, "wait": args.wait,
    });
    if writeln!(stream, "{message}").is_err() {
        return false;
    }
    let mut reply = [0; 1];
    let accepted = stream.read_exact(&mut reply).is_ok();
    if accepted && args.wait {
        let _ = stream.read(&mut reply);
    }
    accepted
}

fn read_request(mut stream: UnixStream) -> Option<Request> {
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    let mut line = String::new();
    BufReader::new(&stream)
        .take(1 << 20)
        .read_line(&mut line)
        .ok()?;
    let message: Value = serde_json::from_str(&line).ok()?;
    stream.write_all(b"+").ok()?;
    let flag = |key: &str| message[key].as_bool().unwrap_or(false);
    let args = Args {
        paths: message["paths"]
            .as_array()?
            .iter()
            .filter_map(|path| path.as_str().map(PathBuf::from))
            .collect(),
        diff: flag("diff"),
        new_window: flag("new_window"),
        add: flag("add"),
        wait: flag("wait"),
        ..Default::default()
    };
    let guard = args.wait.then_some(stream);
    Some(resolve(args, guard))
}

pub fn start() -> Option<Start> {
    let cwd = std::env::current_dir().unwrap_or_default();
    #[cfg(unix)]
    os::use_shell_path();
    let args = match parse(std::env::args().skip(1), &cwd) {
        Ok(args) => args,
        Err(text) => {
            #[cfg(windows)]
            os::join_console();
            println!("{text}");
            std::process::exit(text.starts_with("editar:") as i32);
        }
    };
    #[cfg(windows)]
    if args == Args::default() && os::leave_setup() {
        return None;
    }
    let socket = socket_path();
    if args.ready.is_none() && hand_over(&args, &socket) {
        return None;
    }
    #[cfg(target_os = "macos")]
    let args = Args {
        foreground: args.foreground || os::from_finder(),
        ..args
    };
    if !args.foreground {
        let child = std::env::current_exe()
            .and_then(|program| os::real(&program))
            .and_then(|program| {
                let mut command = Command::new(program);
                #[cfg(unix)]
                std::os::unix::process::CommandExt::process_group(&mut command, 0);
                command
                    .arg("--foreground")
                    .args(args.new_window.then_some("--new-window"))
                    .args(args.add.then_some("--add"))
                    .args(if args.wait { &[][..] } else { &args.paths[..] })
                    .args((args.diff && !args.wait).then_some("--diff"))
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
            });
        if let Err(error) = child {
            eprintln!("editar: {error}");
            std::process::exit(1);
        }
        if args.wait {
            for _ in 0..100 {
                thread::sleep(Duration::from_millis(50));
                if hand_over(&args, &socket) {
                    return None;
                }
            }
            eprintln!("editar: the editor did not start");
            std::process::exit(1);
        }
        return None;
    }
    let (sender, incoming) = unbounded();
    if let Some(folder) = socket.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    let (heard, updating) = (
        sender.clone(),
        args.ready
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf),
    );
    thread::spawn(move || {
        while updating.as_ref().is_some_and(|folder| folder.exists()) {
            thread::sleep(Duration::from_millis(200));
        }
        let _ = std::fs::remove_file(&socket);
        let listener = match UnixListener::bind(&socket) {
            Ok(listener) => listener,
            Err(error) => {
                return eprintln!("editar: other launches cannot reach this window: {error}");
            }
        };
        for stream in listener.incoming().flatten() {
            if let Some(request) = read_request(stream)
                && heard.unbounded_send(request).is_err()
            {
                break;
            }
        }
    });
    let ready = args.ready.clone();
    Some(Start {
        request: resolve(args, None),
        incoming,
        sender,
        ready,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Args, String> {
        parse(args.iter().map(|arg| arg.to_string()), Path::new("/work"))
    }

    #[test]
    fn arguments() {
        let args = run(&["-n", "a.php:3", "/b"]).unwrap();
        assert!(args.new_window);
        assert_eq!(
            args.paths,
            [PathBuf::from("/work/a.php:3"), PathBuf::from("/b")]
        );
        assert!(run(&["--nope"]).unwrap_err().starts_with("editar: unknown"));
        assert!(run(&["-d", "a"]).is_err());
        assert_eq!(
            run(&["--", "-n"]).unwrap().paths,
            [PathBuf::from("/work/-n")]
        );
    }

    #[test]
    fn line_suffixes() {
        let request = resolve(run(&["a.php:3:7", "b"]).unwrap(), None);
        assert_eq!(request.files[0], ("/work/a.php".into(), Some(3), Some(7)));
        assert_eq!(request.files[1], ("/work/b".into(), None, None));
    }
}
