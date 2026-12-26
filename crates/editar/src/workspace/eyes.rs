use std::collections::BTreeSet;

use ignore::gitignore::Gitignore;
use notify::{Event, RecommendedWatcher};

use super::*;

const MANY: usize = 200;

pub(super) struct Eyes {
    watcher: RecommendedWatcher,
    folders: BTreeSet<PathBuf>,
    pub whole: bool,
}

#[derive(Default)]
pub(super) struct Fresh {
    gone: Vec<String>,
    pub found: Vec<String>,
}

fn is_moved(event: &Event) -> bool {
    event.kind.is_create()
        || event.kind.is_remove()
        || matches!(
            event.kind,
            notify::EventKind::Modify(notify::event::ModifyKind::Name(_))
        )
}

pub(super) fn is_structural(event: &Event) -> bool {
    is_moved(event)
        && event
            .paths
            .iter()
            .any(|path| !path.components().any(|part| part.as_os_str() == ".git"))
}

impl Eyes {
    pub fn new(
        root: &Path,
        sender: futures::channel::mpsc::UnboundedSender<Event>,
    ) -> Option<Self> {
        let mut watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
            if let Ok(event) = event
                && !event.kind.is_access()
            {
                let _ = sender.unbounded_send(event);
            }
        })
        .ok()?;
        let mut whole = true;
        if !cfg!(target_os = "linux") {
            watcher.watch(root, RecursiveMode::Recursive).ok()?;
        }
        let mut eyes = Self {
            watcher,
            folders: BTreeSet::new(),
            whole,
        };
        if cfg!(target_os = "linux") {
            for entry in search::walker(root, Gitignore::empty()).build().flatten() {
                if entry.file_type().is_some_and(|kind| kind.is_dir()) && !eyes.follow(entry.path())
                {
                    whole = false;
                    break;
                }
            }
        }
        eyes.whole = whole;
        eyes.follow_repo(root);
        Some(eyes)
    }

    fn follow(&mut self, folder: &Path) -> bool {
        if !cfg!(target_os = "linux") || self.folders.contains(folder) {
            return true;
        }
        let seen = self
            .watcher
            .watch(folder, RecursiveMode::NonRecursive)
            .is_ok();
        if seen {
            self.folders.insert(folder.into());
        }
        seen || !folder.exists()
    }

    pub fn follow_repo(&mut self, root: &Path) {
        let store = root.join(".git");
        if cfg!(target_os = "linux") && store.is_dir() && self.follow(&store) {
            let _ = self
                .watcher
                .watch(&store.join("refs"), RecursiveMode::Recursive);
        }
    }

    fn forget(&mut self, path: &Path) {
        let gone: Vec<_> = self
            .folders
            .range(path.to_path_buf()..)
            .take_while(|folder| folder.starts_with(path))
            .cloned()
            .collect();
        for folder in gone {
            let _ = self.watcher.unwatch(&folder);
            self.folders.remove(&folder);
        }
    }

    pub fn renew(&mut self, root: &Path, hidden: &Gitignore, events: &[Event]) -> Option<Fresh> {
        let rules = |path: &Path| {
            path.file_name()
                .is_some_and(|name| name == ".gitignore" || name == ".ignore")
        };
        if !self.whole
            || events
                .iter()
                .any(|event| !event.kind.is_access() && event.paths.iter().any(|path| rules(path)))
        {
            return None;
        }
        let ignored = Gitignore::new(root.join(".gitignore")).0;
        let moved: BTreeSet<&Path> = events
            .iter()
            .filter(|event| is_structural(event))
            .flat_map(|event| event.paths.iter().map(PathBuf::as_path))
            .filter(|path| {
                path.starts_with(root)
                    && *path != root
                    && !ignored.matched_path_or_any_parents(path, false).is_ignore()
            })
            .collect();
        let mut tops: Vec<PathBuf> = Vec::new();
        for path in moved {
            if !tops.last().is_some_and(|top| path.starts_with(top)) {
                tops.push(path.into());
            }
        }
        if tops.len() > MANY {
            return None;
        }
        if tops.is_empty() {
            return Some(Fresh::default());
        }
        tops.iter().for_each(|path| self.forget(path));
        let near = tops.clone();
        let mut walker = search::walker(root, Gitignore::empty());
        walker.filter_entry(move |entry| {
            let path = entry.path();
            entry.file_name() != ".git"
                && near
                    .iter()
                    .any(|top| path.starts_with(top) || top.starts_with(path))
        });
        let mut found = Vec::new();
        for entry in walker.build().flatten() {
            let path = entry.path();
            let Some(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                self.whole &= self.follow(path);
            } else if kind.is_file()
                && tops.iter().any(|top| path.starts_with(top))
                && !hidden.matched_path_or_any_parents(path, false).is_ignore()
                && let Ok(name) = path.strip_prefix(root)
            {
                found.push(crate::os::slashed(name));
            }
        }
        let gone = tops
            .iter()
            .filter_map(|top| Some(crate::os::slashed(top.strip_prefix(root).ok()?)))
            .collect();
        Some(Fresh { gone, found })
    }
}

impl Fresh {
    pub fn apply(self, files: &mut Vec<String>) {
        for name in &self.gone {
            if let Ok(ix) = files.binary_search(name) {
                files.remove(ix);
            }
            let inside = format!("{name}/");
            let start = files.partition_point(|file| *file < inside);
            let count = files[start..]
                .iter()
                .take_while(|file| file.starts_with(&inside))
                .count();
            files.drain(start..start + count);
        }
        if self.found.len() > 50 {
            files.extend(self.found);
            files.sort_unstable();
            return;
        }
        for name in self.found {
            if let Err(ix) = files.binary_search(&name) {
                files.insert(ix, name);
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.gone.is_empty() && self.found.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use notify::event::{CreateKind, EventKind};

    use super::*;

    fn listed(root: &Path) -> Vec<String> {
        let mut files: Vec<_> = search::walker(root, Gitignore::empty())
            .build()
            .flatten()
            .filter(|entry| entry.file_type().is_some_and(|kind| kind.is_file()))
            .map(|entry| crate::os::slashed(entry.path().strip_prefix(root).unwrap()))
            .collect();
        files.sort_unstable();
        files
    }

    #[test]
    fn a_small_change_gives_the_same_list_as_reading_everything() {
        let root = std::env::temp_dir().join(format!("editar-eyes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let write = |name: &str, text: &str| {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
        };
        write("app/.gitignore", "out/\n*.tmp\n");
        write("app/src/a.rs", "");
        write("app/src-old/a.rs", "");
        write("app/src.rs", "");
        write("web/index.ts", "");
        let root = crate::os::real(&root).unwrap();
        let write = |name: &str| {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "").unwrap();
        };
        let (sender, _events) = unbounded();
        let mut eyes = Eyes::new(&root, sender).unwrap();
        let mut files = listed(&root);
        let mut step = |names: &[&str], files: &mut Vec<String>| {
            let events: Vec<_> = names
                .iter()
                .map(|name| {
                    Event::new(EventKind::Create(CreateKind::Any)).add_path(root.join(name))
                })
                .collect();
            let fresh = eyes.renew(&root, &Gitignore::empty(), &events).unwrap();
            fresh.apply(files);
            assert_eq!(*files, listed(&root));
        };
        write("app/src/deep/er/b.rs");
        write("app/out/c.rs");
        write("app/x.tmp");
        write("web/d.ts");
        step(
            &["app/src/deep", "app/out", "app/x.tmp", "web/d.ts"],
            &mut files,
        );
        assert!(files.contains(&"app/src/deep/er/b.rs".to_string()));
        assert!(!files.iter().any(|file| file.contains("out/")));
        std::fs::rename(root.join("app/src"), root.join("app/code")).unwrap();
        std::fs::remove_file(root.join("web/index.ts")).unwrap();
        step(&["app/src", "app/code", "web/index.ts"], &mut files);
        assert!(files.contains(&"app/src-old/a.rs".to_string()));
        assert!(files.contains(&"app/src.rs".to_string()));
        std::fs::remove_dir_all(root).unwrap();
    }
}
