use std::{
    collections::HashMap,
    ffi::OsStr,
    io::{self, BufRead, BufReader, Write},
    path::Path,
    process::{Child, Stdio},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
};

use futures::channel::{
    mpsc::{UnboundedReceiver, unbounded},
    oneshot,
};
use serde_json::{Value, json};

pub const STOPPED: &str = "the process stopped";
const MAX_MESSAGE: usize = 256 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq)]
pub enum Framing {
    Header,
    Lines,
}

pub enum Incoming {
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    Notification {
        method: String,
        params: Value,
    },
    Closed(String),
}

type Reply = Result<Value, String>;
type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Reply>>>>;

struct Inner {
    out: mpsc::Sender<Value>,
    pending: Pending,
    next: AtomicU64,
    child: Mutex<Option<Child>>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Ok(Some(child)) = self.child.get_mut().map(Option::take) {
            crate::guard::stop(child);
        }
    }
}

#[derive(Clone)]
pub struct Rpc(Arc<Inner>);

pub struct WeakRpc(Weak<Inner>);

impl Rpc {
    pub fn downgrade(&self) -> WeakRpc {
        WeakRpc(Arc::downgrade(&self.0))
    }

    pub fn is(&self, other: &WeakRpc) -> bool {
        std::ptr::eq(Arc::as_ptr(&self.0), other.0.as_ptr())
    }

    pub fn pid(&self) -> Option<u32> {
        self.0.child.lock().ok()?.as_ref().map(Child::id)
    }

    pub fn spawn(
        command: &[impl AsRef<OsStr>],
        cwd: &Path,
        framing: Framing,
    ) -> io::Result<(Self, UnboundedReceiver<Incoming>)> {
        let command: Vec<&OsStr> = command.iter().map(AsRef::as_ref).collect();
        let skipped = command
            .first()
            .filter(|first| **first == "env")
            .map_or(0, |_| {
                1 + command[1..]
                    .iter()
                    .take_while(|part| part.to_string_lossy().contains('='))
                    .count()
            });
        let set = command[..skipped]
            .iter()
            .filter_map(|part| part.to_str()?.split_once('='));
        let (program, args) = command[skipped..]
            .split_first()
            .ok_or_else(|| io::Error::other("the command is empty"))?;
        let start = if framing == Framing::Header {
            crate::guard::gentle(program)
        } else {
            crate::guard::command(program)
        };
        let mut child = { start }
            .args(args)
            .current_dir(cwd)
            .envs(set)
            .env_remove("CLAUDECODE")
            .env_remove("CLAUDE_CODE_ENTRYPOINT")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut stdin = child.stdin.take().ok_or(io::ErrorKind::BrokenPipe)?;
        let stdout = child.stdout.take().ok_or(io::ErrorKind::BrokenPipe)?;
        let stderr = child.stderr.take().ok_or(io::ErrorKind::BrokenPipe)?;
        let (out, outgoing) = mpsc::channel::<Value>();
        let (events, incoming) = unbounded();
        let pending = Pending::default();

        thread::spawn(move || {
            for message in outgoing {
                let body = message.to_string();
                let sent = match framing {
                    Framing::Header => {
                        write!(stdin, "Content-Length: {}\r\n\r\n{body}", body.len())
                    }
                    Framing::Lines => writeln!(stdin, "{body}"),
                };
                if sent.and_then(|_| stdin.flush()).is_err() {
                    break;
                }
            }
        });
        let errors = thread::spawn(move || {
            let mut tail = String::new();
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if tail.len() > 4000 {
                    tail.clear();
                }
                tail.push_str(&line);
                tail.push('\n');
            }
            tail
        });
        let waiting = pending.clone();
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            while let Ok(message) = read(&mut reader, framing) {
                let Some(message) = message else { continue };
                let method = message["method"].as_str().map(str::to_string);
                let sent = match (method, message.get("id")) {
                    (Some(method), id) => {
                        let params = message.get("params").cloned().unwrap_or_default();
                        events.unbounded_send(match id {
                            Some(id) => Incoming::Request {
                                id: id.clone(),
                                method,
                                params,
                            },
                            None => Incoming::Notification { method, params },
                        })
                    }
                    (None, Some(id)) => {
                        let sender = id.as_u64().and_then(|id| waiting.lock().ok()?.remove(&id));
                        if let Some(sender) = sender {
                            let _ = sender.send(match message.get("error") {
                                Some(error) if !error.is_null() => Err(describe(error)),
                                _ => Ok(message.get("result").cloned().unwrap_or_default()),
                            });
                        }
                        Ok(())
                    }
                    _ => Ok(()),
                };
                if sent.is_err() {
                    break;
                }
            }
            if let Ok(mut waiting) = waiting.lock() {
                waiting.clear();
            }
            let _ = events.unbounded_send(Incoming::Closed(errors.join().unwrap_or_default()));
        });
        let inner = Inner {
            out,
            pending,
            next: AtomicU64::new(1),
            child: Mutex::new(Some(child)),
        };
        Ok((Self(Arc::new(inner)), incoming))
    }

    pub fn request(&self, method: &str, params: Value) -> impl Future<Output = Reply> + use<> {
        let id = self.0.next.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = oneshot::channel();
        if let Ok(mut pending) = self.0.pending.lock() {
            pending.insert(id, sender);
        }
        self.send(json!({ "id": id, "method": method, "params": params }));
        async move { receiver.await.unwrap_or_else(|_| Err(STOPPED.into())) }
    }

    pub fn notify(&self, method: &str, params: Value) {
        self.send(json!({ "method": method, "params": params }));
    }

    pub fn respond(&self, id: Value, reply: Reply) {
        self.send(match reply {
            Ok(result) => json!({ "id": id, "result": result }),
            Err(message) => json!({ "id": id, "error": { "code": -32603, "message": message } }),
        });
    }

    fn send(&self, mut message: Value) {
        message["jsonrpc"] = json!("2.0");
        let _ = self.0.out.send(message);
    }
}

fn describe(error: &Value) -> String {
    let message = error["message"].as_str().unwrap_or("unknown error");
    match &error["data"] {
        Value::String(data) => format!("{message}: {data}"),
        Value::Object(data) => match data.get("details").and_then(Value::as_str) {
            Some(details) => format!("{message}: {details}"),
            None => message.into(),
        },
        _ => message.into(),
    }
}

fn read(reader: &mut impl BufRead, framing: Framing) -> io::Result<Option<Value>> {
    let mut length = None;
    loop {
        let mut line = Vec::new();
        if reader.read_until(b'\n', &mut line)? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        if framing == Framing::Lines {
            return Ok(serde_json::from_slice(&line).ok());
        }
        let line = String::from_utf8_lossy(&line);
        let line = line.trim();
        match line.split_once(':') {
            Some((name, value)) if name.eq_ignore_ascii_case("content-length") => {
                length = value.trim().parse().ok();
            }
            _ if line.is_empty() && length.is_some() => break,
            _ => {}
        }
    }
    let length = length
        .filter(|length| *length <= MAX_MESSAGE)
        .ok_or(io::ErrorKind::InvalidData)?;
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    Ok(serde_json::from_slice(&body).ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::{StreamExt, executor::block_on};

    #[cfg(unix)]
    #[test]
    fn echo_process() {
        let script = r#"read -r line; echo '{"method":"hi","params":1}'; echo '{"id":1,"result":{"ok":true}}'; echo oops >&2"#;
        let (rpc, mut events) =
            Rpc::spawn(&["sh", "-c", script], Path::new("/"), Framing::Lines).unwrap();
        assert_eq!(block_on(rpc.request("x", Value::Null)).unwrap()["ok"], true);
        assert!(matches!(
            block_on(events.next()),
            Some(Incoming::Notification { .. })
        ));
        assert!(
            matches!(block_on(events.next()), Some(Incoming::Closed(tail)) if tail == "oops\n")
        );
        assert!(block_on(async {
            futures::select! {
                reply = Box::pin(futures::FutureExt::fuse(rpc.request("y", Value::Null))) => reply.is_err(),
                default => true,
            }
        }));
    }

    #[test]
    fn header_framing() {
        let mut input =
            io::Cursor::new(b"Content-Type: x\r\ncontent-length: 7\r\n\r\n{\"a\":1}".to_vec());
        assert_eq!(read(&mut input, Framing::Header).unwrap().unwrap()["a"], 1);
    }
}
