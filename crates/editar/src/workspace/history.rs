use std::{
    collections::hash_map::DefaultHasher,
    fs,
    hash::{Hash, Hasher},
    time::{SystemTime, UNIX_EPOCH},
};

use super::*;

const VERSIONS: usize = 100;
const LARGE: usize = 4_000_000;
const DAYS: u128 = 60;

fn folder(kind: &str) -> PathBuf {
    let folder = settings::data_dir().join(kind);
    if fs::create_dir_all(&folder).is_ok() {
        crate::os::private(&folder);
    }
    folder
}

fn code(text: &str) -> String {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn now() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |now| now.as_millis())
}

fn versions(place: &Path) -> Vec<u128> {
    let mut found: Vec<u128> = fs::read_dir(place)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .collect();
    found.sort_unstable();
    found
}

pub fn saves(path: &Path) -> Vec<(i64, PathBuf)> {
    let place = folder("history").join(code(&path.to_string_lossy()));
    let times = versions(&place).into_iter();
    times
        .map(|time| ((time / 1000) as i64, place.join(time.to_string())))
        .collect()
}

fn thin(times: &[u128]) -> Option<u128> {
    let inner = 1..times.len().saturating_sub(10);
    inner
        .filter(|_| times.len() > VERSIONS)
        .min_by_key(|ix| times[ix + 1] - times[ix - 1])
        .map(|ix| times[ix])
}

fn store(
    place: &Path,
    path: &Path,
    before: Option<&str>,
    after: &str,
    time: u128,
) -> std::io::Result<()> {
    let known = versions(place);
    let last = known
        .last()
        .and_then(|last| fs::read_to_string(place.join(last.to_string())).ok());
    fs::create_dir_all(place)?;
    fs::write(place.join("path"), path.to_string_lossy().as_bytes())?;
    if let Some(before) = before
        .filter(|before| !before.is_empty() && *before != after && last.as_deref() != Some(*before))
    {
        fs::write(place.join((time - 1).to_string()), before)?;
    }
    if last.as_deref() != Some(after) || before.is_some_and(|before| before != after) {
        fs::write(place.join(time.to_string()), after)?;
    }
    if let Some(extra) = thin(&versions(place)) {
        fs::remove_file(place.join(extra.to_string()))?;
    }
    Ok(())
}

pub fn keep(path: &Path, before: Option<String>, after: String, cx: &App) {
    if after.len() > LARGE || crate::git::writer::is_secret(&path.to_string_lossy()) {
        return;
    }
    let (path, time) = (path.to_path_buf(), now());
    cx.background_spawn(async move {
        let _ = store(
            &folder("history").join(code(&path.to_string_lossy())),
            &path,
            before.as_deref(),
            &after,
            time,
        );
    })
    .detach();
}

pub fn tidy(cx: &App) {
    cx.background_spawn(async {
        let old = now().saturating_sub(DAYS * 86_400_000);
        for place in fs::read_dir(folder("history"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
        {
            if versions(&place).last().is_none_or(|last| *last < old) {
                let _ = fs::remove_dir_all(place);
            }
        }
        for picture in fs::read_dir(crate::settings::cache_dir().join("chat"))
            .into_iter()
            .flatten()
            .flatten()
        {
            if picture
                .metadata()
                .and_then(|data| data.modified())
                .ok()
                .and_then(|made| made.elapsed().ok())
                .is_some_and(|age| age.as_secs() > 7 * 86_400)
            {
                let _ = fs::remove_dir_all(picture.path());
            }
        }
    })
    .detach();
}

struct Draft {
    file: PathBuf,
    path: Option<PathBuf>,
    name: String,
    text: String,
}

fn drafts() -> Vec<Draft> {
    let files = fs::read_dir(folder("unsaved"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path());
    files
        .filter_map(|file| {
            let saved: Value = serde_json::from_str(&fs::read_to_string(&file).ok()?).ok()?;
            let text = saved["text"].as_str()?.to_string();
            (saved["process"] != json!(std::process::id())).then(|| Draft {
                file,
                path: saved["path"].as_str().map(PathBuf::from),
                name: saved["name"].as_str().unwrap_or_default().into(),
                text,
            })
        })
        .collect()
}

fn draft_file(editor: &Entity<Editor>, cx: &App) -> PathBuf {
    let name = editor.read(cx).path.as_ref().map_or_else(
        || format!("{}-{}", std::process::id(), editor.entity_id()),
        |path| path.to_string_lossy().into_owned(),
    );
    folder("unsaved").join(format!("{}.json", code(&name)))
}

pub fn can_hold(editor: &Editor) -> bool {
    editor.buffer.rope.len_bytes() <= LARGE
        && editor.results.is_none()
        && !editor
            .path
            .as_ref()
            .is_some_and(|path| crate::git::writer::is_secret(&path.to_string_lossy()))
}

fn write_draft(file: &PathBuf, path: Option<PathBuf>, name: &str, text: &str) {
    let _ = settings::write_json(
        file,
        &json!({ "process": std::process::id(), "path": path, "name": name, "text": text }),
    );
}

impl Workspace {
    pub(super) fn hold_draft(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        let id = editor.entity_id();
        if !editor.read(cx).buffer.is_dirty() {
            return self.drop_draft(editor, cx);
        }
        let weak = editor.downgrade();
        let file = draft_file(editor, cx);
        self.drafts.insert(
            id,
            cx.spawn(async move |_, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(800))
                    .await;
                let taken = weak
                    .read_with(cx, |editor, _| {
                        can_hold(editor).then(|| {
                            (
                                editor.path.clone(),
                                editor.buffer.lang.id,
                                editor.buffer.rope.clone(),
                            )
                        })
                    })
                    .ok();
                if let Some((path, name, rope)) = taken.flatten() {
                    cx.background_spawn(async move {
                        write_draft(&file, path, name, &rope.to_string())
                    })
                    .await;
                }
            }),
        );
    }

    pub(super) fn hold_all(&self, cx: &App) {
        for editor in self
            .editors()
            .iter()
            .filter(|editor| editor.read(cx).buffer.is_dirty() && can_hold(editor.read(cx)))
        {
            let own = editor.read(cx);
            write_draft(
                &draft_file(editor, cx),
                own.path.clone(),
                own.buffer.lang.id,
                &own.buffer.rope.to_string(),
            );
        }
    }

    pub(super) fn drop_draft(&mut self, editor: &Entity<Editor>, cx: &App) {
        if self.drafts.remove(&editor.entity_id()).is_some() {
            let _ = fs::remove_file(draft_file(editor, cx));
        }
    }

    pub fn recover(&mut self, blank: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut count = 0;
        let projects =
            crate::language::lsp::strings(&settings::state()["recents"]).unwrap_or_default();
        let loose = |path: &Path| !projects.iter().any(|root| path.starts_with(root));
        for draft in drafts() {
            match &draft.path {
                Some(path) if self.holds(path) || blank && loose(path) => {
                    self.open(path.clone(), None, window, cx)
                }
                None if blank => {
                    self.new_file(window, cx);
                    if let (Some(editor), Some(lang)) = (
                        self.active_editor(),
                        Lang::all().find(|lang| lang.id == draft.name),
                    ) {
                        editor.update(cx, |editor, cx| editor.set_language(lang, cx));
                    }
                }
                _ => continue,
            }
            let Some(editor) = self
                .active_editor()
                .filter(|editor| editor.read(cx).path == draft.path)
            else {
                continue;
            };
            let _ = fs::remove_file(&draft.file);
            if editor.read(cx).buffer.rope == draft.text.as_str() {
                continue;
            }
            if let Some(path) = &draft.path {
                keep(path, None, editor.read(cx).buffer.disk_text(), cx);
            }
            editor.update(cx, |editor, cx| {
                editor.buffer.replace_all(&draft.text);
                editor.edited(cx);
            });
            count += 1;
        }
        if count > 0 {
            self.toast(
                if count == 1 {
                    "1 file with unsaved changes was recovered".to_string()
                } else {
                    format!("{count} files with unsaved changes were recovered")
                },
                false,
                cx,
            );
        }
    }

    pub(super) fn pick_version(
        &mut self,
        restore: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((editor, path)) = self
            .active_editor()
            .and_then(|editor| Some((editor.clone(), editor.read(cx).path.clone()?)))
        else {
            return self.toast("Open a file first", false, cx);
        };
        let current = editor.read(cx).buffer.rope.to_string();
        let place = folder("history").join(code(&path.to_string_lossy()));
        let found = git::query(cx, move || {
            let read = |time: &u128| {
                Some((
                    *time,
                    fs::read_to_string(place.join(time.to_string()))
                        .ok()?
                        .replace("\r\n", "\n"),
                ))
            };
            let counted = |(time, text): (u128, String)| {
                let changes = git::hunks(&text, &current);
                let (gone, new) = changes.iter().fold((0, 0), |sum, hunk| {
                    (sum.0 + hunk.base.len(), sum.1 + hunk.lines.len())
                });
                (time, text, new, gone)
            };
            versions(&place)
                .iter()
                .rev()
                .filter_map(read)
                .map(counted)
                .collect::<Vec<_>>()
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = found.await;
            this.update_in(cx, |this, window, cx| {
                if found.is_empty() {
                    return this.toast("There are no older versions of this file yet. One is kept each time you save", false, cx);
                }
                let entries = found.into_iter().map(|(time, text, new, gone)| {
                    let when = git::ago((time / 1000) as i64);
                    let detail = if new + gone == 0 { "The same as now".to_string() } else { format!("Since then: +{new} −{gone}") };
                    let (editor, path) = (editor.clone(), path.clone());
                    Entry::new(IconName::History, when.clone(), detail, move |this, window, cx| {
                        if !restore {
                            return this.open_diff(path.clone(), &when, Side::Text(text.clone().into()), Side::Disk(path.clone()), window, cx);
                        }
                        editor.update(cx, |editor, cx| {
                            editor.buffer.replace_all(&text);
                            editor.edited(cx);
                        });
                        this.toast("Older version restored. Save to keep it, or undo", false, cx);
                    })
                });
                this.pick(if restore { "Go back to which version?" } else { "Compare with which version?" }.into(), entries.collect(), window, cx);
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn pick_deleted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut found: Vec<(u128, PathBuf, PathBuf)> = fs::read_dir(folder("history"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let path = PathBuf::from(fs::read_to_string(entry.path().join("path")).ok()?);
                let last = *versions(&entry.path()).last()?;
                (self.holds(&path) && !path.exists())
                    .then(|| (last, entry.path().join(last.to_string()), path))
            })
            .collect();
        if found.is_empty() {
            return self.toast(
                "No deleted file with older versions in this project",
                false,
                cx,
            );
        }
        found.sort();
        let entries = found.into_iter().rev().map(|(time, copy, path)| {
            Entry::new(
                IconName::FileText,
                self.shown(&path),
                format!("Saved {}", git::ago((time / 1000) as i64)),
                move |this, window, cx| {
                    let made = path
                        .parent()
                        .map_or(Ok(()), fs::create_dir_all)
                        .and_then(|_| fs::copy(&copy, &path));
                    match made {
                        Ok(_) => {
                            this.refresh_files(cx);
                            this.open(path.clone(), None, window, cx);
                        }
                        Err(error) => this.toast(error.to_string(), true, cx),
                    }
                },
            )
        });
        self.pick(
            "Bring back which file?".into(),
            entries.collect(),
            window,
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_keep_what_was_there_before() {
        let place = std::env::temp_dir().join(format!("editar-history-{}", std::process::id()));
        let read = |time: u128| fs::read_to_string(place.join(time.to_string())).unwrap();
        store(&place, Path::new("/a.rs"), Some("one"), "two", 100).unwrap();
        store(&place, Path::new("/a.rs"), Some("two"), "three", 200).unwrap();
        store(&place, Path::new("/a.rs"), Some("three"), "three", 300).unwrap();
        assert_eq!(versions(&place), [99, 100, 200]);
        assert_eq!(
            (read(99), read(100), read(200)),
            ("one".into(), "two".into(), "three".into())
        );
        store(
            &place,
            Path::new("/a.rs"),
            Some("from outside"),
            "four",
            400,
        )
        .unwrap();
        assert_eq!(versions(&place), [99, 100, 200, 399, 400]);
        fs::remove_dir_all(place).unwrap();
    }

    #[test]
    fn crowded_versions_go_first() {
        let mut times: Vec<u128> = (0..101).map(|ix| ix * 1000).collect();
        times[50] = 49_001;
        assert_eq!(thin(&times), Some(49_000));
        assert_eq!(thin(&times[..100]), None);
    }
}
