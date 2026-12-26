use std::borrow::Cow;

use super::*;
use crate::remote::Far;
use eyes::Eyes;
use inner::{Loose, Parts, Project, Repo};

#[derive(Default)]
pub struct Files {
    pub recent: Vec<String>,
    pub rest: Vec<(String, Arc<Vec<String>>)>,
}

impl Files {
    pub fn len(&self) -> usize {
        self.recent.len()
            + self
                .rest
                .iter()
                .map(|(_, files)| files.len())
                .sum::<usize>()
    }

    pub fn get(&self, ix: usize) -> Option<Cow<'_, str>> {
        if let Some(name) = self.recent.get(ix) {
            return Some(name.into());
        }
        let mut ix = ix - self.recent.len();
        for (label, files) in &self.rest {
            match files.get(ix) {
                Some(name) if label.is_empty() => return Some(name.into()),
                Some(name) => return Some(format!("{label}{name}").into()),
                None => ix -= files.len(),
            }
        }
        None
    }

    pub fn names(&self) -> impl Iterator<Item = &String> {
        self.recent
            .iter()
            .chain(self.rest.iter().flat_map(|(_, files)| files.iter()))
    }

    pub fn is_repeated(&self, ix: usize, name: &str) -> bool {
        ix >= self.recent.len() && self.recent.iter().any(|one| one == name)
    }
}

pub(super) struct Folder {
    pub root: Arc<Path>,
    pub git: Entity<Git>,
    pub git_panel: Entity<GitPanel>,
    compare: Entity<ComparePanel>,
    pulls: Entity<PullsPanel>,
    tickets: Entity<TicketsPanel>,
    pub api: Entity<ApiStore>,
    api_panel: Entity<ApiPanel>,
    pub lsp: Entity<Lsp>,
    files: Arc<Vec<String>>,
    kinds: HashSet<&'static str>,
    listing: Option<Task<()>>,
    watcher: Option<Task<()>>,
    exclude: Value,
    pub watched: bool,
    pub eyes: Option<Arc<std::sync::Mutex<Eyes>>>,
    pub far: Option<Far>,
    pub loose: Loose,
    pub repos: Vec<Repo>,
    pub inner: Vec<Project>,
    pub chosen: Option<Arc<Path>>,
    pub unseen: HashSet<Arc<Path>>,
    pub looking: Option<Task<()>>,
    pub survey: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Folder {
    pub fn sorted_repos(&self) -> Vec<&Repo> {
        let mut repos: Vec<_> = self.repos.iter().collect();
        repos.sort_by_key(|repo| !repo.is_busy());
        repos
    }

    pub fn parts(&self) -> Parts {
        Parts {
            git: self.git.clone(),
            git_panel: self.git_panel.clone(),
            compare: self.compare.clone(),
            pulls: self.pulls.clone(),
            tickets: self.tickets.clone(),
        }
    }

    pub fn inner(&self) -> Option<&Project> {
        let chosen = self.chosen.as_ref()?;
        self.inner.iter().find(|one| one.root == *chosen)
    }

    pub fn inner_at(&self, path: &Path) -> Option<&Project> {
        self.inner
            .iter()
            .filter(|one| path.starts_with(&one.root))
            .max_by_key(|one| one.root.as_os_str().len())
    }

    pub fn shown_git(&self) -> &Entity<Git> {
        self.inner().map_or(&self.git, |one| &one.parts.git)
    }

    fn gits(&self) -> Vec<Entity<Git>> {
        let inner = self.inner.iter().map(|one| one.parts.git.clone());
        std::iter::once(self.git.clone()).chain(inner).collect()
    }
}

pub fn labels(roots: &[&Path]) -> Vec<String> {
    let tail = |root: &Path, count: usize| {
        let parts: Vec<_> = root
            .components()
            .filter(|part| !matches!(part, std::path::Component::RootDir))
            .map(|part| part.as_os_str().to_string_lossy())
            .collect();
        parts[parts.len().saturating_sub(count)..]
            .join("/")
            .trim_start_matches('/')
            .to_string()
    };
    roots
        .iter()
        .map(|root| {
            let count = (1..root.iter().count()).find(|count| {
                roots
                    .iter()
                    .filter(|other| tail(other, *count) == tail(root, *count))
                    .count()
                    == 1
            });
            tail(root, count.unwrap_or(usize::MAX))
        })
        .collect()
}

pub fn note_recent(root: &Path) {
    let path = root.to_string_lossy();
    settings::update_state(|state| {
        let mut recents = state["recents"].as_array().cloned().unwrap_or_default();
        recents.retain(|recent| *recent != *path);
        recents.insert(0, json!(path));
        recents.truncate(20);
        state["recents"] = json!(recents);
    });
}

fn owner(roots: &[&Path], path: &Path) -> Option<usize> {
    (0..roots.len())
        .filter(|ix| path.starts_with(roots[*ix]))
        .max_by_key(|ix| roots[*ix].as_os_str().len())
}

fn locate(roots: &[&Path], active: usize, name: &str) -> PathBuf {
    let own = labels(roots)
        .into_iter()
        .zip(roots)
        .filter(|_| roots.len() > 1)
        .find_map(|(label, root)| {
            let rest = name.strip_prefix(&label)?;
            (rest.is_empty() || rest.starts_with('/'))
                .then(|| root.join(rest.trim_start_matches('/')))
                .filter(|path| path.exists())
        });
    let first = roots
        .get(active)
        .copied()
        .unwrap_or(Path::new("/"))
        .join(name);
    let others = || {
        roots
            .iter()
            .map(|root| root.join(name))
            .find(|path| path.exists())
    };
    own.or_else(|| Some(first.clone()).filter(|path| path.exists()))
        .or_else(others)
        .unwrap_or(first)
}

impl Workspace {
    fn roots(&self) -> Vec<&Path> {
        self.folders.iter().map(|folder| &*folder.root).collect()
    }

    pub(super) fn here(&self) -> usize {
        self.folders
            .iter()
            .position(|folder| Some(&folder.root) == self.root.as_ref())
            .unwrap_or(0)
    }

    pub(super) fn labels(&self) -> Vec<String> {
        labels(&self.roots())
    }

    pub fn holds(&self, path: &Path) -> bool {
        owner(&self.roots(), path).is_some()
    }

    pub fn has_root(&self, root: &Path) -> bool {
        self.folders.iter().any(|folder| &*folder.root == root)
    }

    pub fn folder_of(&self, path: &Path) -> Option<Arc<Path>> {
        owner(&self.roots(), path).map(|ix| self.folders[ix].root.clone())
    }

    pub(super) fn owner_of(&self, path: &Path) -> Option<&Folder> {
        owner(&self.roots(), path).map(|ix| &self.folders[ix])
    }

    pub fn shown(&self, path: &Path) -> String {
        let roots = self.roots();
        let Some(ix) = owner(&roots, path) else {
            return path.to_string_lossy().into_owned();
        };
        let inside = path.strip_prefix(roots[ix]).unwrap_or(path);
        let label = if roots.len() > 1 {
            PathBuf::from(labels(&roots).swap_remove(ix))
        } else {
            PathBuf::new()
        };
        crate::os::slashed(&label.join(inside))
            .trim_end_matches('/')
            .to_string()
    }

    pub fn locate(&self, name: &str) -> PathBuf {
        locate(&self.roots(), self.here(), name)
    }

    pub fn file_kinds(&self) -> HashSet<&'static str> {
        let kinds = self.folders.iter().flat_map(|folder| &folder.kinds);
        kinds.copied().collect()
    }

    pub fn file_list(&self) -> Arc<Files> {
        let recent = self
            .recent
            .iter()
            .filter(|path| self.holds(path))
            .map(|path| self.shown(path))
            .collect();
        let many = self.folders.len() > 1;
        let rest = self
            .folders
            .iter()
            .zip(self.labels())
            .map(|(folder, label)| {
                let label = if many {
                    format!("{label}/")
                } else {
                    String::new()
                };
                (label, folder.files.clone())
            })
            .collect();
        Arc::new(Files { recent, rest })
    }

    pub(super) fn watch_store(
        git: &Entity<Git>,
        api: &Entity<ApiStore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Subscription> {
        vec![
            cx.subscribe(git, |this, _, event, cx| match event {
                GitEvent::Failed(error) => this.toast(error.clone(), true, cx),
                GitEvent::Done(done) => {
                    this.toast(done.clone(), false, cx);
                    this.reload_editors(None, cx);
                }
                GitEvent::Changed => {
                    this.share_repos(cx);
                    cx.notify();
                }
            }),
            cx.observe_in(api, window, |this, api, window, cx| {
                let gone = this.items.iter().position(|item| matches!(item, Item::Api(view) if view.read(cx).store == api && !api.read(cx).has(view.read(cx).request_id())));
                if let Some(ix) = gone {
                    let panel = this.api_panel.read(cx).focus.clone();
                    let stay = panel.contains_focused(window, cx);
                    this.remove(ix, window, cx);
                    if stay {
                        window.focus(&panel);
                    }
                    api.update(cx, |_, cx| cx.notify());
                }
            }),
        ]
    }

    pub(super) fn refresh_parts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.git = cx.new(|cx| Git::new(None, cx));
        self.api = cx.new(|_| ApiStore::new());
        self.spare = Self::watch_store(&self.git, &self.api, window, cx);
        let parts = Parts::new(self.git.clone(), cx);
        (self.git_panel, self.compare) = (parts.git_panel, parts.compare);
        (self.pulls, self.tickets) = (parts.pulls, parts.tickets);
        self.agent.update(cx, |agent, cx| {
            agent.set_place(self.git.clone(), self.pulls.clone(), cx)
        });
        self.api_panel = cx.new(|cx| ApiPanel::new(self.api.clone(), cx));
    }

    pub fn far(&self) -> Option<&Far> {
        let root = self.root.as_ref()?;
        let folder = self.folders.iter().find(|folder| folder.root == *root);
        folder?.far.as_ref()
    }

    pub fn restart_servers(&self, root: &Path, cx: &mut Context<Self>) {
        let folder = self.folders.iter().find(|folder| *folder.root == *root);
        if let Some(folder) = folder {
            folder.lsp.update(cx, |lsp, cx| lsp.restart(cx));
        }
    }

    pub fn far_at(&mut self, root: &Path) -> Option<&mut Far> {
        let mut folders = self.folders.iter_mut();
        folders.find(|folder| *folder.root == *root)?.far.as_mut()
    }

    pub(super) fn start_lsp(
        &self,
        root: Arc<Path>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<Lsp>, [Subscription; 2]) {
        let lsp = cx.new(|_| Lsp::new(root));
        lsp.update(cx, |lsp, cx| lsp.watch_idle(cx));
        let heard = cx.subscribe_in(&lsp, window, |this, _, event, window, cx| match event {
            LspEvent::ApplyEdit(edit) => this.apply_edit(edit, window, cx),
            LspEvent::Message(text) => this.toast(
                text.clone(),
                text.contains("stopped") || text.contains("could not"),
                cx,
            ),
            LspEvent::Diagnostics | LspEvent::Refresh => cx.notify(),
        });
        let seen = cx.observe(&lsp, |_, _, cx| cx.notify());
        (lsp, [heard, seen])
    }

    pub(super) fn mount(&mut self, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let root: Arc<Path> = crate::os::real(&root).unwrap_or(root).into();
        if self.has_root(&root) {
            return;
        }
        if !self.folders.is_empty() {
            self.compare
                .update(cx, |compare, _| compare.visible = false);
            self.pulls.update(cx, |pulls, _| pulls.visible = false);
            self.tickets
                .update(cx, |tickets, _| tickets.visible = false);
            self.refresh_parts(window, cx);
        }
        self.git
            .update(cx, |git, cx| git.discover(root.to_path_buf(), cx));
        self.api
            .update(cx, |api, cx| api.set_root(root.clone(), cx));
        let (lsp, heard) = self.start_lsp(root.clone(), window, cx);
        let mut subscriptions = std::mem::take(&mut self.spare);
        subscriptions.extend(heard);
        let far = self.follow_remote(&root, window, cx);
        let inside = far.is_none() && settings::get("inner_repos", cx).as_u64().unwrap_or(0) > 0;
        self.folders.push(Folder {
            far,
            root: root.clone(),
            git: self.git.clone(),
            git_panel: self.git_panel.clone(),
            compare: self.compare.clone(),
            pulls: self.pulls.clone(),
            tickets: self.tickets.clone(),
            api: self.api.clone(),
            api_panel: self.api_panel.clone(),
            lsp,
            files: Arc::default(),
            kinds: HashSet::new(),
            listing: None,
            watcher: None,
            exclude: Value::Null,
            watched: false,
            eyes: None,
            loose: if inside {
                inner::looseness(&root)
            } else {
                Loose::default()
            },
            repos: Vec::new(),
            inner: Vec::new(),
            chosen: None,
            unseen: HashSet::new(),
            looking: None,
            survey: None,
            _subscriptions: subscriptions,
        });
        self.follow_parts(cx);
        self.index(&root, cx);
        self.survey(&root, cx);
        self.root = None;
        self.turn_to(&root, window, cx);
        self.share_folders(cx);
        if !crate::trust::allows(&root) && !std::mem::replace(&mut self.asking_trust, true) {
            let weak = cx.weak_entity();
            window.defer(cx, move |window, cx| {
                weak.update(cx, |this, cx| this.ask_trust(window, cx)).ok();
            });
        }
    }

    pub(super) fn untrusted(&self) -> Vec<PathBuf> {
        let roots = self.folders.iter().map(|folder| folder.root.to_path_buf());
        roots.filter(|root| !crate::trust::allows(root)).collect()
    }

    pub(super) fn ask_trust(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.asking_trust = false;
        let roots = self.untrusted();
        if roots.is_empty() {
            return;
        }
        let names: Vec<_> = roots.iter().map(|root| root.to_string_lossy()).collect();
        let answer = window.prompt(
            PromptLevel::Warning,
            "Do you trust the code in this project?",
            Some(&format!(
                "{}\n\nIts Git settings, language servers, formatters and agent instructions can run programs on this computer. Without trust you can read and edit the files, and those stay off.",
                names.join("\n")
            )),
            &["Trust it", "Only read and edit"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await == Ok(0) {
                this.update_in(cx, |this, window, cx| this.trust(&roots, window, cx))
                    .ok();
            }
        })
        .detach();
    }

    fn trust(&mut self, roots: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        crate::trust::add(roots);
        for folder in self
            .folders
            .iter()
            .filter(|folder| roots.iter().any(|root| **root == *folder.root))
        {
            folder
                .git
                .update(cx, |git, cx| git.discover(folder.root.to_path_buf(), cx));
            folder.lsp.update(cx, |lsp, cx| lsp.restart(cx));
        }
        for root in roots {
            self.look_again(root, cx);
        }
        if self.right {
            self.agent.update(cx, |agent, cx| agent.opened(cx));
        }
        if let Some(root) = self.folders.first().map(|folder| folder.root.to_path_buf()) {
            self.find_crew(root, window, cx);
        }
        if let Some(item) = self.items.get(self.active) {
            window.focus(&item.focus(cx));
        }
        cx.notify();
    }

    pub(super) fn share_servers(&self, cx: &mut Context<Self>) {
        let many = self.folders.len() > 1;
        let servers = self
            .folders
            .iter()
            .zip(self.labels())
            .flat_map(|(folder, label)| {
                let label = if many { label } else { String::new() };
                let inner = folder.inner.iter().filter_map(|one| {
                    let inside = one.root.strip_prefix(&folder.root).ok()?;
                    let name = crate::os::slashed(&Path::new(&label).join(inside));
                    Some((name, one.lsp.clone()?))
                });
                std::iter::once((label.clone(), folder.lsp.clone()))
                    .chain(inner)
                    .collect::<Vec<_>>()
            })
            .collect();
        self.problems
            .update(cx, |problems, cx| problems.set_servers(servers, cx));
    }

    pub(super) fn share_folders(&mut self, cx: &mut Context<Self>) {
        let labels = self.labels();
        let many = labels.len() > 1;
        let named: Vec<_> = self
            .folders
            .iter()
            .zip(labels)
            .map(|(folder, label)| {
                (
                    if many { label } else { String::new() },
                    folder.root.clone(),
                )
            })
            .collect();
        let repositories = self
            .folders
            .iter()
            .map(|folder| (folder.root.clone(), folder.git.clone()))
            .collect();
        self.explorer
            .update(cx, |explorer, cx| explorer.set_folders(repositories, cx));
        self.share_servers(cx);
        let first = self.folders.first().map(|folder| folder.root.clone());
        self.debugger
            .update(cx, |debugger, cx| debugger.set_root(first.as_deref(), cx));
        let roots = self
            .folders
            .iter()
            .map(|folder| folder.root.clone())
            .collect();
        self.agent
            .update(cx, |agent, cx| agent.set_folders(roots, cx));
        self.tests
            .update(cx, |tests, cx| tests.set_folders(named.clone(), cx));
        self.search
            .update(cx, |search, cx| search.set_folders(named, cx));
    }

    pub fn turn_to(&mut self, root: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let folder = self.folders.iter().find(|folder| *folder.root == *root);
        let chosen = folder.and_then(|folder| folder.chosen.clone());
        self.turn(root, chosen, window, cx);
    }

    pub(super) fn turn(
        &mut self,
        root: &Path,
        inner: Option<Arc<Path>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(at) = self.folders.iter().position(|one| *one.root == *root) else {
            return;
        };
        let folder = &mut self.folders[at];
        let moved = self.root.as_ref() != Some(&folder.root);
        if !moved && folder.chosen == inner {
            return;
        }
        folder.chosen = inner;
        let parts = folder
            .inner()
            .map_or_else(|| folder.parts(), |one| one.parts.clone());
        let lsp = folder.inner().and_then(|one| one.lsp.clone());
        self.lsp = Some(lsp.unwrap_or(folder.lsp.clone()));
        let focused = self.left && self.panel_focus(cx).contains_focused(window, cx);
        if moved {
            let folder = &self.folders[at];
            self.root = Some(folder.root.clone());
            (self.api, self.api_panel) = (folder.api.clone(), folder.api_panel.clone());
            settings::enter(Some(root), cx);
            window.set_window_title(&format!("{} - {}", self.labels()[self.here()], ui::NAME));
            self.docker.update(cx, |docker, cx| {
                docker.set_root(Some(root.to_path_buf()), cx)
            });
            self.terminals
                .update(cx, |terminals, _| terminals.root = root.to_path_buf());
        }
        self.place_parts(parts, cx);
        if focused {
            window.focus(&self.panel_focus(cx));
        }
        self.find_runs(cx);
        cx.notify();
    }

    pub(super) fn place_parts(&mut self, parts: Parts, cx: &mut Context<Self>) {
        self.compare
            .update(cx, |compare, _| compare.visible = false);
        self.pulls.update(cx, |pulls, _| pulls.visible = false);
        self.tickets
            .update(cx, |tickets, _| tickets.visible = false);
        for folder in &self.folders {
            for one in &folder.inner {
                let resting = one.parts.git != parts.git;
                one.parts.git.update(cx, |git, _| git.resting = resting);
            }
        }
        (self.git, self.git_panel) = (parts.git, parts.git_panel);
        (self.compare, self.pulls, self.tickets) = (parts.compare, parts.pulls, parts.tickets);
        self.share_repos(cx);
        self.agent.update(cx, |agent, cx| {
            agent.set_place(self.git.clone(), self.pulls.clone(), cx)
        });
        self.sync_panels(cx);
    }

    pub(super) fn turn_to_item(
        &mut self,
        item: &Item,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let git = match item {
            Item::Graph(view) => Some(view.read(cx).git.clone()),
            Item::Pull(view) => Some(view.read(cx).git.clone()),
            Item::Ticket(view) => Some(view.read(cx).git.clone()),
            _ => None,
        };
        if let Some(git) = git {
            let place = self.folders.iter().find_map(|folder| {
                if folder.git == git {
                    return Some((folder.root.clone(), None));
                }
                let inner = folder.inner.iter().find(|one| one.parts.git == git)?;
                Some((folder.root.clone(), Some(inner.root.clone())))
            });
            match place {
                Some((root, Some(inner))) => self.enter_inner(&root, inner, window, cx),
                Some((root, None)) => self.turn(&root, None, window, cx),
                None => {}
            }
            return;
        }
        if let Item::Api(view) = item {
            let folder = self
                .folders
                .iter()
                .find(|folder| folder.api == view.read(cx).store)
                .map(|folder| folder.root.clone());
            if let Some(root) = folder {
                self.turn_to(&root, window, cx);
            }
            return;
        }
        let path = match item {
            Item::Diff(view) => Some(view.read(cx).path.clone()),
            _ => item.path(cx),
        };
        if let Some(path) = path {
            self.work_at(&path, window, cx);
        }
    }

    pub fn add_folder(&mut self, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let root = crate::os::real(&root).unwrap_or(root);
        if self.folders.is_empty() {
            return self.open_root(root, window, cx);
        }
        if self.has_root(&root) {
            return self.turn_to(&root, window, cx);
        }
        self.mount(root.clone(), window, cx);
        note_recent(&root);
        self.remember(cx);
        let later = if self.agent.read(cx).is_talking() {
            ". The agent can work in it from the next chat"
        } else {
            ""
        };
        self.toast(
            format!("{} is in this window now{later}", self.shown(&root)),
            false,
            cx,
        );
    }

    pub fn remove_folder(&mut self, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.folders.len() < 2 {
            return self.switch(None, window, cx);
        }
        let first = *self.folders[0].root == *root;
        if first && self.agent.read(cx).is_busy() {
            return self.toast(
                "The agent is still working in this project. Stop it first",
                true,
                cx,
            );
        }
        let inside =
            |this: &Self, path: &Path| this.folder_of(path).is_some_and(|own| *own == *root);
        let dirty = self
            .editors()
            .into_iter()
            .filter(|editor| {
                editor.read(cx).buffer.is_dirty()
                    && editor
                        .read(cx)
                        .path
                        .as_ref()
                        .is_some_and(|path| inside(self, path))
            })
            .collect();
        let weak = cx.weak_entity();
        self.settle_these(dirty, window, cx, move |window, cx| {
            weak.update(cx, |this, cx| this.unmount(&root, window, cx))
                .ok();
        });
    }

    fn unmount(&mut self, root: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self
            .folders
            .iter()
            .position(|folder| &*folder.root == root)
            .filter(|_| self.folders.len() > 1)
        else {
            return;
        };
        self.pilot.stop();
        let (gits, api) = (self.folders[at].gits(), self.folders[at].api.clone());
        let paths: Vec<_> = self
            .all_items()
            .filter_map(|item| item.path(cx))
            .filter(|path| self.folder_of(path).is_some_and(|own| &*own == root))
            .collect();
        settings::update_state(|state| {
            state["sessions"][root.to_string_lossy().as_ref()] =
                json!({ "tabs": paths, "active": 0 })
        });
        let mine = |this: &Self, item: &Item, cx: &App| match item {
            Item::Graph(view) => gits.contains(&view.read(cx).git),
            Item::Pull(view) => gits.contains(&view.read(cx).git),
            Item::Ticket(view) => gits.contains(&view.read(cx).git),
            Item::Api(view) => view.read(cx).store == api,
            Item::Diff(view) => this
                .folder_of(&view.read(cx).path)
                .is_some_and(|own| &*own == root),
            _ => item.path(cx).is_some_and(|path| paths.contains(&path)),
        };
        for _ in 0..=self.panes.others.len() {
            while let Some(ix) = self.items.iter().position(|item| mine(self, item, cx)) {
                self.remove(ix, window, cx);
            }
            self.step_pane(1, window, cx);
        }
        api.update(cx, |api, cx| api.close(cx));
        self.folders.remove(at);
        let next = self
            .active_path(cx)
            .and_then(|path| self.folder_of(&path))
            .unwrap_or(self.folders[0].root.clone());
        if self.root.as_deref() == Some(root) {
            self.turn_to(&next, window, cx);
        }
        self.share_folders(cx);
        if at == 0 {
            let root = self.folders[0].root.clone();
            self.agent.update(cx, |agent, cx| agent.set_root(root, cx));
        }
        self.remember(cx);
        cx.notify();
    }

    pub(super) fn pick_folder(
        &mut self,
        remove: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let repos = if remove {
            Vec::new()
        } else {
            self.repo_entries()
        };
        if self.folders.len() < 2 && repos.is_empty() {
            return self.toast("There is only one project in this window", false, cx);
        }
        let entries = self
            .folders
            .iter()
            .zip(self.labels())
            .map(|(folder, label)| {
                let root = folder.root.to_path_buf();
                Entry::new(
                    IconName::Folder,
                    label,
                    root.to_string_lossy().into_owned(),
                    move |this, window, cx| {
                        if remove {
                            this.remove_folder(root.clone(), window, cx)
                        } else {
                            this.turn(&root, None, window, cx)
                        }
                    },
                )
            })
            .chain(repos);
        let all = remove.then(|| {
            Entry::new(
                IconName::Close,
                every(self.folders.len()),
                "",
                |this, window, cx| this.switch(None, window, cx),
            )
        });
        self.pick(
            if remove {
                "Close which project?"
            } else {
                "Work in which project?"
            }
            .into(),
            entries.chain(all).collect(),
            window,
            cx,
        );
    }

    pub(super) fn render_folder_choice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let own = matches!(
            self.panel,
            Panel::Git | Panel::Compare | Panel::Pulls | Panel::Tickets | Panel::Api
        );
        (own && self.folders.len() > 1).then(|| {
            let colors = cx.theme().colors;
            let here = self.here();
            let folders =
                self.folders
                    .iter()
                    .zip(self.labels())
                    .enumerate()
                    .map(|(ix, (folder, label))| {
                        let root = folder.root.clone();
                        let changed = folder.shown_git().read(cx).status.entries.len();
                        Button::new(
                            ("folder-choice", ix),
                            if changed > 0 && self.panel == Panel::Git {
                                format!("{label}  {changed}")
                            } else {
                                label
                            },
                        )
                        .size(ButtonSize::Compact)
                        .style(ButtonStyle::Ghost)
                        .selected(ix == here)
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.turn_to(&root, window, cx)),
                        )
                    });
            h_flex()
                .flex_none()
                .flex_wrap()
                .gap_1()
                .px_2()
                .py_1p5()
                .border_b_1()
                .border_color(colors.border_variant)
                .children(folders)
                .into_any_element()
        })
    }

    pub(super) fn index(&mut self, root: &Path, cx: &mut Context<Self>) {
        let Some(at) = self.folders.iter().position(|folder| &*folder.root == root) else {
            return;
        };
        let root = self.folders[at].root.clone();
        let exclude = settings::of(&root, "exclude", cx);
        let hidden = search::excluded(&root, &exclude);
        self.folders[at].exclude = exclude;
        self.folders[at].watched = false;
        self.folders[at].listing = Some(self.list(&root, cx));
        let (sender, mut events) = unbounded::<notify::Event>();
        let own = root.clone();
        let watched = git::query(cx, move || Eyes::new(&own, sender));
        self.folders[at].watcher = Some(cx.spawn(async move |this, cx| {
            let Some(eyes) = watched.await else {
                return;
            };
            let whole = eyes.whole;
            let eyes = Arc::new(std::sync::Mutex::new(eyes));
            this.update(cx, |this, cx| {
                if let Some(at) = this.folders.iter().position(|one| one.root == root) {
                    this.folders[at].watched = whole;
                    this.folders[at].eyes = Some(eyes.clone());
                    this.watch_repos(at, cx);
                }
            })
            .ok();
            while let Some(event) = events.next().await {
                let mut batch = vec![event];
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                while let Ok(event) = events.try_recv() {
                    batch.push(event);
                }
                let (own, hidden, eyes) = (root.clone(), hidden.clone(), eyes.clone());
                let (fresh, batch) = cx
                    .background_spawn(async move {
                        let fresh = eyes
                            .lock()
                            .ok()
                            .and_then(|mut eyes| eyes.renew(&own, &hidden, &batch));
                        (fresh, batch)
                    })
                    .await;
                let told = this.update(cx, |this, cx| {
                    this.renew_list(&root, fresh, cx);
                    this.disk_changed(batch, cx);
                });
                if told.is_err() {
                    break;
                }
            }
        }));
    }

    fn list(&self, root: &Arc<Path>, cx: &mut Context<Self>) -> Task<()> {
        let listed = search::list_files(root.clone(), cx);
        let own = root.clone();
        cx.spawn(async move |this, cx| {
            let files = listed.await;
            let (files, kinds) = cx
                .background_spawn(async move {
                    let kinds = crate::language::commands::present(files.iter());
                    (files, kinds)
                })
                .await;
            this.update(cx, |this, _| {
                if let Some(folder) = this.folders.iter_mut().find(|folder| folder.root == own) {
                    (folder.files, folder.kinds) = (Arc::new(files), kinds);
                    folder.listing = None;
                }
            })
            .ok();
        })
    }

    fn renew_list(&mut self, root: &Arc<Path>, fresh: Option<eyes::Fresh>, cx: &mut Context<Self>) {
        let Some(at) = self.folders.iter().position(|one| one.root == *root) else {
            return;
        };
        match fresh {
            Some(fresh) if fresh.is_empty() => {}
            Some(fresh) if self.folders[at].listing.is_none() => {
                let folder = &mut self.folders[at];
                let found = crate::language::commands::present(fresh.found.iter());
                folder.kinds.extend(found);
                fresh.apply(Arc::make_mut(&mut folder.files));
            }
            _ => self.folders[at].listing = Some(self.list(root, cx)),
        }
    }

    pub(super) fn settings_changed(&mut self, cx: &mut Context<Self>) {
        let roots: Vec<_> = self
            .folders
            .iter()
            .filter(|folder| folder.exclude != settings::of(&folder.root, "exclude", cx))
            .map(|folder| folder.root.clone())
            .collect();
        for root in roots {
            self.index(&root, cx);
        }
        let depth = settings::get("inner_repos", cx).as_u64().unwrap_or(0);
        if std::mem::replace(&mut self.depth, depth) != depth {
            let roots: Vec<_> = self.folders.iter().map(|one| one.root.clone()).collect();
            roots.iter().for_each(|root| self.survey(root, cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_with_the_same_name_can_be_told_apart() {
        let roots = [
            Path::new("/work/shop/api"),
            Path::new("/work/blog/api"),
            Path::new("/work/web"),
        ];
        assert_eq!(labels(&roots), ["shop/api", "blog/api", "web"]);
        assert_eq!(
            labels(&[Path::new("/api"), Path::new("/x/api")]),
            ["api", "x/api"]
        );
    }

    #[test]
    fn the_deepest_folder_owns_a_file() {
        let roots = [
            Path::new("/work"),
            Path::new("/work/web"),
            Path::new("/work/we"),
        ];
        assert_eq!(owner(&roots, Path::new("/work/web/a.js")), Some(1));
        assert_eq!(owner(&roots, Path::new("/work/website/a.js")), Some(0));
        assert_eq!(owner(&roots, Path::new("/other")), None);
    }

    #[test]
    fn names_lead_back_to_their_folder() {
        let base = std::env::temp_dir().join(format!("editar-folders-{}", std::process::id()));
        for file in ["api/src/a.rs", "web/src/a.rs", "web/only.js"] {
            std::fs::create_dir_all(base.join(file).parent().unwrap()).unwrap();
            std::fs::write(base.join(file), "").unwrap();
        }
        let (api, web) = (base.join("api"), base.join("web"));
        let roots = [api.as_path(), web.as_path()];
        assert_eq!(locate(&roots, 0, "web/src/a.rs"), web.join("src/a.rs"));
        assert_eq!(locate(&roots, 0, "src/a.rs"), api.join("src/a.rs"));
        assert_eq!(locate(&roots, 1, "src/a.rs"), web.join("src/a.rs"));
        assert_eq!(locate(&roots, 0, "only.js"), web.join("only.js"));
        assert_eq!(locate(&roots[..1], 0, "new.rs"), api.join("new.rs"));
        std::fs::remove_dir_all(base).unwrap();
    }
}
