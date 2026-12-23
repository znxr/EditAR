use std::{
    collections::{HashMap, HashSet},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    process::{Child, Stdio},
    sync::{
        LazyLock, Mutex, RwLock,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::{Duration, Instant, UNIX_EPOCH},
};

use gpui::{Context, PromptLevel, Window};
use ignore::gitignore::Gitignore;
use serde_json::{Value, json};
use ui::prelude::*;

use crate::{
    avatar::encode,
    docker, git,
    language::lsp::{self, SERVERS},
    os,
    palette::Item as Entry,
    search, settings,
    workspace::Workspace,
};

const FLAG: &str = "--there";
const MARK: &str = "\u{1}editar\n";
const END: &str = "\u{1}end\n";
const LARGE: u64 = 5_000_000;
const STATES: &str = "HEAD MERGE_HEAD CHERRY_PICK_HEAD REVERT_HEAD index";
const STAT: &str = "if stat -c %Y . >/dev/null 2>&1; then set -- -c '%f %Y %s %n'; else set -- -f '%Xp %m %z %N'; fi";
const FIND: &str = "find_it() { at=$(command -v \"$1\") || return 1; [ \"$1\" != rust-analyzer ] || [ ! -e \"${at%/*}/rustup\" ] || at=$(rustup which \"$1\" 2>/dev/null); }";
const LIST: &str = "if git rev-parse --git-dir >/dev/null 2>&1; then git ls-files -co --exclude-standard -z; for f in $STATES; do if [ -f \".git/$f\" ]; then printf '.git/%s\\0' \"$f\"; fi; done; else find . -name node_modules -prune -o -name .git -prune -o -type f -print0; fi | xargs -0 stat \"$@\" -- 2>/dev/null";

pub static HURRY: AtomicBool = AtomicBool::new(false);
static TURN: Mutex<()> = Mutex::new(());
static THERE: LazyLock<RwLock<HashSet<String>>> = LazyLock::new(Default::default);

type Stat = (i64, u64);

#[derive(Clone, PartialEq, Debug)]
pub struct Place {
    host: String,
    container: bool,
    path: String,
    local: PathBuf,
    programs: Vec<String>,
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct Known {
    there: Option<Stat>,
    here: Option<Stat>,
}

pub struct Far {
    pub label: String,
    pub issue: Option<String>,
    _task: gpui::Task<()>,
}

type Manifest = HashMap<String, Known>;

fn store() -> PathBuf {
    let folder = settings::data_dir().join("remote");
    os::real(&folder).unwrap_or(folder)
}

fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

fn safe(name: &str) -> bool {
    let path = Path::new(name);
    let git = name.strip_prefix(".git/");
    !name.is_empty()
        && !name.ends_with('/')
        && !name.contains(['\n', '\r', '\0'])
        && !(cfg!(windows) && name.contains(['\\', ':', '*', '?', '"', '<', '>', '|']))
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
        && match git {
            Some(state) => STATES.split(' ').any(|known| known == state),
            None => !name
                .split('/')
                .any(|part| part.eq_ignore_ascii_case(".git")),
        }
}

fn stat(path: &Path) -> Option<Stat> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    let time = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    meta.is_file()
        .then_some((time.as_nanos() as i64, meta.len()))
}

fn listed(text: &str) -> HashMap<String, Stat> {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.splitn(4, ' ');
            let regular = parts.next()?.starts_with('8');
            let found = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
            let name = parts.next()?;
            let name = name.strip_prefix("./").unwrap_or(name);
            (regular && found.1 < LARGE && safe(name)).then(|| (name.to_string(), found))
        })
        .collect()
}

fn untar(mut data: &[u8], mut each: impl FnMut(&str, i64, &[u8])) {
    let text = |bytes: &[u8]| {
        let end = bytes.iter().position(|byte| *byte == 0);
        String::from_utf8_lossy(&bytes[..end.unwrap_or(bytes.len())]).into_owned()
    };
    let number = |bytes: &[u8]| {
        if bytes[0] & 0x80 != 0 {
            let start = (bytes[0] & 0x7f) as u64;
            return bytes[1..]
                .iter()
                .fold(start, |all, byte| all << 8 | *byte as u64);
        }
        u64::from_str_radix(text(bytes).trim(), 8).unwrap_or(0)
    };
    let mut long = None;
    while let Some(head) = data.get(..512) {
        data = &data[512..];
        if head[0] == 0 {
            continue;
        }
        let size = number(&head[124..136]) as usize;
        let Some(body) = data.get(..size) else {
            return;
        };
        data = data.get(size.div_ceil(512) * 512..).unwrap_or_default();
        match head[156] {
            b'L' => long = Some(text(body)),
            b'x' => {
                let all = String::from_utf8_lossy(body);
                long = all.lines().find_map(|line| {
                    Some(line.split_once(' ')?.1.strip_prefix("path=")?.to_string())
                });
            }
            b'0' | 0 => {
                let (name, folder) = (text(&head[..100]), text(&head[345..500]));
                let short = if &head[257..263] == b"ustar\0" && !folder.is_empty() {
                    format!("{folder}/{name}")
                } else {
                    name
                };
                let name = long.take().unwrap_or(short);
                let name = name.strip_prefix("./").unwrap_or(&name);
                each(name, number(&head[136..148]) as i64, body);
            }
            _ => long = None,
        }
    }
}

fn swap(held: &mut Vec<u8>, pairs: &[(Vec<u8>, Vec<u8>)], done: bool) -> Vec<u8> {
    let mut out = Vec::new();
    let mut at = 0;
    'next: while at < held.len() {
        let rest = &held[at..];
        for (from, to) in pairs {
            if rest.starts_with(from) {
                out.extend(to);
                at += from.len();
                continue 'next;
            }
            if !done && from.starts_with(rest) {
                break 'next;
            }
        }
        out.push(held[at]);
        at += 1;
    }
    held.drain(..at);
    out
}

fn pump(mut from: impl Read, mut to: impl Write, pairs: &[(Vec<u8>, Vec<u8>)], mut held: Vec<u8>) {
    let mut bytes = [0; 32 * 1024];
    let mut framed = None;
    let mut done = false;
    loop {
        let known = *framed.get_or_insert_with(|| held.starts_with(b"Content-Length:"));
        if known {
            while let Some(head) = held.windows(4).position(|part| part == b"\r\n\r\n") {
                let text = String::from_utf8_lossy(&held[..head]).into_owned();
                let size = text
                    .lines()
                    .find_map(|line| line.strip_prefix("Content-Length:")?.trim().parse().ok())
                    .unwrap_or(0);
                if held.len() < head + 4 + size {
                    break;
                }
                let mut body = held[head + 4..head + 4 + size].to_vec();
                held.drain(..head + 4 + size);
                let mut body = swap(&mut body, pairs, true);
                if body.len() < 100_000 && body.windows(12).any(|part| part == b"\"initialize\"") {
                    let mut value: Value = serde_json::from_slice(&body).unwrap_or_default();
                    if value["params"]["processId"].is_number() {
                        value["params"]["processId"] = Value::Null;
                        body = value.to_string().into_bytes();
                    }
                }
                let sent = write!(to, "Content-Length: {}\r\n\r\n", body.len());
                if sent.and_then(|_| to.write_all(&body)).is_err() {
                    return;
                }
            }
        } else if to.write_all(&swap(&mut held, pairs, done)).is_err() {
            return;
        }
        if to.flush().is_err() || done {
            return;
        }
        match from.read(&mut bytes) {
            Ok(count) if count > 0 => held.extend(&bytes[..count]),
            _ => done = true,
        }
        if held.len() < 15 && !done && b"Content-Length:".starts_with(&held) {
            framed = None;
            while held.len() < 15 && b"Content-Length:".starts_with(&held) {
                match from.read(&mut bytes) {
                    Ok(count) if count > 0 => held.extend(&bytes[..count]),
                    _ => {
                        done = true;
                        break;
                    }
                }
            }
        }
    }
}

fn until_mark(from: &mut impl Read) -> Option<Vec<u8>> {
    let mut seen = Vec::new();
    let mut byte = [0; 1];
    while from.read(&mut byte).ok()? == 1 {
        seen.push(byte[0]);
        if seen.ends_with(MARK.as_bytes()) {
            return Some(seen);
        }
    }
    None
}

impl Place {
    fn at(name: &str) -> Option<Self> {
        let text = std::fs::read_to_string(store().join(format!("{name}.json"))).ok()?;
        let value: Value = serde_json::from_str(&text).ok()?;
        let mut place = Self {
            host: value["host"].as_str()?.into(),
            container: value["container"] == true,
            path: value["path"].as_str()?.into(),
            local: PathBuf::new(),
            programs: lsp::strings(&value["programs"]).unwrap_or_default(),
        };
        place.local = place.mirror(name);
        Some(place)
    }

    pub fn of(path: &Path) -> Option<Self> {
        if cfg!(test) {
            return None;
        }
        let inside = path.strip_prefix(store()).ok()?;
        let Component::Normal(name) = inside.components().next()? else {
            return None;
        };
        Self::at(name.to_str()?).filter(|place| path.starts_with(&place.local))
    }

    fn mirror(&self, name: &str) -> PathBuf {
        let last = self.path.rsplit('/').find(|part| !part.is_empty());
        store().join(name).join(last.unwrap_or("root"))
    }

    fn slug(&self) -> String {
        let text = format!("{} {} {}", self.container, self.host, self.path);
        let sum = text.bytes().fold(0xcbf29ce484222325u64, |sum, byte| {
            (sum ^ byte as u64).wrapping_mul(0x100000001b3)
        });
        let clean = |c: char| if c.is_ascii_alphanumeric() { c } else { '-' };
        let host: String = self.host.chars().take(30).map(clean).collect();
        format!("{host}-{sum:016x}")
    }

    fn manifest_file(&self) -> PathBuf {
        store().join(format!("{}.files", self.slug()))
    }

    fn manifest(&self) -> Manifest {
        let text = std::fs::read(self.manifest_file()).unwrap_or_default();
        let all: Value = serde_json::from_slice(&text).unwrap_or_default();
        let pair = |value: &Value| Some((value[0].as_i64()?, value[1].as_u64()?));
        let all = all.as_object().into_iter().flatten();
        all.map(|(name, value)| {
            let known = Known {
                there: pair(&value[0]),
                here: pair(&value[1]),
            };
            (name.clone(), known)
        })
        .collect()
    }

    fn keep(&self, manifest: &Manifest) -> Result<(), String> {
        let (file, fresh) = (
            self.manifest_file(),
            self.manifest_file().with_extension("new"),
        );
        let all: serde_json::Map<_, _> = manifest
            .iter()
            .map(|(name, known)| (name.clone(), json!([known.there, known.here])))
            .collect();
        std::fs::write(&fresh, Value::Object(all).to_string())
            .and_then(|_| std::fs::rename(&fresh, &file))
            .map_err(|error| error.to_string())
    }

    pub fn label(&self) -> String {
        self.host.trim_start_matches("ssh://").to_string()
    }

    fn wire(&self, tty: bool, script: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut add = |parts: &[&str]| out.extend(parts.iter().map(|part| part.to_string()));
        if self.container {
            add(&["docker", "exec", if tty { "-it" } else { "-i" }, &self.host]);
            add(&["sh", "-c", script]);
            return out;
        }
        add(&["ssh", if tty { "-t" } else { "-T" }, "-C"]);
        add(&["-o", "ServerAliveInterval=15", "-o", "ConnectTimeout=15"]);
        if !tty {
            add(&["-o", "BatchMode=yes"]);
        }
        if cfg!(unix) {
            let socket = settings::cache_dir().join("ssh-%C");
            add(&["-o", "ControlMaster=auto", "-o", "ControlPersist=600"]);
            add(&["-o", &format!("ControlPath={}", socket.display())]);
        }
        add(&["--", &self.host, &format!("exec sh -lc {}", quote(script))]);
        out
    }

    fn start(&self, script: &str) -> std::io::Result<Child> {
        let wire = self.wire(false, script);
        os::command(&wire[0])
            .args(&wire[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
    }

    fn ask(&self, script: &str, input: &[u8]) -> Result<Vec<u8>, String> {
        let script = format!("printf '\\001editar\\n'; {script}");
        let mut child = self.start(&script).map_err(|error| {
            format!("{}: {error}", if self.container { "docker" } else { "ssh" })
        })?;
        let mut stdin = child.stdin.take().expect("a pipe");
        let input = input.to_vec();
        let writer = std::thread::spawn(move || stdin.write_all(&input));
        let output = child
            .wait_with_output()
            .map_err(|error| error.to_string())?;
        writer.join().ok();
        let all = output.stdout;
        let mark = MARK.as_bytes();
        let start = all.windows(mark.len()).position(|part| part == mark);
        match start {
            Some(at) if output.status.success() => Ok(all[at + mark.len()..].to_vec()),
            _ => {
                let text = String::from_utf8_lossy(&output.stderr);
                let line = text.lines().rfind(|line| !line.trim().is_empty());
                Err(line.unwrap_or("The connection was lost").trim().to_string())
            }
        }
    }

    fn list(&self) -> Result<HashMap<String, Stat>, String> {
        let list = LIST.replace("$STATES", STATES);
        let script = format!(
            "cd {} || exit 9; {STAT}; {list}; printf '\\001end\\n'",
            quote(&self.path)
        );
        let found = self.ask(&script, b"")?;
        let text = String::from_utf8_lossy(&found);
        let whole = text.strip_suffix(END).ok_or("The connection was lost")?;
        Ok(listed(whole))
    }

    fn bring(&self, names: &[String], manifest: &mut Manifest) -> Result<(), String> {
        let input: Vec<u8> = names
            .iter()
            .flat_map(|name| format!("./{name}\0").into_bytes())
            .collect();
        let script = format!("cd {} && xargs -0 tar -cf -", quote(&self.path));
        let data = self.ask(&script, &input)?;
        let wanted: HashSet<_> = names.iter().map(String::as_str).collect();
        let mut issue = None;
        untar(&data, |name, time, body| {
            if !wanted.contains(name) {
                return;
            }
            let path = self.local.join(name);
            let parent = path.parent().unwrap_or(&self.local);
            let done = std::fs::create_dir_all(parent).and_then(|_| {
                if std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_symlink()) {
                    std::fs::remove_file(&path)?;
                }
                std::fs::write(&path, body)
            });
            if let Err(error) = done {
                issue = Some(format!("{name}: {error}"));
                return;
            }
            let known = Known {
                there: Some((time, body.len() as u64)),
                here: stat(&path),
            };
            manifest.insert(name.to_string(), known);
        });
        issue.map_or(Ok(()), Err)
    }

    fn send(&self, name: &str, manifest: &mut Manifest) -> Result<bool, String> {
        let path = self.local.join(name);
        let here = stat(&path);
        let known = manifest.get(name).copied().unwrap_or_default();
        let had = known
            .there
            .map_or("-".into(), |(time, size)| format!("{time} {size}"));
        let head = format!(
            "cd {} || exit 9; f={}; {STAT}; s() {{ stat \"$@\" -- \"$f\" 2>/dev/null | cut -d' ' -f2,3; }}; h=$(s \"$@\"); [ \"${{h:--}}\" = '{had}' ] || {{ echo changed; exit 0; }}",
            quote(&self.path),
            quote(&format!("./{name}")),
        );
        let answer = if here.is_some() {
            let body = std::fs::read(&path).map_err(|error| format!("{name}: {error}"))?;
            let script = format!(
                "{head}; mkdir -p \"$(dirname \"$f\")\" || exit 8; t=\"$f.editar-$$\"; cat > \"$t\"; [ \"$(($(wc -c < \"$t\")))\" = {} ] || {{ rm -f \"$t\"; exit 8; }}; cat \"$t\" > \"$f\" || exit 8; rm -f \"$t\"; s \"$@\"",
                body.len()
            );
            self.ask(&script, &body)?
        } else {
            self.ask(&format!("{head}; rm -f \"$f\"; echo gone"), b"")?
        };
        let answer = String::from_utf8_lossy(&answer);
        let answer = answer.trim();
        if answer == "changed" {
            return Ok(false);
        }
        if answer == "gone" {
            manifest.remove(name);
            return Ok(true);
        }
        let there = answer
            .split_once(' ')
            .and_then(|(time, size)| Some((time.parse().ok()?, size.parse().ok()?)));
        let there = there.ok_or_else(|| format!("{name} was not saved there"))?;
        manifest.insert(
            name.to_string(),
            Known {
                there: Some(there),
                here,
            },
        );
        Ok(true)
    }

    fn mine(&self, manifest: &Manifest) -> Vec<String> {
        let mut out: Vec<_> = manifest
            .iter()
            .filter(|(name, known)| {
                !name.starts_with(".git/") && stat(&self.local.join(name)) != known.here
            })
            .map(|(name, _)| name.clone())
            .collect();
        for entry in search::walker(&self.local, Gitignore::empty())
            .build()
            .flatten()
        {
            let name = entry.path().strip_prefix(&self.local).ok();
            let Some(name) = name.map(os::slashed) else {
                continue;
            };
            let file = entry.file_type().is_some_and(|kind| kind.is_file());
            if file && !manifest.contains_key(&name) && safe(&name) {
                out.push(name);
            }
        }
        out
    }

    fn round(&self) -> Result<Vec<String>, String> {
        let _turn = TURN.lock().map_err(|error| error.to_string())?;
        if !self.local.is_dir() {
            return Err("The local copy is gone. Open the folder again.".into());
        }
        let mut manifest = self.manifest();
        let mut conflicts = Vec::new();
        let there = self.list()?;
        let mine: HashSet<_> = self.mine(&manifest).into_iter().collect();
        let moved = |name: &String| {
            manifest.get(name).and_then(|known| known.there) != there.get(name).copied()
        };
        let theirs: HashSet<_> = there
            .keys()
            .chain(manifest.keys())
            .filter(|name| moved(name))
            .cloned()
            .collect();
        let large =
            |name: &String| stat(&self.local.join(name)).is_some_and(|(_, size)| size >= LARGE);
        let result = (|| {
            for name in mine.iter().filter(|name| !large(name)) {
                if theirs.contains(name) || !self.send(name, &mut manifest)? {
                    conflicts.push(name.clone());
                }
            }
            let (come, gone): (Vec<_>, Vec<_>) = theirs
                .iter()
                .filter(|name| !mine.contains(*name))
                .cloned()
                .partition(|name| there.contains_key(name));
            for name in &gone {
                std::fs::remove_file(self.local.join(name)).ok();
                manifest.remove(name);
            }
            let (index, come): (Vec<_>, Vec<_>) =
                come.into_iter().partition(|name| name == ".git/index");
            for name in &index {
                let there = there.get(name).copied();
                manifest.insert(name.clone(), Known { there, here: None });
            }
            for part in come.chunks(500) {
                self.bring(part, &mut manifest)?;
            }
            if !(theirs.is_empty() && mine.is_empty()) {
                let folder = self.local.join(".git");
                if folder.is_dir() {
                    std::fs::write(folder.join("editar"), "").ok();
                }
            }
            Ok(())
        })();
        self.keep(&manifest)?;
        result.map(|_| conflicts)
    }

    fn settle(&self, name: &str, mine: bool) -> Result<(), String> {
        let _turn = TURN.lock().map_err(|error| error.to_string())?;
        let mut manifest = self.manifest();
        let there = self.list()?.get(name).copied();
        let here = stat(&self.local.join(name));
        let known = manifest.entry(name.to_string()).or_default();
        if mine {
            known.there = there;
            known.here = None;
            if here.is_none() {
                known.here = Some((0, 0));
            }
        } else {
            known.there = there.is_none().then_some((0, 0));
            known.here = here;
        }
        HURRY.store(true, Relaxed);
        self.keep(&manifest)
    }

    fn wait(&self) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(3) && !self.mine(&self.manifest()).is_empty() {
            std::thread::sleep(Duration::from_millis(60));
        }
    }

    fn open(target: &str, container: bool) -> Result<Self, String> {
        let (host, path) = if container {
            target.split_once(':')
        } else if let Some(rest) = target.strip_prefix("ssh://") {
            rest.find('/').map(|at| target.split_at(at + 6))
        } else {
            target.split_once(':')
        }
        .unwrap_or((target, ""));
        let (host, path) = (host.trim(), path.trim());
        if host.is_empty() || host.starts_with('-') || host.contains(char::is_whitespace) {
            return Err("Write it like user@host:/folder".into());
        }
        let mut place = Self {
            host: host.into(),
            container,
            path: String::new(),
            local: PathBuf::new(),
            programs: Vec::new(),
        };
        let folder = match path.strip_prefix('~').unwrap_or(path) {
            rest if path.starts_with('~') || path.is_empty() => {
                format!("\"$HOME\"/{}", quote(rest.trim_start_matches('/')))
            }
            _ => quote(path),
        };
        let programs: Vec<_> = SERVERS.iter().map(|server| server.command[0]).collect();
        let found = place.ask(
            &format!(
                "cd {folder} && pwd -P && {FIND}; for p in {}; do if find_it \"$p\"; then echo \"$p\"; fi; done",
                programs.join(" ")
            ),
            b"",
        )?;
        let text = String::from_utf8_lossy(&found).into_owned();
        let mut lines = text.lines().map(str::to_string);
        place.path = lines
            .next()
            .filter(|path| path.starts_with('/'))
            .ok_or("That folder was not found")?;
        if place.path == "/" {
            return Err("Choose a folder, not the whole disk".into());
        }
        place.programs = lines.collect();
        let name = place.slug();
        std::fs::create_dir_all(store().join(&name)).map_err(|error| error.to_string())?;
        os::private(&store());
        place.local = place.mirror(&name);
        std::fs::create_dir_all(&place.local).map_err(|error| error.to_string())?;
        let text = json!({ "host": place.host, "container": container, "path": place.path, "programs": place.programs });
        std::fs::write(store().join(format!("{name}.json")), text.to_string())
            .map_err(|error| error.to_string())?;
        place.round()?;
        Ok(place)
    }

    fn pairs(&self) -> Vec<(Vec<u8>, Vec<u8>)> {
        let plain = self.local.to_string_lossy().into_owned();
        let far: Vec<_> = self.path.split('/').map(encode).collect();
        let mut out = vec![(lsp::uri(&self.local), format!("file://{}", far.join("/")))];
        if cfg!(windows) {
            out.push((plain.replace('\\', "\\\\"), self.path.clone()));
            out.push((os::slashed(&self.local), self.path.clone()));
        }
        out.push((plain, self.path.clone()));
        out.into_iter()
            .map(|(here, there)| (here.into_bytes(), there.into_bytes()))
            .collect()
    }

    fn there(&self, text: &str) -> String {
        let own = self.local.to_string_lossy();
        if cfg!(windows) && text.contains(&*own) {
            return text.replace(&*own, &self.path).replace('\\', "/");
        }
        text.replace(&*own, &self.path)
    }

    pub fn terminal(&self, cwd: &Path, command: Option<String>) -> (Vec<String>, Option<String>) {
        let folder = quote(&self.there(&cwd.to_string_lossy()));
        let login = if self.container { "" } else { " -l" };
        let script = format!("cd {folder} 2>/dev/null; exec \"${{SHELL:-sh}}\"{login}");
        (
            self.wire(true, &script),
            command.map(|text| self.there(&text)),
        )
    }
}

pub fn has(program: &str) -> bool {
    THERE.read().is_ok_and(|known| known.contains(program))
}

pub fn wrap(
    program: std::ffi::OsString,
    args: Vec<std::ffi::OsString>,
) -> (std::ffi::OsString, Vec<std::ffi::OsString>) {
    let inside = std::env::var_os("EDITAR_HERE").is_none()
        && std::env::current_dir().is_ok_and(|cwd| Place::of(&cwd).is_some());
    let own = std::env::current_exe().ok().filter(|_| inside);
    let Some(own) = own else {
        return (program, args);
    };
    let start = [FLAG.into(), program];
    (own.into(), start.into_iter().chain(args).collect())
}

pub fn run_there() {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_none_or(|first| first != FLAG) {
        return;
    }
    let program = args.next().unwrap_or_default();
    let args: Vec<_> = args.collect();
    let cwd = std::env::current_dir().unwrap_or_default();
    let code = match Place::of(&cwd) {
        Some(place) => there(&place, &cwd, &program.to_string_lossy(), &args),
        None => here(&program, &args),
    };
    std::process::exit(code);
}

fn here(program: &std::ffi::OsStr, args: &[std::ffi::OsString]) -> i32 {
    match os::command(program).args(args).status() {
        Ok(status) => status.code().unwrap_or(143),
        Err(error) => {
            eprintln!("{}: {error}", program.to_string_lossy());
            127
        }
    }
}

fn there(place: &Place, cwd: &Path, program: &str, args: &[std::ffi::OsString]) -> i32 {
    place.wait();
    let name = Path::new(program)
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy();
    let mut line = String::new();
    for arg in args {
        line.push(' ');
        line.push_str(&quote(&place.there(&arg.to_string_lossy())));
    }
    let set: String = std::env::vars()
        .filter(|(name, value)| {
            name.starts_with("GIT_") && !name.contains("ASKPASS") && !Path::new(value).is_absolute()
        })
        .map(|(name, value)| format!("export {name}={}; ", quote(&value)))
        .collect();
    let script = format!(
        "{FIND}; find_it {} || exit 113; cd {} || exit 9; {set}printf '\\001editar\\n'; exec \"$at\"{line}",
        quote(&name),
        quote(&place.there(&cwd.to_string_lossy())),
    );
    let mut child = match place.start(&script) {
        Ok(child) => child,
        Err(error) => {
            eprintln!("{error}");
            return 127;
        }
    };
    let (mut stdin, mut stdout, stderr) = (
        child.stdin.take().expect("a pipe"),
        child.stdout.take().expect("a pipe"),
        child.stderr.take().expect("a pipe"),
    );
    let out = place.pairs();
    let back: Vec<_> = out
        .iter()
        .map(|(here, there)| (there.clone(), here.clone()))
        .collect();
    let errors = std::thread::spawn({
        let back = back.clone();
        move || pump(stderr, std::io::stderr(), &back, Vec::new())
    });
    if until_mark(&mut stdout).is_none() {
        let code = child
            .wait()
            .ok()
            .and_then(|status| status.code())
            .unwrap_or(255);
        errors.join().ok();
        if code == 113 {
            return here(program.as_ref(), args);
        }
        return code;
    }
    std::thread::spawn(move || {
        let mut input = std::io::stdin();
        let mut first = [0; 4096];
        let count = input.read(&mut first).unwrap_or(0);
        if count > 0 {
            pump(input, &mut stdin, &out, first[..count].to_vec());
        }
    });
    let mut first = [0; 4096];
    let count = stdout.read(&mut first).unwrap_or(0);
    if count > 0 {
        pump(stdout, std::io::stdout(), &back, first[..count].to_vec());
    }
    errors.join().ok();
    child
        .wait()
        .ok()
        .and_then(|status| status.code())
        .unwrap_or(143)
}

fn hosts() -> Vec<String> {
    let text = std::fs::read_to_string(os::home().join(".ssh/config")).unwrap_or_default();
    text.lines()
        .filter_map(|line| {
            let (key, names) = line.trim().split_once([' ', '\t', '='])?;
            key.eq_ignore_ascii_case("host").then_some(names)
        })
        .flat_map(str::split_whitespace)
        .filter(|name| !name.contains(['*', '?', '!', '"']))
        .map(str::to_string)
        .collect()
}

impl Workspace {
    pub fn pick_remote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let docker = docker::enabled(cx);
        let work = git::query(cx, move || docker.then(docker::names).unwrap_or_default());
        cx.spawn_in(window, async move |this, cx| {
            let found = work.await;
            this.update_in(cx, |this, window, cx| this.show_remotes(found, window, cx))
                .ok();
        })
        .detach();
    }

    fn show_remotes(
        &mut self,
        containers: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut entries: Vec<_> = std::fs::read_dir(store())
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                Place::at(entry.path().file_name()?.to_str()?.strip_suffix(".json")?)
            })
            .map(|place| {
                let target = format!("{}:{}", place.host, place.path);
                let target = if place.host.starts_with("ssh://") {
                    format!("{}{}", place.host, place.path)
                } else {
                    target
                };
                let icon = if place.container {
                    IconName::Layers
                } else {
                    IconName::Server
                };
                Entry::new(
                    icon,
                    place.path.clone(),
                    place.label(),
                    move |this, window, cx| {
                        this.open_remote(target.clone(), place.container, window, cx)
                    },
                )
            })
            .collect();
        entries.push(Entry::new(
            IconName::Plus,
            "Another computer over SSH…",
            "user@host:/folder",
            |this, window, cx| this.ask_remote("", false, window, cx),
        ));
        entries.extend(hosts().into_iter().map(|host| {
            Entry::new(
                IconName::Server,
                host.clone(),
                "From your SSH settings",
                move |this, window, cx| this.ask_remote(&format!("{host}:~/"), false, window, cx),
            )
        }));
        entries.extend(containers.into_iter().map(|name| {
            Entry::new(
                IconName::Layers,
                name.clone(),
                "Container that is running",
                move |this, window, cx| this.ask_remote(&format!("{name}:/"), true, window, cx),
            )
        }));
        self.pick(
            "Open a folder of which computer?".into(),
            entries,
            window,
            cx,
        );
    }

    fn ask_remote(
        &mut self,
        text: &str,
        container: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let label = if container {
            "container:/folder"
        } else {
            "user@host:/folder"
        };
        self.ask(label, text, window, cx, move |target, this, window, cx| {
            this.open_remote(target, container, window, cx)
        });
    }

    fn open_remote(
        &mut self,
        target: String,
        container: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toast(format!("Copying {target}…"), false, cx);
        let wanted = target.clone();
        let work = git::query(cx, move || Place::open(&wanted, container));
        cx.spawn_in(window, async move |this, cx| {
            let done = work.await;
            this.update_in(cx, |this, window, cx| match done {
                Ok(place) => this.switch(Some(place.local), window, cx),
                Err(error) => this.remote_failed(target, container, error, window, cx),
            })
            .ok();
        })
        .detach();
    }

    fn remote_failed(
        &mut self,
        target: String,
        container: bool,
        error: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let login = !container
            && ["denied", "verification", "authentic"]
                .iter()
                .any(|word| error.contains(word));
        if !login {
            return self.toast(error, true, cx);
        }
        let host = match target.strip_prefix("ssh://") {
            Some(rest) => format!("ssh://{}", rest.split('/').next().unwrap_or_default()),
            None => target.split(':').next().unwrap_or_default().to_string(),
        };
        let answer = window.prompt(
            PromptLevel::Info,
            &format!("{host} needs you to sign in"),
            Some(&format!("{error}\n\nSign in from a terminal, where you check the identity of the computer and type the password. EditAR never sees it. Then open the folder again.")),
            &["Open the terminal", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            let place = Place {
                host: host.clone(),
                container,
                path: String::new(),
                local: PathBuf::new(),
                programs: Vec::new(),
            };
            let line = place.wire(true, "echo Signed in. Open the folder again in EditAR.");
            let line: Vec<_> = line
                .iter()
                .map(|part| crate::actions::quote(part))
                .collect();
            this.update_in(cx, |this, window, cx| {
                this.run_in_terminal(Some(host), line.join(" "), Some(os::home()), window, cx)
            })
            .ok();
        })
        .detach();
    }

    pub fn follow_remote(
        &self,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Far> {
        let place = Place::of(root)?;
        if let Ok(mut known) = THERE.write() {
            known.extend(place.programs.clone());
        }
        let label = place.label();
        let task = cx.spawn_in(window, async move |this, cx| {
            let mut last: Option<Instant> = None;
            loop {
                let active = cx.update(|window, _| window.is_window_active()).unwrap_or(false);
                let pause = Duration::from_secs(if active { 3 } else { 20 });
                if HURRY.swap(false, Relaxed) || last.is_none_or(|last| last.elapsed() > pause) {
                    let own = place.clone();
                    let done = cx.background_spawn(async move { own.round() }).await;
                    last = Some(Instant::now());
                    let conflicts = match done {
                        Ok(conflicts) => {
                            this.update(cx, |this, cx| this.remote_state(&place.local, None, cx)).ok();
                            conflicts
                        }
                        Err(error) => {
                            let told = this.update(cx, |this, cx| this.remote_state(&place.local, Some(error), cx));
                            if told.is_err() {
                                return;
                            }
                            Vec::new()
                        }
                    };
                    for name in conflicts {
                        let answer = cx.update(|window, cx| {
                            window.prompt(
                                PromptLevel::Warning,
                                &format!("{name} changed in both places"),
                                Some(&format!("Someone or something changed it in {} while you changed it here. Only one can stay.", place.label())),
                                &["Keep mine", "Take theirs", "Later"],
                                cx,
                            )
                        });
                        let Ok(answer) = answer else {
                            return;
                        };
                        let answer = answer.await.unwrap_or(2);
                        if answer == 2 {
                            cx.background_executor().timer(Duration::from_secs(60)).await;
                            continue;
                        }
                        let own = place.clone();
                        let work = cx.background_spawn(async move { own.settle(&name, answer == 0) });
                        if let Err(error) = work.await {
                            this.update(cx, |this, cx| this.toast(error, true, cx)).ok();
                        }
                    }
                }
                cx.background_executor().timer(Duration::from_millis(150)).await;
                if this.upgrade().is_none() {
                    return;
                }
            }
        });
        Some(Far {
            label,
            issue: None,
            _task: task,
        })
    }

    fn remote_state(&mut self, root: &Path, issue: Option<String>, cx: &mut Context<Self>) {
        let Some(far) = self.far_at(root) else {
            return;
        };
        let label = &far.label;
        if far.issue == issue {
            return;
        }
        let text = match &issue {
            Some(error) => {
                format!("{label}: {error}. Your changes stay here and are sent when it is back.")
            }
            None => format!("{label} is back"),
        };
        let failed = issue.is_some();
        far.issue = issue;
        if !failed {
            self.restart_servers(root, cx);
        }
        self.toast(text, failed, cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swaps_paths_in_streams() {
        let pairs = [(b"/here/a".to_vec(), b"/srv".to_vec())];
        let through = |text: &str| {
            let mut out = Vec::new();
            pump(text.as_bytes(), &mut out, &pairs, Vec::new());
            String::from_utf8(out).unwrap()
        };
        assert_eq!(
            through("x /here/a/b /here/c /here/"),
            "x /srv/b /here/c /here/"
        );
        let mut held = b"see /her".to_vec();
        assert_eq!(
            (swap(&mut held, &pairs, false), held),
            (b"see ".to_vec(), b"/her".to_vec())
        );
        let mut out = Vec::new();
        let body = r#"{"method":"initialize","params":{"processId":7,"root":"/here/a"}}"#;
        let first = format!("Content-Length: {}\r\n\r\n{body}", body.len());
        pump(&b""[..], &mut out, &pairs, first.into_bytes());
        let out = String::from_utf8(out).unwrap();
        let (head, body) = out.split_once("\r\n\r\n").unwrap();
        assert_eq!(head, format!("Content-Length: {}", body.len()));
        assert!(body.contains(r#""processId":null"#) && body.contains(r#""root":"/srv""#));
    }

    #[test]
    fn never_writes_outside() {
        for bad in [
            "../a",
            "/etc/x",
            "a/../../b",
            ".git/hooks/pre-commit",
            "a/.git/config",
            "",
            "a/",
            ".GIT/config",
        ] {
            assert!(!safe(bad), "{bad}");
        }
        assert!(safe("src/a b.rs") && safe(".git/HEAD") && safe(".gitignore"));
        let found =
            listed("81a4 10 5 ./src/a b.rs\na1ff 10 5 link\n81a4 1 9000000 big\n81a4 1 1 ../x\n");
        assert_eq!(found, HashMap::from([("src/a b.rs".to_string(), (10, 5))]));
    }

    #[test]
    fn copies_both_ways() {
        if cfg!(windows) {
            return;
        }
        let root = std::env::temp_dir().join(format!("editar-remote-{}", std::process::id()));
        let far = root.join("far");
        std::fs::create_dir_all(far.join("src")).unwrap();
        let long = format!("src/{}.txt", "n".repeat(140));
        std::fs::write(far.join("a.txt"), "one").unwrap();
        std::fs::write(far.join(&long), "long").unwrap();
        let data = os::command("tar")
            .args(["-cf", "-", "./a.txt"])
            .arg(format!("./{long}"))
            .current_dir(&far)
            .output()
            .unwrap();
        let mut seen = Vec::new();
        untar(&data.stdout, |name, _, body| {
            seen.push((name.to_string(), body.to_vec()))
        });
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(
            seen,
            [
                ("a.txt".to_string(), b"one".to_vec()),
                (long, b"long".to_vec())
            ]
        );
    }
}
