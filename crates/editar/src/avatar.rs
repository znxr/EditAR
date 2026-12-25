use std::{collections::HashMap, path::PathBuf};

use futures::StreamExt;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui::{Global, img};
use ui::{Avatar, prelude::*};

use crate::settings;

const AT_ONCE: usize = 8;

struct Avatars {
    known: HashMap<String, Option<PathBuf>>,
    queue: UnboundedSender<String>,
}

impl Global for Avatars {}

pub fn init(cx: &mut App) {
    let (queue, wanted) = unbounded::<String>();
    cx.set_global(Avatars {
        known: HashMap::new(),
        queue,
    });
    let executor = cx.background_executor().clone();
    cx.spawn(async move |cx| {
        let mut pictures = wanted
            .map(|email| executor.spawn(async move { (fetch(&email), email) }))
            .buffer_unordered(AT_ONCE);
        while let Some((found, email)) = pictures.next().await {
            let done = cx.update(|cx| {
                if found.is_some() {
                    cx.global_mut::<Avatars>().known.insert(email, found);
                    cx.refresh_windows();
                }
            });
            if done.is_err() {
                break;
            }
        }
    })
    .detach();
}

pub fn encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

fn address(email: &str) -> String {
    let private = email.strip_suffix("@users.noreply.github.com");
    match private.map(|name| name.split_once('+').unwrap_or(("", name))) {
        Some(("", name)) => format!("https://github.com/{}.png?size=96", encode(name)),
        Some((id, _)) => format!(
            "https://avatars.githubusercontent.com/u/{}?s=96",
            encode(id)
        ),
        None => format!(
            "https://avatars.githubusercontent.com/u/e?email={}&s=96",
            encode(email)
        ),
    }
}

fn fetch(email: &str) -> Option<PathBuf> {
    let folder = settings::cache_dir().join("avatars");
    let path = folder.join(encode(&email.to_lowercase()));
    if path.is_file() {
        return Some(path);
    }
    std::fs::create_dir_all(&folder).ok()?;
    let partial = path.with_extension("part");
    let output = crate::os::command("curl")
        .args([
            "-fsSL",
            "--proto",
            "=https",
            "--max-time",
            "10",
            "--max-filesize",
            "2000000",
            "-o",
        ])
        .arg(&partial)
        .arg(address(email))
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| std::fs::rename(&partial, &path).ok())??;
    Some(path)
}

fn initials(name: &str) -> String {
    name.split_whitespace()
        .filter_map(|word| word.chars().next())
        .take(2)
        .collect::<String>()
        .to_uppercase()
}

pub fn avatar(name: &str, email: &str, github: bool, size: f32, cx: &mut App) -> AnyElement {
    let mut picture = None;
    if github && !email.is_empty() && settings::flag("git_avatars", cx) {
        let avatars = cx.global_mut::<Avatars>();
        match avatars.known.get(email) {
            Some(known) => picture = known.clone(),
            None => {
                avatars.known.insert(email.to_string(), None);
                let _ = avatars.queue.unbounded_send(email.to_string());
            }
        }
    }
    match picture {
        Some(path) => img(path)
            .size(px(size))
            .flex_none()
            .rounded_full()
            .into_any_element(),
        None => div()
            .flex_none()
            .child(Avatar::new(initials(name)).size(px(size)))
            .into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        assert_eq!(
            address("12+ana@users.noreply.github.com"),
            "https://avatars.githubusercontent.com/u/12?s=96"
        );
        assert_eq!(
            address("ana@users.noreply.github.com"),
            "https://github.com/ana.png?size=96"
        );
        assert!(address("a b@c.d").ends_with("email=a%20b%40c.d&s=96"));
        assert_eq!(initials("ana maría lópez"), "AM");
    }
}
