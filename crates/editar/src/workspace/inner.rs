use futures::StreamExt;

use super::*;
use crate::git::{self, Status};

const SKIPPED: [&str; 6] = ["node_modules", "vendor", "target", "dist", "build", "venv"];
const PROJECTS: [&str; 16] = [
    "Cargo.toml",
    "package.json",
    "composer.json",
    "go.mod",
    "pyproject.toml",
    "requirements.txt",
    "setup.py",
    "deno.json",
    "tsconfig.json",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "Gemfile",
    "CMakeLists.txt",
    "pubspec.yaml",
    "mix.exs",
];
const MOST: usize = 500;
const TOGETHER: usize = 12;
const TIGHT: f32 = 0.15;

#[derive(Clone)]
pub(super) struct Repo {
    pub root: Arc<Path>,
    pub status: Option<Arc<Status>>,
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub(super) struct Loose {
    pub repos: bool,
    pub projects: bool,
}

pub(super) struct Project {
    pub root: Arc<Path>,
    pub parts: Parts,
    pub lsp: Option<Entity<Lsp>>,
    used: Instant,
    _subscriptions: Vec<Subscription>,
}

#[derive(Clone)]
pub(super) struct Parts {
    pub git: Entity<Git>,
    pub git_panel: Entity<GitPanel>,
    pub compare: Entity<ComparePanel>,
    pub pulls: Entity<PullsPanel>,
    pub tickets: Entity<TicketsPanel>,
}

impl Parts {
    pub fn new(git: Entity<Git>, cx: &mut Context<Workspace>) -> Self {
        Self {
            git_panel: cx.new(|cx| GitPanel::new(git.clone(), cx)),
            compare: cx.new(|cx| ComparePanel::new(git.clone(), cx)),
            pulls: cx.new(|cx| PullsPanel::new(git.clone(), cx)),
            tickets: cx.new(|cx| TicketsPanel::new(git.clone(), cx)),
            git,
        }
    }
}

impl Repo {
    pub fn changes(&self) -> usize {
        self.status
            .as_ref()
            .map_or(0, |status| status.entries.len())
    }

    pub fn is_busy(&self) -> bool {
        self.status.as_ref().is_some_and(|status| {
            !status.entries.is_empty() || status.ahead > 0 || status.behind > 0
        })
    }

    fn about(&self) -> String {
        let Some(status) = &self.status else {
            return String::new();
        };
        let mut out = vec![status.branch.clone()];
        if status.ahead > 0 {
            out.push(format!("↑{}", status.ahead));
        }
        if status.behind > 0 {
            out.push(format!("↓{}", status.behind));
        }
        out.join("  ")
    }

    fn entry(&self, name: String, outer: Arc<Path>) -> Entry {
        let root = self.root.clone();
        let mut entry = Entry::new(
            IconName::GitBranch,
            name,
            self.about(),
            move |this, window, cx| this.enter_inner(&outer, root.clone(), window, cx),
        );
        entry.count = self.changes();
        entry
    }
}

fn inside(outer: &Path, root: &Path) -> String {
    crate::os::slashed(root.strip_prefix(outer).unwrap_or(root))
}

fn is_repo(folder: &Path) -> bool {
    let store = folder.join(".git");
    store.is_file() || store.join("HEAD").exists()
}

pub(super) fn looseness(root: &Path) -> Loose {
    Loose {
        repos: !is_repo(root),
        projects: !root.ancestors().any(is_repo)
            && !PROJECTS.iter().any(|name| root.join(name).is_file()),
    }
}

pub(super) fn repos_in(root: &Path, depth: usize) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    for _ in 0..depth {
        let mut next = Vec::new();
        for folder in folders {
            for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if !entry.file_type().is_ok_and(|kind| kind.is_dir())
                    || name.starts_with('.')
                    || SKIPPED.contains(&name.as_ref())
                {
                    continue;
                }
                let path = entry.path();
                if is_repo(&path) {
                    found.push(path);
                } else {
                    next.push(path);
                }
            }
        }
        if found.len() >= MOST {
            break;
        }
        folders = next;
    }
    found.sort();
    found.truncate(MOST);
    found
}

pub(super) fn project_of(root: &Path, path: &Path, loose: Loose) -> Option<PathBuf> {
    if !loose.repos {
        return None;
    }
    let mut above: Vec<_> = path
        .ancestors()
        .skip(1)
        .take_while(|folder| folder.starts_with(root) && *folder != root)
        .collect();
    above.reverse();
    let repo = above.iter().find(|folder| is_repo(folder));
    let project = || {
        above.iter().find(|folder| {
            loose.projects && PROJECTS.iter().any(|name| folder.join(name).is_file())
        })
    };
    repo.or_else(project).map(|folder| folder.to_path_buf())
}

fn glance(root: &Path) -> Option<Arc<Status>> {
    let text = git::run(
        root,
        &[
            "status",
            "--porcelain=v2",
            "--branch",
            "-z",
            "--untracked-files=normal",
        ],
    );
    text.ok().map(|text| Arc::new(git::parse_status(&text)))
}

impl Workspace {
    fn folder_at(&self, root: &Path) -> Option<usize> {
        self.folders.iter().position(|folder| *folder.root == *root)
    }

    pub(super) fn inner(&self) -> Option<&Project> {
        self.folders.get(self.here())?.inner()
    }

    pub(super) fn near_root(&self) -> Option<Arc<Path>> {
        self.inner()
            .map(|project| project.root.clone())
            .or(self.root.clone())
    }

    pub(super) fn servers(&self) -> Vec<Entity<Lsp>> {
        self.folders
            .iter()
            .flat_map(|folder| {
                std::iter::once(folder.lsp.clone())
                    .chain(folder.inner.iter().filter_map(|one| one.lsp.clone()))
            })
            .collect()
    }

    pub(super) fn parts_of(&self, path: &Path) -> Option<(Entity<Lsp>, Entity<Git>)> {
        let folder = self.owner_of(path)?;
        let project = folder.inner_at(path);
        Some(project.map_or_else(
            || (folder.lsp.clone(), folder.git.clone()),
            |project| {
                (
                    project.lsp.clone().unwrap_or(folder.lsp.clone()),
                    project.parts.git.clone(),
                )
            },
        ))
    }

    pub(super) fn work_at(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.folder_of(path).and_then(|root| self.folder_at(&root)) else {
            return;
        };
        let folder = &self.folders[at];
        let root = folder.root.clone();
        let known = folder.inner_at(path).map(|project| project.root.clone());
        let deep = project_of(&root, path, folder.loose)
            .filter(|deep| {
                known
                    .as_ref()
                    .is_none_or(|known| known.as_os_str().len() < deep.as_os_str().len())
            })
            .map(Arc::<Path>::from);
        let Some(inner) = deep.or(known) else {
            let bare = folder.loose.repos && folder.git.read(cx).root.is_none();
            let keep = folder.chosen.clone().filter(|_| bare);
            self.turn(&root, keep, window, cx);
            self.lsp = Some(self.folders[at].lsp.clone());
            return;
        };
        self.enter_inner(&root, inner, window, cx);
    }

    pub(super) fn enter_inner(
        &mut self,
        root: &Path,
        inner: Arc<Path>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(at) = self.folder_at(root) else {
            return;
        };
        if !self.folders[at].inner.iter().any(|one| one.root == inner) {
            self.mount_inner(at, inner.clone(), window, cx);
        }
        self.turn(root, Some(inner.clone()), window, cx);
        let folder = &mut self.folders[at];
        let Some(project) = folder.inner.iter_mut().find(|one| one.root == inner) else {
            return;
        };
        project.used = Instant::now();
        self.lsp = Some(project.lsp.clone().unwrap_or(folder.lsp.clone()));
        if !self.restoring {
            if let Some(lsp) = &project.lsp {
                lsp.update(cx, |lsp, cx| lsp.sleep(false, cx));
            }
            self.rest_inner(cx);
        }
    }

    fn rest_inner(&mut self, cx: &mut Context<Self>) {
        let tight = crate::os::free_memory().is_some_and(|free| free < TIGHT);
        let limit = if tight {
            1
        } else {
            settings::get("live_projects", cx).as_u64().unwrap_or(3) as usize
        };
        let mut awake: Vec<_> = self
            .folders
            .iter()
            .flat_map(|folder| &folder.inner)
            .filter_map(|project| Some((project.used, project.lsp.clone()?)))
            .filter(|(_, lsp)| !lsp.read(cx).is_asleep())
            .collect();
        awake.sort_by_key(|(used, _)| std::cmp::Reverse(*used));
        let many = awake.len().min(limit) > 1;
        let extra: Vec<_> = awake.into_iter().skip(limit.max(1)).collect();
        if tight && !extra.is_empty() {
            let text = "Memory is running low: only the servers of this project stay on";
            self.toast(text, false, cx);
        }
        for (_, lsp) in extra {
            lsp.update(cx, |lsp, cx| lsp.sleep(true, cx));
        }
        self.thrift = many.then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                this.update(cx, |this, cx| this.rest_inner(cx)).ok();
            })
        });
    }

    fn mount_inner(
        &mut self,
        at: usize,
        root: Arc<Path>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let folder = &self.folders[at];
        let (outer, own) = (folder.root.clone(), folder.loose.repos);
        settings::lend(&root, &outer);
        let label: SharedString =
            crate::os::slashed(root.strip_prefix(&outer).unwrap_or(&root)).into();
        let seen = folder.repos.iter().find(|repo| repo.root == root);
        let seen = seen.and_then(|repo| repo.status.as_deref().cloned());
        let git = cx.new(|cx| Git::new(Some(&root), cx));
        git.update(cx, |git, _| git.status = seen.unwrap_or_default());
        let name = label.clone();
        let mut subscriptions = vec![cx.subscribe(&git, move |this, git, event, cx| match event {
            GitEvent::Failed(error) => this.toast(format!("{name}: {error}"), true, cx),
            GitEvent::Done(done) => {
                this.toast(format!("{done} in {name}"), false, cx);
                this.reload_editors(None, cx);
            }
            GitEvent::Changed => this.heard_inner(&git, cx),
        })];
        let parts = Parts::new(git, cx);
        parts
            .git_panel
            .update(cx, |panel, _| panel.place = Some(label));
        let lsp = own.then(|| {
            let (lsp, heard) = self.start_lsp(root.clone(), window, cx);
            subscriptions.extend(heard);
            lsp.update(cx, |lsp, cx| lsp.sleep(true, cx));
            lsp
        });
        self.folders[at].inner.push(Project {
            root,
            parts,
            lsp,
            used: Instant::now(),
            _subscriptions: subscriptions,
        });
        self.follow_parts(cx);
        self.share_servers(cx);
    }

    pub(super) fn follow_parts(&self, cx: &mut Context<Self>) {
        for editor in self.editors() {
            let place = editor
                .read(cx)
                .path
                .as_ref()
                .and_then(|path| self.parts_of(path));
            if let Some((lsp, git)) = place {
                editor.update(cx, |editor, cx| editor.follow(lsp, git, cx));
            }
        }
    }

    fn heard_inner(&mut self, git: &Entity<Git>, cx: &mut Context<Self>) {
        let seen = git.read(cx);
        let status = (!seen.status.branch.is_empty()).then(|| Arc::new(seen.status.clone()));
        for folder in &mut self.folders {
            if let Some(project) = folder.inner.iter().find(|one| one.parts.git == *git)
                && let Some(repo) = folder.repos.iter_mut().find(|one| one.root == project.root)
                && status.is_some()
            {
                repo.status = status;
                self.share_marks(cx);
                break;
            }
        }
        cx.notify();
    }

    pub(super) fn share_marks(&self, cx: &mut Context<Self>) {
        let marks = self
            .folders
            .iter()
            .flat_map(|folder| &folder.repos)
            .filter_map(|repo| Some((repo.root.clone(), repo.status.clone()?)))
            .collect();
        self.explorer
            .update(cx, |explorer, cx| explorer.set_repos(marks, cx));
        self.share_repos(cx);
    }

    pub(super) fn share_repos(&self, cx: &mut Context<Self>) {
        let repos = self.repo_choice(cx);
        self.git_panel.update(cx, |panel, cx| {
            if panel.repos != repos {
                panel.repos = repos;
                cx.notify();
            }
        });
    }

    fn repo_choice(&self, cx: &App) -> Option<(SharedString, usize)> {
        let folder = self.folders.get(self.here())?;
        if folder.repos.is_empty() {
            return None;
        }
        let own = folder.git.read(cx);
        let name = match &folder.chosen {
            Some(root) => inside(&folder.root, root),
            None if own.root.is_some() => self.labels().swap_remove(self.here()),
            None => "Choose a repository".into(),
        };
        let others = folder
            .repos
            .iter()
            .filter(|repo| repo.changes() > 0 && folder.chosen.as_ref() != Some(&repo.root));
        let outer = folder.chosen.is_some() && !own.status.entries.is_empty();
        Some((name.into(), others.count() + outer as usize))
    }

    pub(super) fn pick_repo(
        &mut self,
        at: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let folder = self.folders.get(self.here());
        let Some(folder) = folder.filter(|folder| !folder.repos.is_empty()) else {
            if self.folders.len() > 1 {
                return self.pick_folder(false, window, cx);
            }
            return self.toast("There are no other repositories in this folder", false, cx);
        };
        let (outer, chosen) = (folder.root.clone(), folder.chosen.clone());
        let own = folder.git.read(cx);
        let main = own.root.is_some().then(|| {
            let root = outer.clone();
            let mut entry = Entry::new(
                IconName::Folder,
                self.labels().swap_remove(self.here()),
                own.status.branch.clone(),
                move |this, window, cx| this.turn(&root, None, window, cx),
            );
            entry.count = own.status.entries.len();
            (None, entry)
        });
        let repos = folder.sorted_repos().into_iter().map(|repo| {
            let name = inside(&outer, &repo.root);
            (Some(repo.root.clone()), repo.entry(name, outer.clone()))
        });
        let entries = main.into_iter().chain(repos).map(|(root, mut entry)| {
            if root == chosen {
                (entry.icon, entry.color) = (IconName::Check, Color::Accent);
            }
            entry
        });
        let entries = entries.collect();
        self.pick("Find a repository".into(), entries, window, cx);
        if let Some(modal) = &self.modal {
            modal.view.update(cx, |palette, _| palette.at = at);
        }
    }

    pub(super) fn next_repo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder) = self.folders.get(self.here()) else {
            return;
        };
        let own = !folder.git.read(cx).status.entries.is_empty();
        let changed = folder.repos.iter().filter(|repo| repo.changes() > 0);
        let all: Vec<_> = own
            .then_some(None)
            .into_iter()
            .chain(changed.map(|repo| Some(repo.root.clone())))
            .collect();
        let at = all.iter().position(|one| *one == folder.chosen);
        let Some(next) = all.get(at.map_or(0, |at| (at + 1) % all.len())).cloned() else {
            return self.toast("No repository has changes", false, cx);
        };
        let outer = folder.root.clone();
        match next {
            Some(root) => self.enter_inner(&outer, root, window, cx),
            None => self.turn(&outer, None, window, cx),
        }
        self.reveal_panel(Panel::Git, window, cx);
    }

    pub(super) fn survey(&mut self, root: &Path, cx: &mut Context<Self>) {
        let Some(at) = self
            .folder_at(root)
            .filter(|at| self.folders[*at].far.is_none())
        else {
            return;
        };
        let root = self.folders[at].root.clone();
        let depth = settings::get("inner_repos", cx).as_u64().unwrap_or(0) as usize;
        let own = root.clone();
        let work = git::query(cx, move || {
            if depth == 0 {
                return (Loose::default(), Vec::new());
            }
            (looseness(&own), repos_in(&own, depth))
        });
        self.folders[at].survey = Some(cx.spawn(async move |this, cx| {
            let (loose, found) = work.await;
            this.update(cx, |this, cx| this.surveyed(&root, loose, found, cx))
                .ok();
        }));
    }

    fn surveyed(&mut self, root: &Path, loose: Loose, found: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some(at) = self.folder_at(root) else {
            return;
        };
        let folder = &mut self.folders[at];
        folder.loose = loose;
        let same = folder.repos.len() == found.len()
            && folder
                .repos
                .iter()
                .zip(&found)
                .all(|(repo, path)| *repo.root == **path);
        if same {
            return;
        }
        let known = std::mem::take(&mut folder.repos);
        let fresh: Vec<Arc<Path>> = found
            .iter()
            .filter(|path| !known.iter().any(|repo| *repo.root == ***path))
            .map(|path| path.as_path().into())
            .collect();
        folder.repos = found
            .into_iter()
            .map(|path| {
                known
                    .iter()
                    .find(|repo| *repo.root == *path)
                    .cloned()
                    .unwrap_or_else(|| Repo {
                        root: path.into(),
                        status: None,
                    })
            })
            .collect();
        for project in &folder.inner {
            if fresh.contains(&project.root) {
                let path = project.root.to_path_buf();
                project
                    .parts
                    .git
                    .update(cx, |git, cx| git.discover(path, cx));
            }
        }
        let gone: Vec<_> = folder
            .inner
            .iter()
            .filter(|project| !project.root.is_dir())
            .map(|project| project.root.clone())
            .collect();
        folder.inner.retain(|project| !gone.contains(&project.root));
        if folder.chosen.as_ref().is_some_and(|one| gone.contains(one)) {
            folder.chosen = None;
            let parts = folder.parts();
            if at == self.here() {
                self.place_parts(parts, cx);
            }
        }
        if !gone.is_empty() {
            self.follow_parts(cx);
            self.share_servers(cx);
        }
        self.watch_repos(at, cx);
        self.look(at, fresh, cx);
        self.share_marks(cx);
        cx.notify();
    }

    pub(super) fn watch_repos(&self, at: usize, cx: &App) {
        let folder = &self.folders[at];
        let Some(eyes) = folder.eyes.clone() else {
            return;
        };
        let roots: Vec<_> = folder.repos.iter().map(|repo| repo.root.clone()).collect();
        git::query(cx, move || {
            if let Ok(mut eyes) = eyes.lock() {
                roots.iter().for_each(|root| eyes.follow_repo(root));
            }
        })
        .detach();
    }

    fn look(&mut self, at: usize, repos: Vec<Arc<Path>>, cx: &mut Context<Self>) {
        let folder = &mut self.folders[at];
        folder.unseen.extend(repos);
        if folder.unseen.is_empty() || folder.looking.is_some() {
            return;
        }
        let root = folder.root.clone();
        folder.looking = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                let next = this.update(cx, |this, _| {
                    let at = this.folder_at(&root)?;
                    let folder = &mut this.folders[at];
                    let some: Vec<_> = folder.unseen.iter().take(TOGETHER).cloned().collect();
                    some.iter().for_each(|one| {
                        folder.unseen.remove(one);
                    });
                    if some.is_empty() {
                        folder.looking = None;
                    }
                    Some(some)
                });
                let Some(next) = next.ok().flatten().filter(|next| !next.is_empty()) else {
                    return;
                };
                let queue = Arc::new(std::sync::Mutex::new(next));
                let (sender, mut seen) = futures::channel::mpsc::unbounded();
                let cores = std::thread::available_parallelism().map_or(2, |count| count.get());
                for _ in 0..(cores / 3).clamp(1, 3) {
                    let (queue, sender) = (queue.clone(), sender.clone());
                    std::thread::spawn(move || {
                        while let Some(root) = queue.lock().ok().and_then(|mut all| all.pop()) {
                            let status = glance(&root);
                            if sender.unbounded_send((root, status)).is_err() {
                                return;
                            }
                        }
                    });
                }
                drop(sender);
                while let Some((repo, status)) = seen.next().await {
                    let told = this.update(cx, |this, cx| {
                        let Some(at) = this.folder_at(&root) else {
                            return;
                        };
                        let mut repos = this.folders[at].repos.iter_mut();
                        if let Some(one) = repos.find(|one| one.root == repo) {
                            one.status = status;
                        }
                        this.share_marks(cx);
                        cx.notify();
                    });
                    if told.is_err() {
                        return;
                    }
                }
            }
        }));
    }

    pub(super) fn look_again(&mut self, root: &Path, cx: &mut Context<Self>) {
        let Some(at) = self.folder_at(root) else {
            return;
        };
        for project in &self.folders[at].inner {
            let path = project.root.to_path_buf();
            project
                .parts
                .git
                .update(cx, |git, cx| git.discover(path, cx));
            if let Some(lsp) = &project.lsp {
                lsp.update(cx, |lsp, cx| lsp.restart(cx));
            }
        }
        let all = self.folders[at]
            .repos
            .iter()
            .map(|repo| repo.root.clone())
            .collect();
        self.look(at, all, cx);
    }

    pub(super) fn folder_changed(
        &mut self,
        root: &Path,
        paths: &HashSet<PathBuf>,
        events: &[notify::Event],
        cx: &mut Context<Self>,
    ) {
        let Some(at) = self.folder_at(root) else {
            return;
        };
        let folder = &self.folders[at];
        folder.git.update(cx, |git, cx| git.refresh(cx));
        folder.lsp.read(cx).files_changed(events);
        let depth = settings::get("inner_repos", cx).as_u64().unwrap_or(0) as usize;
        let shallow = |path: &PathBuf| {
            path.strip_prefix(root)
                .is_ok_and(|inside| inside.components().count() <= depth + 1)
        };
        let moved = depth > 0
            && events.iter().any(|event| {
                (eyes::is_structural(event)
                    || event
                        .paths
                        .iter()
                        .any(|path| path.file_name().is_some_and(|name| name == ".git")))
                    && event.paths.iter().any(shallow)
            });
        if folder.repos.is_empty() && folder.inner.is_empty() {
            if moved {
                self.survey(root, cx);
            }
            return;
        }
        let hit = |inside: &Path| paths.iter().any(|path| path.starts_with(inside));
        let mut unseen = Vec::new();
        for project in folder.inner.iter().filter(|project| hit(&project.root)) {
            project.parts.git.update(cx, |git, cx| git.refresh(cx));
            if let Some(lsp) = &project.lsp {
                lsp.read(cx).files_changed(events);
            }
        }
        for repo in folder.repos.iter().filter(|repo| hit(&repo.root)) {
            if !folder.inner.iter().any(|project| project.root == repo.root) {
                unseen.push(repo.root.clone());
            }
        }
        self.look(at, unseen, cx);
        if moved {
            self.survey(root, cx);
        }
    }

    pub(super) fn repo_entries(&self) -> Vec<Entry> {
        self.folders
            .iter()
            .zip(self.labels())
            .flat_map(|(folder, label)| {
                folder.sorted_repos().into_iter().map(move |repo| {
                    let name = inside(&folder.root, &repo.root);
                    repo.entry(format!("{label}/{name}"), folder.root.clone())
                })
            })
            .collect()
    }

    pub(super) fn render_repo_choice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !matches!(self.panel, Panel::Compare | Panel::Pulls | Panel::Tickets) {
            return None;
        }
        let (name, _) = self.repo_choice(cx)?;
        Some(
            h_flex()
                .flex_none()
                .px_3()
                .py_1p5()
                .border_b_1()
                .border_color(cx.theme().colors.border_variant)
                .child(RepoChoice { name, others: 0 })
                .into_any_element(),
        )
    }

    pub(super) fn render_repo_list(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let folder = self.folders.get(self.here())?;
        if self.panel != Panel::Git
            || folder.repos.is_empty()
            || folder.chosen.is_some()
            || folder.git.read(cx).root.is_some()
        {
            return None;
        }
        Some(
            v_flex()
                .key_context("RepoList")
                .track_focus(&self.git_panel.focus_handle(cx))
                .size_full()
                .on_action(
                    cx.listener(|this, _: &ui::menu::SelectNext, _, cx| this.step_repo(true, cx)),
                )
                .on_action(cx.listener(|this, _: &ui::menu::SelectPrevious, _, cx| {
                    this.step_repo(false, cx)
                }))
                .on_action(cx.listener(|this, _: &ui::menu::Confirm, window, cx| {
                    this.enter_repo(this.repo_at, window, cx)
                }))
                .child(ui::SectionHeader::new("CHOOSE A REPOSITORY"))
                .child(
                    gpui::uniform_list(
                        "repo-rows",
                        folder.repos.len(),
                        cx.processor(|this, range: std::ops::Range<usize>, window, cx| {
                            this.render_repo_rows(range, window, cx)
                        }),
                    )
                    .track_scroll(self.repo_scroll.clone())
                    .flex_1()
                    .min_h_0()
                    .px_1p5(),
                )
                .into_any_element(),
        )
    }

    fn render_repo_rows(
        &self,
        range: std::ops::Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(folder) = self.folders.get(self.here()) else {
            return Vec::new();
        };
        let colors = cx.theme().colors;
        let focused = self.git_panel.focus_handle(cx).is_focused(window);
        let repos = folder.sorted_repos().into_iter().enumerate();
        repos
            .skip(range.start)
            .take(range.len())
            .map(|(ix, repo)| {
                h_flex()
                    .id(("repo", ix))
                    .w_full()
                    .h(ui::list_row_height(cx))
                    .px_1p5()
                    .gap_2()
                    .rounded_md()
                    .cursor_pointer()
                    .when(focused && ix == self.repo_at, |this| {
                        this.bg(colors.element_selected)
                    })
                    .hover(|style| style.bg(colors.element_hover))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Label::new(inside(&folder.root, &repo.root)).truncate()),
                    )
                    .child(
                        div().max_w(rems_from_px(110.)).min_w_0().child(
                            Label::new(repo.about())
                                .size(LabelSize::XSmall)
                                .color(Color::Muted)
                                .truncate(),
                        ),
                    )
                    .child(CountBadge::new(repo.changes()))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.enter_repo(ix, window, cx)),
                    )
                    .into_any_element()
            })
            .collect()
    }

    fn step_repo(&mut self, forward: bool, cx: &mut Context<Self>) {
        let count = self
            .folders
            .get(self.here())
            .map_or(1, |folder| folder.repos.len().max(1));
        self.repo_at = (self.repo_at + if forward { 1 } else { count - 1 }) % count;
        self.repo_scroll
            .scroll_to_item(self.repo_at, gpui::ScrollStrategy::Center);
        cx.notify();
    }

    fn enter_repo(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let place = self.folders.get(self.here()).and_then(|folder| {
            let repo = folder.sorted_repos().get(ix)?.root.clone();
            Some((folder.root.clone(), repo))
        });
        if let Some((outer, root)) = place {
            self.enter_inner(&outer, root, window, cx);
        }
    }
}

#[derive(IntoElement)]
pub struct RepoChoice {
    pub name: SharedString,
    pub others: usize,
}

impl RenderOnce for RepoChoice {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colors = cx.theme().colors;
        let bounds = window
            .use_keyed_state("repo-choice-bounds", cx, |_, _| {
                Rc::new(std::cell::Cell::new(gpui::Bounds::<Pixels>::default()))
            })
            .read(cx)
            .clone();
        let probe = bounds.clone();
        let press = move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
            let at = bounds.get().bottom_left() + gpui::point(px(0.), px(4.));
            act(window, cx, move |this, window, cx| {
                this.pick_repo(Some(at), window, cx)
            });
        };
        let stop = ui::FocusStop::new(&"repo-choice".into(), press.clone(), window, cx);
        let choice = h_flex()
            .id("repo-choice")
            .relative()
            .min_w_0()
            .ml(px(-6.))
            .px_1p5()
            .h(ButtonSize::Compact.height())
            .gap_1p5()
            .rounded_md()
            .cursor_pointer()
            .hover(|style| style.bg(colors.element_hover))
            .child(
                div()
                    .min_w_0()
                    .child(Label::new(self.name).medium().truncate()),
            )
            .child(
                Icon::new(IconName::ChevronDown)
                    .size(IconSize::XSmall)
                    .color(Color::Muted),
            )
            .when(self.others > 0, |this| {
                this.child(
                    h_flex()
                        .flex_none()
                        .gap_1()
                        .child(div().size(px(6.)).rounded_full().bg(colors.accent))
                        .child(
                            Label::new(format!("{} more", self.others))
                                .size(LabelSize::XSmall)
                                .color(Color::Muted),
                        ),
                )
            })
            .child(
                gpui::canvas(move |bounds, _, _| probe.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            )
            .on_click(press);
        stop.ring(choice, px(0.), cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_repository_of_each_file() {
        let root = std::env::temp_dir().join(format!("editar-inner-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let write = |name: &str| {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "").unwrap();
        };
        for name in [
            "shop/.git/HEAD",
            "shop/api/Cargo.toml",
            "tree/.git",
            "team/blog/.git/HEAD",
            "tool/go.mod",
            "node_modules/lib/.git/HEAD",
            "empty/.git/none",
        ] {
            write(name);
        }
        let names = |depth| -> Vec<String> {
            repos_in(&root, depth)
                .iter()
                .map(|path| crate::os::slashed(path.strip_prefix(&root).unwrap()))
                .collect()
        };
        assert_eq!(names(0), Vec::<String>::new());
        assert_eq!(names(1), ["shop", "tree"]);
        assert_eq!(names(2), ["shop", "team/blog", "tree"]);
        let all = Loose {
            repos: true,
            projects: true,
        };
        let of = |name: &str, loose| project_of(&root, &root.join(name), loose);
        assert_eq!(of("shop/api/src/a.rs", all), Some(root.join("shop")));
        assert_eq!(of("team/blog/a.md", all), Some(root.join("team/blog")));
        assert_eq!(of("tool/cmd/a.go", all), Some(root.join("tool")));
        assert_eq!(of("notes.md", all), None);
        let only_repos = Loose {
            repos: true,
            projects: false,
        };
        assert_eq!(of("tool/cmd/a.go", only_repos), None);
        assert_eq!(of("shop/api/src/a.rs", Loose::default()), None);
        assert_eq!(looseness(&root.join("shop")), Loose::default());
        assert_eq!(looseness(&root.join("shop/api")), only_repos);
        assert!(looseness(&root).repos);
        std::fs::remove_dir_all(root).unwrap();
    }
}
