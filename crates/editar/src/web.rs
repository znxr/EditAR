use std::{io::Write, path::Path, process::Stdio};

use gpui::{App, Task};
use serde_json::Value;

pub struct Answer {
    pub status: u16,
    pub head: String,
    pub body: String,
}

impl Answer {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body)
            .or_else(|_| {
                let mut events = self
                    .body
                    .lines()
                    .filter_map(|line| line.strip_prefix("data:"));
                serde_json::from_str(events.next_back().unwrap_or_default())
            })
            .unwrap_or_default()
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.head
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.trim())
    }
}

fn config(method: &str, url: &str, headers: &[(String, String)], body: Option<&Value>) -> String {
    let body = body.map(|body| ("data-raw", body.to_string()));
    let headers = headers.iter().map(|(name, value)| {
        (
            "header",
            format!("{name}: {value}").replace(['\r', '\n'], " "),
        )
    });
    [("url", url.to_string()), ("request", method.to_string())]
        .into_iter()
        .chain(headers)
        .chain(body)
        .map(|(name, value)| {
            let value = value.replace('\\', "\\\\").replace('"', "\\\"");
            format!("{name} = \"{}\"\n", value.replace(['\r', '\n'], " "))
        })
        .collect()
}

pub fn call(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&Value>,
) -> Result<Answer, String> {
    let text = run(&["-i"], &config(method, url, headers, body))?;
    Ok(parse(&text))
}

fn run(args: &[&str], config: &str) -> Result<String, String> {
    let mut child = crate::os::command("curl")
        .args(["-q", "-sS", "-g", "--compressed", "--max-time", "30"])
        .args(["--proto", "=http,https", "-K", "-"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("curl could not run: {error}"))?;
    if let Some(mut input) = child.stdin.take() {
        input
            .write_all(config.as_bytes())
            .map_err(|error| error.to_string())?;
    }
    let output = child
        .wait_with_output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        return Err(error.trim().trim_start_matches("curl: ").to_string());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub fn save(url: &str, headers: &[(String, String)], path: &Path) -> Result<(), String> {
    let place = path.to_string_lossy();
    let get = |url: &str, headers: &[(String, String)]| {
        let args = ["--max-filesize", "20000000", "-o", &place, "-w"];
        let args = [&args[..], &["%{http_code} %{redirect_url}"]].concat();
        run(&args, &config("GET", url, headers, None))
    };
    let mut said = get(url, headers)?;
    if said.starts_with('3')
        && let Some((_, next)) = said.split_once(" https://")
    {
        said = get(&format!("https://{next}"), &[])?;
    }
    if said.starts_with('2') {
        return Ok(());
    }
    let _ = std::fs::remove_file(path);
    Err(format!("The file could not be brought ({})", said.trim()))
}

fn parse(text: &str) -> Answer {
    let (mut head, mut body) = ("", text);
    while body.starts_with("HTTP/")
        && let Some((first, rest)) = body.split_once("\r\n\r\n")
    {
        (head, body) = (first, rest);
    }
    Answer {
        status: head
            .split_whitespace()
            .nth(1)
            .and_then(|status| status.parse().ok())
            .unwrap_or(0),
        head: head.into(),
        body: body.into(),
    }
}

fn place(name: &str) -> String {
    let folder = crate::settings::data_dir();
    let app = folder.file_name().unwrap_or_default().to_string_lossy();
    format!("{app}://{name}")
}

pub fn keep(name: &str, secret: &Value, cx: &App) -> Task<Result<(), String>> {
    let saved = cx.write_credentials(&place(name), "editar", secret.to_string().as_bytes());
    cx.background_executor().spawn(async move {
        saved
            .await
            .map_err(|error| format!("The system did not save the key: {error}"))
    })
}

pub fn kept(name: &str, cx: &App) -> Task<Value> {
    let found = cx.read_credentials(&place(name));
    cx.background_executor().spawn(async move {
        let secret = found.await.ok().flatten();
        secret
            .and_then(|(_, secret)| serde_json::from_slice(&secret).ok())
            .unwrap_or_default()
    })
}

pub fn forget(name: &str, cx: &App) {
    cx.delete_credentials(&place(name)).detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn answers_and_requests() {
        let found = parse(
            "HTTP/1.1 100 Continue\r\n\r\nHTTP/2 401\r\nWWW-Authenticate: Bearer\r\n\r\nevent: message\ndata: {\"a\":1}\n\n",
        );
        assert_eq!((found.status, found.json()["a"].as_i64()), (401, Some(1)));
        assert_eq!(found.header("www-authenticate"), Some("Bearer"));
        let sent = config(
            "POST",
            "https://a.b",
            &[("X".into(), "1\nurl = \"http://bad\"".into())],
            Some(&json!({ "text": "a \"b\"\n" })),
        );
        assert_eq!(sent.lines().count(), 4);
        assert!(sent.contains(r#"data-raw = "{\"text\":\"a \\\"b\\\"\\n\"}""#));
    }
}
