use std::{
    cell::RefCell,
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    path::PathBuf,
};

use futures::{
    StreamExt,
    channel::mpsc::{UnboundedSender, unbounded},
};
use gpui::{App, Global, SharedString};

use crate::settings;

const AT_ONCE: usize = 4;

#[derive(Clone)]
pub enum Picture {
    Unasked,
    Loading,
    Ready(PathBuf),
    Missing,
}

struct Pictures {
    known: RefCell<HashMap<SharedString, Picture>>,
    queue: UnboundedSender<SharedString>,
}

impl Global for Pictures {}

pub fn init(cx: &mut App) {
    let (queue, wanted) = unbounded::<SharedString>();
    cx.set_global(Pictures {
        known: RefCell::default(),
        queue,
    });
    let executor = cx.background_executor().clone();
    cx.spawn(async move |cx| {
        let mut found = wanted
            .map(|url| {
                let address = url.clone();
                let work = executor.spawn(async move { fetch(&address) });
                async move { (url, work.await) }
            })
            .buffer_unordered(AT_ONCE);
        while let Some((url, path)) = found.next().await {
            let picture = path.map_or(Picture::Missing, Picture::Ready);
            let done = cx.update(|cx| {
                let known = &cx.global::<Pictures>().known;
                known.borrow_mut().insert(url, picture);
                cx.refresh_windows();
            });
            if done.is_err() {
                break;
            }
        }
    })
    .detach();
}

pub fn trusted(url: &str) -> bool {
    let Some((host, path)) = url
        .strip_prefix("https://")
        .and_then(|rest| rest.split_once('/'))
    else {
        return false;
    };
    host == "github.com" && path.starts_with("user-attachments/")
        || host.ends_with(".githubusercontent.com")
}

pub fn find(url: &SharedString, ask: bool, cx: &App) -> Picture {
    let pictures = cx.global::<Pictures>();
    let mut known = pictures.known.borrow_mut();
    match known.get(url) {
        Some(picture) => picture.clone(),
        None if ask => {
            known.insert(url.clone(), Picture::Loading);
            let _ = pictures.queue.unbounded_send(url.clone());
            Picture::Loading
        }
        None => Picture::Unasked,
    }
}

fn fetch(url: &str) -> Option<PathBuf> {
    let folder = settings::cache_dir().join("pictures");
    let mut hasher = DefaultHasher::new();
    url.hash(&mut hasher);
    let path = folder.join(format!("{:016x}", hasher.finish()));
    let kinds = ["png", "jpg", "gif", "webp", "svg"];
    let mut kept = kinds.iter().map(|kind| path.with_extension(kind));
    if let Some(path) = kept.find(|path| path.is_file()) {
        return Some(path);
    }
    std::fs::create_dir_all(&folder).ok()?;
    let partial = path.with_extension("part");
    let limits = ["--max-time", "30", "--max-filesize", "25000000"];
    let output = crate::os::command("curl")
        .args(["-fsSL", "--proto", "=https", "--proto-redir", "=https"])
        .args(limits)
        .arg("-o")
        .arg(&partial)
        .args(["--", url])
        .output()
        .ok()?;
    let kind = std::fs::read(&partial)
        .ok()
        .filter(|_| output.status.success())
        .and_then(|bytes| kind(&bytes));
    let Some(kind) = kind else {
        let _ = std::fs::remove_file(partial);
        return None;
    };
    let path = path.with_extension(kind);
    std::fs::rename(partial, &path).ok()?;
    Some(path)
}

fn kind(bytes: &[u8]) -> Option<&'static str> {
    Some(match image::guess_format(bytes) {
        Ok(image::ImageFormat::Png) => "png",
        Ok(image::ImageFormat::Jpeg) => "jpg",
        Ok(image::ImageFormat::Gif) => "gif",
        Ok(image::ImageFormat::WebP) => "webp",
        _ => {
            let head = String::from_utf8_lossy(&bytes[..bytes.len().min(1000)]);
            head.contains("<svg").then_some("svg")?
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_github_is_asked_without_a_press() {
        assert!(trusted("https://github.com/user-attachments/assets/1"));
        assert!(trusted(
            "https://private-user-images.githubusercontent.com/1.png"
        ));
        assert!(!trusted("https://github.com/ana/app/raw/x.png"));
        assert!(!trusted("https://evil.dev/.githubusercontent.com/x"));
        assert!(!trusted("http://a.githubusercontent.com/x"));
        assert_eq!(kind(b"\x89PNG\r\n\x1a\n"), Some("png"));
        assert_eq!(kind(b"<html>"), None);
    }
}
